//! Automatic macOS reads and pipelines. Prepare every result before writing or delegating.
use crate::{ExecutionParameters, Shell, ShellExtensions, expansion, literal};
use brush_parser::ast::{Command, CommandPrefixOrSuffixItem, Pipeline};
use memchr::{memchr_iter, memmem};
use std::{
    ffi::{CStr, CString},
    fs::{self, OpenOptions},
    io::{self, Read, Write},
    os::unix::{ffi::OsStrExt, fs::OpenOptionsExt},
    path::Path,
};

// An early head can change upstream PIPESTATUS through SIGPIPE. Only truncate
// output that fits one Darwin stdio block, before anything reaches the pipe.
const SHORT: usize = 4096;

fn files_of_any_size(shell: &Shell<impl ShellExtensions>) -> bool {
    let mut limit = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: limit is a writable rlimit for this call.
    let known = unsafe { libc::getrlimit(libc::RLIMIT_FSIZE, &mut limit) } == 0;
    known && limit.rlim_cur == libc::RLIM_INFINITY && shell.limits().same_file_size()
}

// A native writer must receive SIGXFSZ itself. Rust stdout also suppresses EBADF.
fn check_process_limits(
    shell: &Shell<impl ShellExtensions>,
    stages: &[Vec<&str>],
    fd: std::os::fd::RawFd,
) -> Option<()> {
    use crate::variables::ShellValue;
    if !jutils_reads::stdio::writable(fd)
        || !files_of_any_size(shell)
        || shell.funcs().iter().any(|(_, f)| f.is_exported())
    {
        return None;
    }
    // Stay well below Darwin ARG_MAX, reserving space for the executable and interpreter.
    let mut budget = 64_usize * 1024;
    for arg in stages.iter().flatten() {
        budget = budget.checked_sub(arg.len() + 1 + size_of::<usize>())?;
    }
    for (name, var) in shell.env().iter_exported() {
        match var.value() {
            ShellValue::String(value) if name != "BASH_COMMAND" => {
                budget = budget.checked_sub(name.len() + value.len() + 2 + size_of::<usize>())?;
            }
            ShellValue::Dynamic { .. } | ShellValue::String(_) => return None,
            _ => {} // compose_env skips arrays and unset variables.
        }
    }
    Some(())
}

pub(crate) fn run(
    pipeline: &Pipeline,
    shell: &mut Shell<impl ShellExtensions>,
    params: &ExecutionParameters,
    original: &mut Option<fs::File>,
) -> Option<[u8; 8]> {
    let opts = shell.options();
    let single = pipeline.seq.len() == 1;
    if !(1..=8).contains(&pipeline.seq.len())
        || pipeline.timed.is_some()
        || opts.interactive
        || opts.posix_mode
        || opts.enable_job_control
        || opts.run_last_pipeline_cmd_in_current_shell
        || opts.print_commands_and_arguments
        || opts.do_not_execute_commands
        || opts.expand_aliases
        || opts.enable_debugger
        || shell.traps().iter_handlers().next().is_some()
        || ["COMMAND_MODE", "GREP_OPTIONS", "POSIXLY_CORRECT"]
            .iter()
            .any(|key| shell.env().is_set(key))
    {
        return None;
    }
    // Keep builtins and unrelated commands off the descriptor/locale path.
    let mut here = None;
    let stages = pipeline
        .seq
        .iter()
        .map(|cmd| stage(cmd, shell, single, &mut here))
        .collect::<Option<Vec<_>>>()?;
    let mut stdout = params.try_stdout(shell)?;
    if stdout.is_terminal() || (single && !matches!(stdout, crate::openfiles::OpenFile::Stdout(_)))
    {
        return None;
    }
    use std::os::fd::AsRawFd as _;
    check_process_limits(shell, &stages, stdout.try_borrow_as_fd().ok()?.as_raw_fd())?;
    let first = stages[0].as_slice();
    let second = stages.get(1).map_or(&[][..], Vec::as_slice);
    let last = stages.last()?.as_slice();
    let mut statuses = [0; 8];
    let locale = |category| {
        ["LC_ALL", category, "LANG"]
            .into_iter()
            .find_map(|key| {
                let (_, var) = shell.env().get(key)?;
                if !var.is_exported() {
                    return None;
                }
                Some(var.ascii_string().unwrap_or("unknown")).filter(|s| !s.is_empty())
            })
            .unwrap_or("C")
    };
    let ctype = locale("LC_CTYPE");
    let shell_c = matches!(ctype, "C" | "POSIX");
    let scoped_c = matches!(&pipeline.seq[0], Command::Simple(cmd) if cmd.prefix.is_some());
    let c = scoped_c || shell_c;
    let mut completed = None;
    // These paths can replace several live pipes and child stdio handles.
    // Probe actual headroom, including inherited descriptors, before reading.
    if here.is_some() || (first[0] == "cat" && stages.len() > 2 && last == ["wc", "-l"]) {
        let fd = stdout.try_borrow_as_fd().ok()?;
        let mut reserve = Vec::with_capacity(4 * stages.len() + 4);
        for _ in 0..(4 * stages.len() + 4) {
            reserve.push(fd.try_clone_to_owned().ok()?);
        }
    }
    let output = match first {
        // A bare cat between the file reader and a draining wc is an
        // identity filter. Every stage already passed PATH and fd checks.
        ["cat", file]
            if stages.len() > 2
                && last == ["wc", "-l"]
                && stages[1..stages.len() - 1]
                    .iter()
                    .all(|s| s.as_slice() == ["cat"]) =>
        {
            jutils_reads::count_lines(shell.working_dir(), file)?
        }
        ["find", root, args @ ..]
            if (second == ["sort"] && stages.len() <= 3)
                || (second == ["wc", "-l"] && stages.len() == 2) =>
        {
            if second[0] == "sort" && !matches!(locale("LC_COLLATE"), "C" | "POSIX" | "C.UTF-8") {
                return None;
            }
            let limit = if stages.len() == 3 {
                Some(head(last)?)
            } else {
                None
            };
            let found = find(shell, root, args)?;
            if second[0] == "wc" {
                count(memchr_iter(b'\n', &found).count())
            } else {
                sort(found, limit)?
            }
        }
        _ => {
            // Without LC_ALL the standalone batch reader checks LANG as well as each category.
            if !scoped_c
                && first[0] == "jutils"
                && c
                && ["LC_COLLATE", "LC_NUMERIC", "LANG"]
                    .iter()
                    .any(|key| !matches!(locale(key), "C" | "POSIX"))
            {
                return None;
            }
            if first.contains(&"ls")
                && ((!scoped_c && !matches!(locale("LC_COLLATE"), "C" | "POSIX"))
                    || [
                        "CLICOLOR",
                        "CLICOLOR_FORCE",
                        "LSCOLORS",
                        "LS_COLORS",
                        "BLOCKSIZE",
                        "LS_SAMESORT",
                    ]
                    .iter()
                    .any(|key| shell.env().is_set(key)))
            {
                return None;
            }
            if (!c || !single && !shell_c) && !ctype.ends_with(".UTF-8") && ctype != "UTF-8" {
                return None;
            }
            // A prefix assignment applies only to the first jutils invocation.
            // Its own batch is checked above. Every ordinary filter inherits the shell locale.
            if stages
                .iter()
                .any(|stage| matches!(stage[0], "sort" | "uniq" | "comm"))
                && !matches!(locale("LC_COLLATE"), "C" | "POSIX")
            {
                return None;
            }
            let (status, mut bytes, counted) = if let Some(input) = here {
                // Literal stdin only. Require room for the same pipe descriptors
                // as a normal here document before eliding the child.
                if first != ["wc", "-l"] || input.len() > 65536 {
                    return None;
                }
                drop(crate::sys::pipes::pipe().ok()?);
                (
                    0,
                    count(memchr_iter(b'\n', input.as_bytes()).count()),
                    false,
                )
            } else if single
                && !opts.read_commands_from_stdin
                && matches!(
                    first,
                    ["tr", ..] | ["rev"] | ["cut", ..] | ["sort"] | ["uniq"]
                )
            {
                // Never consume a pipe, terminal or script speculatively.
                if first[0] == "tr"
                    || first.len() == 1
                    || (first[0] == "cut" && first.len() == 2 && first[1].starts_with('-'))
                {
                    let crate::openfiles::OpenFile::Stdin(stdin) = params.try_stdin(shell)? else {
                        return None;
                    };
                    let (status, data) = regular_stdin(stdin, first, c)?;
                    (status, data, false)
                } else {
                    read(shell.working_dir(), first, second, c, original)?
                }
            } else {
                read(shell.working_dir(), first, second, c, original)?
            };
            statuses[0] = status;
            if single {
                let Command::Simple(cmd) = &pipeline.seq[0] else {
                    return None;
                };
                let name = cmd.word_or_name.as_ref()?.value.as_str();
                let arg = if first.len() == 1 {
                    name
                } else {
                    first.last()?
                }
                .to_owned();
                // Normal simple commands populate the command hash and update $_.
                completed = Some((name, arg));
                bytes
            } else {
                for (index, stage) in stages.iter().enumerate().skip(if counted { 2 } else { 1 }) {
                    if let Some(limit) = head(stage) {
                        if bytes.len() >= SHORT {
                            return None;
                        }
                        if let Some(end) = memchr_iter(b'\n', &bytes).nth(limit - 1) {
                            bytes.truncate(end + 1);
                        }
                    } else {
                        let (code, next) = jutils_reads::filter(stage, &bytes, shell_c)?;
                        statuses[index] = code;
                        bytes = next;
                    }
                }
                bytes
            }
        }
    };
    if let Err(error) = stdout.write_all(&output).and_then(|()| stdout.flush()) {
        let status = &mut statuses[stages.len() - 1];
        if error.kind() == io::ErrorKind::BrokenPipe {
            *status = 141;
        } else {
            let _ = writeln!(params.stderr(shell), "{}: stdout: {error}", last[0]);
            *status = 1;
        }
    }
    if let Some((name, arg)) = completed {
        let _ = shell.resolve_external_command(name);
        shell.update_last_arg_variable(Some(arg));
    }
    Some(statuses)
}

// Resolve through the same hash/PATH policy as SimpleCommand, without
// populating the parent cache (normal pipeline stages run in subshells).
fn stage<'a>(
    command: &'a Command,
    shell: &'a Shell<impl ShellExtensions>,
    single: bool,
    here: &mut Option<&'a str>,
) -> Option<Vec<&'a str>> {
    let Command::Simple(cmd) = command else {
        return None;
    };
    let name = cmd.word_or_name.as_ref()?.value.as_str();
    let (tool, expected) = match name {
        "find" | "/usr/bin/find" => ("find", "/usr/bin/find"),
        "sort" | "/usr/bin/sort" => ("sort", "/usr/bin/sort"),
        "head" | "/usr/bin/head" => ("head", "/usr/bin/head"),
        "wc" | "/usr/bin/wc" => ("wc", "/usr/bin/wc"),
        "grep" | "/usr/bin/grep" => ("grep", "/usr/bin/grep"),
        "cat" | "/bin/cat" => ("cat", "/bin/cat"),
        "ls" | "/bin/ls" => ("ls", "/bin/ls"),
        "sed" | "/usr/bin/sed" => ("sed", "/usr/bin/sed"),
        "tail" | "/usr/bin/tail" => ("tail", "/usr/bin/tail"),
        "cut" | "/usr/bin/cut" => ("cut", "/usr/bin/cut"),
        "nl" | "/usr/bin/nl" => ("nl", "/usr/bin/nl"),
        "tr" | "/usr/bin/tr" => ("tr", "/usr/bin/tr"),
        "rev" | "/usr/bin/rev" => ("rev", "/usr/bin/rev"),
        "comm" | "/usr/bin/comm" => ("comm", "/usr/bin/comm"),
        "stat" | "/usr/bin/stat" => ("stat", "/usr/bin/stat"),
        "date" | "/bin/date" => ("date", "/bin/date"),
        "shasum" | "/usr/bin/shasum" => ("shasum", "/usr/bin/shasum"),
        "basename" | "/usr/bin/basename" => ("basename", "/usr/bin/basename"),
        "dirname" | "/usr/bin/dirname" => ("dirname", "/usr/bin/dirname"),
        "readlink" | "/usr/bin/readlink" => ("readlink", "/usr/bin/readlink"),
        "realpath" | "/bin/realpath" => ("realpath", "/bin/realpath"),
        "uniq" | "/usr/bin/uniq" => ("uniq", "/usr/bin/uniq"),
        "jutils" | "~/.local/bin/jutils" => ("jutils", ""),
        path if path.starts_with('/')
            && path.ends_with("/jutils")
            && literal::literal(path.as_bytes()) =>
        {
            ("jutils", "")
        }
        _ => return None,
    };
    if let Some(prefix) = &cmd.prefix {
        let [CommandPrefixOrSuffixItem::AssignmentWord(_, word)] = prefix.0.as_slice() else {
            return None;
        };
        if tool != "jutils"
            || word.value != "LC_ALL=C"
            || shell.env().get("LC_ALL").is_some_and(|(_, v)| {
                v.is_readonly()
                    || v.is_treated_as_integer()
                    || v.ascii_string().is_none()
                    || !matches!(
                        v.get_update_transform(),
                        crate::variables::ShellVariableUpdateTransform::None
                    )
            })
        {
            return None;
        }
    }
    if shell.funcs().get(name).is_some()
        || shell.builtins().get(name).is_some()
        || shell.aliases().contains_key(name)
        || (tool != "jutils"
            && nix::unistd::access(expected, nix::unistd::AccessFlags::X_OK).is_err())
    {
        return None;
    }
    if tool == "jutils" {
        let path = if name.starts_with('~') {
            shell.home_dir()?.join(".local/bin/jutils")
        } else if name.starts_with('/') {
            name.into()
        } else {
            shell
                .program_location_cache()
                .get(name)
                .or_else(|| shell.resolve_command_in_path(name))?
        };
        if !path.is_absolute() || !compatible_jutils(&path) {
            return None;
        }
    } else if name == tool {
        let system_first = expected.starts_with("/usr/bin/")
            && shell.env_str("PATH")?.split(':').next() == Some("/usr/bin");
        if let Some(cached) = shell.program_location_cache().get(name) {
            if cached != Path::new(expected) {
                return None;
            }
        } else if !system_first && shell.resolve_command_in_path(name)? != Path::new(expected) {
            return None;
        }
    }
    let mut argv = Vec::with_capacity(6);
    argv.push(tool);
    for item in cmd.suffix.iter().flat_map(|s| &s.0) {
        if single
            && tool == "wc"
            && let CommandPrefixOrSuffixItem::IoRedirect(
                brush_parser::ast::IoRedirect::HereDocument(None | Some(0), doc),
            ) = item
            && !doc.requires_expansion
            && here.is_none()
        {
            *here = Some(&doc.doc.value);
            continue;
        }
        let CommandPrefixOrSuffixItem::Word(word) = item else {
            return None;
        };
        let text = word.value.as_str();
        let arg = if literal::literal(text.as_bytes())
            || (text.contains('%')
                && text
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"%_-.+/:".contains(&b)))
        {
            text
        } else if let Some(value) = text.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')) {
            (!value.contains('\'')).then_some(value)?
        } else {
            let value = text.strip_prefix('"')?.strip_suffix('"')?;
            if let Some(name) = value.strip_prefix('$') {
                expansion::string_parameter(shell, name)?
            } else {
                (!value.contains(['"', '`', '\\', '$'])).then_some(value)?
            }
        };
        if argv.len() >= 64 || arg.contains('\0') {
            return None;
        }
        argv.push(arg);
    }
    Some(argv)
}

fn regular_stdin(stdin: io::Stdin, argv: &[&str], c: bool) -> Option<(u8, Vec<u8>)> {
    use std::io::{Seek, SeekFrom};
    use std::os::{
        fd::AsFd,
        unix::fs::{FileExt, MetadataExt},
    };
    let mut input = fs::File::from(stdin.as_fd().try_clone_to_owned().ok()?);
    let meta = input.metadata().ok()?;
    if !meta.is_file() || meta.len() > 8 << 20 {
        return None;
    }
    let output = fs::metadata("/dev/fd/1").ok()?;
    if (meta.dev(), meta.ino()) == (output.dev(), output.ino()) {
        return None;
    }
    let start = input.stream_position().ok()?;
    let mut bytes = vec![0; meta.len().checked_sub(start)? as usize];
    input.read_exact_at(&mut bytes, start).ok()?;
    let result = jutils_reads::filter(argv, &bytes, c)?;
    input.seek(SeekFrom::Start(meta.len())).ok()?;
    Some(result)
}

fn head(stage: &[&str]) -> Option<usize> {
    let n = match stage {
        ["head"] => return Some(10),
        ["head", "-n", n] => n,
        ["head", short] => short.strip_prefix('-')?,
        _ => return None,
    };
    if n.starts_with('0') || !n.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    n.parse::<u16>().ok().map(usize::from)
}

fn count(n: usize) -> Vec<u8> {
    format!("{n:8}\n").into_bytes()
}

/// The JUtils next to this shell searches folders with several readers. What it does not
/// know, it hands to `/usr/bin/grep` in the same process.
pub(crate) fn folder_search(
    shell: &Shell<impl ShellExtensions>,
    program: &Path,
    args: &[String],
) -> Option<std::path::PathBuf> {
    let folders = args.iter().take_while(|arg| *arg != "--").any(|arg| {
        arg == "--recursive"
            || arg.starts_with('-') && !arg.starts_with("--") && arg.contains(['r', 'R'])
    });
    if !folders
        || !shell.options().fuse_pipelines
        || program != Path::new("/usr/bin/grep")
        || !files_of_any_size(shell)
    {
        return None;
    }
    let jutils = std::env::current_exe().ok()?.with_file_name("jutils");
    compatible_jutils(&jutils).then_some(jutils)
}

// A PATH wrapper, unrelated tool or older JUtils must still be executed.
// Check the Mach-O section name on every call, including after replacement.
fn compatible_jutils(path: &Path) -> bool {
    if path.file_name().is_none_or(|n| n != "jutils")
        || nix::unistd::access(path, nix::unistd::AccessFlags::X_OK).is_err()
        || !fs::metadata(path).is_ok_and(|m| m.is_file())
    {
        return false;
    }
    let mut header = [0u8; 32768];
    let Ok(n) = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY)
        .open(path)
        .and_then(|mut file| file.read(&mut header))
    else {
        return false;
    };
    // A thin 64-bit Mach-O executable with the read ABI section.
    &header[..4] == b"\xcf\xfa\xed\xfe"
        && header[12..16] == 2u32.to_le_bytes()
        && memmem::find(&header[..n], b"__jutils_read2\0\0__TEXT\0")
            .is_some_and(|i| header[..n].get(i + 40..i + 48) == Some(1u64.to_le_bytes().as_slice()))
}

fn read(
    cwd: &Path,
    first: &[&str],
    second: &[&str],
    c: bool,
    original: &mut Option<fs::File>,
) -> Option<(u8, Vec<u8>, bool)> {
    if second == ["wc", "-l"] {
        let args = match first {
            ["cat", file] => return Some((0, jutils_reads::count_lines(cwd, file)?, true)),
            ["grep", "-F" | "-nF" | "-Fn", needle, file]
            | ["grep", "-n", "-F", needle, file]
            | ["grep", "-F", "-n", needle, file] => Some(["grep", "-Fc", *needle, *file]),
            ["grep", needle, file] | ["grep", "-n", needle, file] => {
                Some(["grep", "-c", *needle, *file])
            }
            _ => None,
        };
        if let Some(args) = args {
            let (status, total) = jutils_reads::read(cwd, &args, c, original)?;
            let n = std::str::from_utf8(&total).ok()?.trim_end().parse().ok()?;
            return Some((status, count(n), true));
        }
    }
    jutils_reads::read(cwd, first, c, original).map(|(status, bytes)| (status, bytes, false))
}

fn sort(mut bytes: Vec<u8>, limit: Option<usize>) -> Option<Vec<u8>> {
    if bytes.is_empty() {
        return Some(bytes);
    }
    if memchr_iter(b'\n', &bytes).count() > 65536 {
        return None;
    }
    bytes.pop();
    let mut lines = bytes.split(|&b| b == b'\n').collect::<Vec<_>>();
    let n = limit.unwrap_or(lines.len()).min(lines.len());
    if n < lines.len() {
        if bytes.len() >= SHORT {
            return None;
        }
        lines.select_nth_unstable(n);
        lines.truncate(n);
    }
    lines.sort_unstable();
    let mut output = Vec::with_capacity(bytes.len() + 1);
    for record in &lines {
        output.extend_from_slice(record);
        output.push(b'\n');
    }
    Some(output)
}

fn find(shell: &Shell<impl ShellExtensions>, root: &str, args: &[&str]) -> Option<Vec<u8>> {
    let (pattern, files) = match args.strip_suffix(&["-print"]).unwrap_or(args) {
        ["-name", name] => (*name, false),
        ["-name", name, "-type", "f"] | ["-type", "f", "-name", name] => (*name, true),
        _ => return None,
    };
    let key = pattern.strip_prefix('*').unwrap_or(pattern);
    if root.is_empty()
        || root.starts_with(['-', '!', '('])
        || root.ends_with('/')
        || pattern.is_empty()
        || !key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b" ._-+".contains(&b))
    {
        return None;
    }
    let mut walk = Walk {
        key: key.as_bytes(),
        suffix: pattern.starts_with('*'),
        files,
        path: root.as_bytes().to_vec(),
        results: Vec::new(),
    };
    let name = CString::new(shell.absolute_path(root).as_os_str().as_bytes()).ok()?;
    walk.visit(
        libc::AT_FDCWD,
        &name,
        root.rsplit('/').next()?.as_bytes(),
        libc::DT_DIR,
        0,
    )?;
    Some(walk.results)
}

struct Walk<'a> {
    key: &'a [u8],
    suffix: bool,
    files: bool,
    path: Vec<u8>,
    results: Vec<u8>,
}

impl Walk<'_> {
    fn visit(
        &mut self,
        parent: i32,
        entry: &CStr,
        name: &[u8],
        kind: u8,
        depth: usize,
    ) -> Option<()> {
        if kind == libc::DT_UNKNOWN || depth > 64 {
            return None;
        }
        let selected = (!self.files || kind == libc::DT_REG)
            && if self.suffix {
                name.ends_with(self.key)
            } else {
                name == self.key
            };
        if !selected && kind != libc::DT_DIR {
            return Some(());
        }
        let base = self.path.len();
        if depth > 0 {
            self.path.push(b'/');
            self.path.extend_from_slice(name);
        }
        if selected {
            if self.results.len() + self.path.len() + 1 > 2 << 20 {
                return None;
            }
            self.results.extend_from_slice(&self.path);
            self.results.push(b'\n');
        }
        if kind == libc::DT_DIR {
            self.directory(parent, entry, depth)?;
        }
        self.path.truncate(base);
        Some(())
    }

    // Use descriptor-relative opens so a directory replaced by a symlink is never followed.
    fn directory(&mut self, parent: i32, entry: &CStr, depth: usize) -> Option<()> {
        let flags = libc::O_RDONLY
            | libc::O_DIRECTORY
            | libc::O_CLOEXEC
            | libc::O_NOFOLLOW
            | libc::O_NONBLOCK;
        // SAFETY: each call owns its DIR and fd. The name from readdir stays valid
        // until the next read on that stream. Recursion opens an independent stream.
        unsafe {
            let fd = libc::openat(parent, entry.as_ptr(), flags);
            if fd < 0 {
                return None;
            }
            let dir = libc::fdopendir(fd);
            if dir.is_null() {
                libc::close(fd);
                return None;
            }
            let mut ok = libc::faccessat(fd, c".".as_ptr(), libc::X_OK, libc::AT_EACCESS) == 0;
            let errno = libc::__error();
            while ok {
                *errno = 0;
                let item = libc::readdir(dir);
                if item.is_null() {
                    ok = *errno == 0;
                    break;
                }
                let name = CStr::from_ptr((&raw const (*item).d_name).cast());
                if !matches!(name.to_bytes(), b"." | b"..") {
                    ok = self
                        .visit(fd, name, name.to_bytes(), (*item).d_type, depth + 1)
                        .is_some();
                }
            }
            (libc::closedir(dir) == 0 && ok).then_some(())
        }
    }
}
