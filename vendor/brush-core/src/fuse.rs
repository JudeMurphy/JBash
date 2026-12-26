//! Automatic macOS read pipelines. Prepare every result before writing or delegating.
use crate::{ExecutionParameters, Shell, ShellExtensions, expansion, literal};
use brush_parser::ast::{Command, CommandPrefixOrSuffixItem, Pipeline};
use memchr::{memchr, memchr_iter, memmem, memrchr};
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
const FILE_LIMIT: u64 = 8 << 20;

pub(crate) fn run(
    pipeline: &Pipeline,
    shell: &Shell<impl ShellExtensions>,
    params: &ExecutionParameters,
) -> Option<[u8; 3]> {
    let opts = shell.options();
    if !(2..=3).contains(&pipeline.seq.len())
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
    let mut stdout = params.try_stdout(shell)?;
    if stdout.is_terminal() {
        return None;
    }
    let stages = pipeline
        .seq
        .iter()
        .map(|cmd| stage(cmd, shell))
        .collect::<Option<Vec<_>>>()?;
    let first = stages[0].as_slice();
    let second = stages[1].as_slice();
    let last = stages.last()?.as_slice();
    let mut statuses = [0; 3];
    let locale = |category| {
        ["LC_ALL", category, "LANG"]
            .into_iter()
            .find_map(|key| {
                let (_, var) = shell.env().get(key)?;
                if !var.is_exported() {
                    return None;
                }
                var.ascii_string().filter(|s| !s.is_empty())
            })
            .unwrap_or("C")
    };
    let output = match first {
        ["find", root, args @ ..]
            if second == ["sort"] || (second == ["wc", "-l"] && stages.len() == 2) =>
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
        ["cat", file] if stages.len() == 2 && second == ["wc", "-l"] => {
            count(memchr_iter(b'\n', &read(shell, file)?).count())
        }
        ["grep", args @ ..] if stages.len() == 2 => {
            let limit = if second == ["wc", "-l"] {
                None
            } else {
                Some(head(second)?)
            };
            let (result, matched) = grep(shell, args, limit, locale("LC_CTYPE"))?;
            statuses[0] = u8::from(!matched);
            result
        }
        _ => return None,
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
    Some(statuses)
}

// Resolve through the same hash/PATH policy as SimpleCommand, without
// populating the parent cache (normal pipeline stages run in subshells).
fn stage<'a>(command: &'a Command, shell: &'a Shell<impl ShellExtensions>) -> Option<Vec<&'a str>> {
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
        _ => return None,
    };
    if cmd.prefix.is_some()
        || shell.funcs().get(name).is_some()
        || shell.builtins().get(name).is_some()
        || shell.aliases().contains_key(name)
        || nix::unistd::access(expected, nix::unistd::AccessFlags::X_OK).is_err()
    {
        return None;
    }
    if name == tool {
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
        let CommandPrefixOrSuffixItem::Word(word) = item else {
            return None;
        };
        let text = word.value.as_str();
        let arg = if literal::literal(text.as_bytes()) {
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
        if argv.len() >= 6 || arg.contains('\0') {
            return None;
        }
        argv.push(arg);
    }
    Some(argv)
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

fn read(shell: &Shell<impl ShellExtensions>, file: &str) -> Option<Vec<u8>> {
    if file.starts_with('-') || file.is_empty() || file.starts_with("/dev/") {
        return None;
    }
    let path = shell.absolute_path(file);
    let m = fs::symlink_metadata(&path).ok()?;
    if !m.is_file() || m.len() > FILE_LIMIT {
        return None;
    }
    let f = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_NOCTTY)
        .open(path)
        .ok()?;
    if !f.metadata().ok()?.is_file() {
        return None;
    }
    let mut bytes = Vec::with_capacity(m.len() as usize + 1);
    f.take(FILE_LIMIT + 1).read_to_end(&mut bytes).ok()?;
    (bytes.len() as u64 <= FILE_LIMIT).then_some(bytes)
}

fn grep(
    shell: &Shell<impl ShellExtensions>,
    args: &[&str],
    limit: Option<usize>,
    locale: &str,
) -> Option<(Vec<u8>, bool)> {
    let (number, fixed, needle, file) = match args {
        [needle, file] => (false, false, *needle, *file),
        ["-n", "-F", needle, file] | ["-F", "-n", needle, file] => (true, true, *needle, *file),
        [flag @ ("-n" | "-F" | "-Fn" | "-nF"), needle, file] => {
            (flag.contains('n'), flag.contains('F'), *needle, *file)
        }
        _ => return None,
    };
    if needle.is_empty()
        || needle.len() > 4096
        || needle.starts_with('-')
        || needle.contains('\n')
        || (!fixed
            && !needle
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b" _-".contains(&b)))
    {
        return None;
    }
    let bytes = read(shell, file)?;
    if memchr(0, &bytes).is_some() {
        return None;
    }
    // A valid UTF-8 literal cannot start inside another scalar.
    if !matches!(locale, "C" | "POSIX") {
        if locale != "UTF-8" && !locale.ends_with(".UTF-8") {
            return None;
        }
        std::str::from_utf8(&bytes).ok()?;
    }
    let pattern = memmem::Finder::new(needle);
    let mut rest = bytes.as_slice();
    let mut result = Vec::new();
    let mut keep = None;
    let (mut matches, mut line) = (0, 0);
    while let Some(pos) = pattern.find(rest) {
        let end = pos + memchr(b'\n', &rest[pos..]).unwrap_or(rest.len() - pos);
        matches += 1;
        if let Some(max) = limit {
            if number {
                line += memchr_iter(b'\n', &rest[..pos]).count() + 1;
                write!(result, "{line}:").ok()?;
            }
            let start = memrchr(b'\n', &rest[..pos]).map_or(0, |i| i + 1);
            if result.len() + end - start >= SHORT {
                return None;
            }
            result.extend_from_slice(&rest[start..end]);
            result.push(b'\n');
            if matches == max {
                keep = Some(result.len());
            }
        }
        rest = rest.get(end + 1..).unwrap_or_default();
    }
    if limit.is_none() {
        result = count(matches);
    }
    if let Some(n) = keep {
        result.truncate(n);
    }
    Some((result, matches != 0))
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
