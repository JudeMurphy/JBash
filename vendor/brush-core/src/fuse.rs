//! Automatic macOS reads and pipelines. Prepare every result before writing or delegating.
use crate::{
    ExecutionParameters, Shell, ShellExtensions, env::EnvironmentScope, expansion, harmless, interp,
    literal, openfiles::OpenFile,
};
use brush_parser::ast::{
    Command, CommandPrefixOrSuffixItem as Item, IoFileRedirectKind as Kind,
    IoFileRedirectTarget as Target, IoHereDocument, IoRedirect, Pipeline, SimpleCommand,
};
use memchr::{memchr_iter, memmem};
use std::{
    ffi::{CStr, CString},
    fs::{self, OpenOptions},
    io::{self, Read, Write},
    os::{
        fd::AsRawFd as _,
        unix::{
            ffi::OsStrExt,
            fs::{MetadataExt as _, OpenOptionsExt},
        },
    },
    path::Path,
    sync::Mutex,
};

// An early head can change upstream PIPESTATUS through SIGPIPE. A Darwin pipe takes this
// much before its writer has to wait, so up to here the writer may also end with 0.
const SHORT: usize = 65536;
/// A search often names all files of a folder with `folder/*.py`. The size of all words has its
/// own limit.
const SEARCH_WORDS: usize = 4096;
/// The filters of macOS write so much at a time into a pipe.
const BLOCK: usize = 16 << 10;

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
    fd: Option<std::os::fd::RawFd>,
) -> Option<()> {
    use crate::variables::ShellValue;
    if fd.is_some_and(|fd| !jutils_reads::stdio::writable(fd))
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

/// Where a pipeline reads from and writes to, as far as its redirections say.
#[derive(Default)]
struct Files<'a> {
    document: Option<&'a IoHereDocument>,
    input: Option<&'a str>,
    /// The redirections of the last command, in order.
    output: Vec<&'a IoRedirect>,
    /// Whether they give the standard output another place.
    moved: bool,
    /// Where PATH leads for the last command, if that is a tool of macOS and not remembered yet.
    found: &'static str,
    /// Where the messages of a first command go that is not the last one.
    errors: Errors,
}

#[derive(Clone, Copy, Default, PartialEq)]
enum Errors {
    #[default]
    Shown,
    Dropped,
    /// To the next command, with the answer.
    Piped,
}

/// The standard input of the first command.
enum Input {
    Document(String),
    File(fs::File),
}

/// What the programs can use when this process has no answer.
#[derive(Default)]
pub(crate) struct Left {
    /// The input of a `cat` whose filter has to read it again.
    pub(crate) original: Option<fs::File>,
    /// So many lines of a search are enough for its reader.
    pub(crate) lines: Option<usize>,
}

struct Results<'a> {
    bytes: Vec<u8>,
    statuses: [u8; 8],
    search_miss: bool,
    /// The code of a search with ripgrep when its reader leaves before it has all of the answer.
    unread: Option<u8>,
    /// What a search says on standard error, each with the bytes of its answer before it.
    errors: Vec<(usize, Vec<u8>)>,
    /// The name and last word of a single command.
    completed: Option<(&'a str, String)>,
}

/// Runs a pipeline of known reads in this process. Nothing is written or changed before all
/// of it is certain, so with `None` the caller starts over with the programs.
pub(crate) async fn run(
    pipeline: &Pipeline,
    shell: &mut Shell<impl ShellExtensions>,
    params: &ExecutionParameters,
    left: &mut Left,
) -> Option<[u8; 8]> {
    if !allowed(pipeline, shell) {
        return None;
    }
    let mut files = Files::default();
    let last = pipeline.seq.len() - 1;
    // Keep builtins and unrelated commands off the descriptor/locale path.
    let commands = pipeline
        .seq
        .iter()
        .enumerate()
        .map(|(at, command)| stage(command, shell, (at == 0, at == last), &mut files))
        .collect::<Option<Vec<_>>>()?;
    // Programs start in a folder that is deleted, but nothing here can.
    shell.look_for_folder();
    if shell.is_lost() {
        return None;
    }
    let stdout = if files.moved {
        None
    } else {
        Some(params.try_stdout(shell).filter(|out| !out.is_terminal())?)
    };
    let mut words = Vec::with_capacity(commands.len());
    for &(command, tool, _) in &commands {
        words.push(expand(command, tool, shell, params).await?);
    }
    let mut stages: Vec<Vec<&str>> = words
        .iter()
        .map(|argv| argv.iter().map(String::as_str).collect())
        .collect();
    // A filter of JUtils does the same as the tool of that name.
    for stage in stages.iter_mut().skip(1) {
        if stage[0] == "jutils" && stage.len() > 1 {
            stage.remove(0);
        }
    }
    let input = if let Some(doc) = files.document {
        let text = if !doc.requires_expansion {
            doc.doc.flatten()
        } else if quiet(&doc.doc.value, shell) {
            let text = expansion::basic_expand_heredoc_word(shell, params, &doc.doc).await;
            text.ok()?
        } else {
            return None;
        };
        Some(Input::Document(text))
    } else if let Some(word) = files.input {
        let path = place(word, shell, params).await?;
        Some(Input::File(regular(&path)?))
    } else {
        None
    };
    let mut output = None;
    let mut new = false;
    for redirect in &files.output {
        if let IoRedirect::File(_, _, Target::Filename(word)) | IoRedirect::OutputAndError(word, _) =
            redirect
            && word.value != "/dev/null"
        {
            let path = place(&word.value, shell, params).await?;
            let known = separate(&path, &stages, input.as_ref(), shell)?;
            // A search leaves one file out, and a list of names has the new file in it.
            // The shell empties a file with rules before ripgrep reads them.
            if searches(&stages[0])
                && (output.is_some()
                    || known.is_none() && stages[0].contains(&"--files")
                    || known.is_some() && has_rules(&path))
            {
                return None;
            }
            new |= known.is_none();
            // What the file has already is found, unless ripgrep itself writes there.
            let keeps = matches!(
                redirect,
                IoRedirect::File(_, Kind::Append, _) | IoRedirect::OutputAndError(_, true)
            );
            output = Some(known.filter(|_| !keeps || stages.len() == 1));
        }
    }
    let fd = match &stdout {
        Some(out) => Some(out.try_borrow_as_fd().ok()?.as_raw_fd()),
        None => None,
    };
    check_process_limits(shell, &stages, fd)?;
    let scoped: Vec<bool> = commands.iter().map(|&(_, _, scoped)| scoped).collect();
    let mut results = guarded(|| {
        read_all(
            &commands,
            &stages,
            &scoped,
            input,
            shell,
            params,
            &stdout,
            files.output.is_empty(),
            output.flatten(),
            files.errors,
            left,
        )
    })?;
    // A path that is missing now could be the file that the shell makes for the output.
    if new && results.statuses[0] == 2 {
        return None;
    }
    let mut moved = None;
    if !files.output.is_empty() {
        let mut own = params.clone();
        for redirect in &files.output {
            interp::setup_redirect(shell, &mut own, redirect)
                .await
                .ok()?;
        }
        moved = Some(own);
    }
    if !results.errors.is_empty() && (last == 0 || files.errors == Errors::Shown) {
        let own = moved.as_ref().filter(|_| last == 0).unwrap_or(params);
        let mut stderr = own.try_stderr(shell)?;
        let place = |file: &OpenFile| {
            let meta = nix::sys::stat::fstat(file.try_borrow_as_fd().ok()?).ok()?;
            // All TCP connections have the number 0.
            (meta.st_ino != 0).then_some((meta.st_dev, meta.st_ino, meta.st_blksize))
        };
        let answer = own.try_stdout(shell).filter(|_| last == 0);
        let same = answer.and_then(|out| place(&out)).filter(|out| place(&stderr) == Some(*out));
        match same.map(|(.., block)| usize::try_from(block).unwrap_or(0).max(1 << 10)) {
            // Lines that would be out before the last message.
            Some(block) if results.errors.last().is_some_and(|(at, _)| *at > block) => {
                results.bytes = among(results.bytes, &results.errors, block);
            }
            _ => {
                let rows: Vec<u8> = results.errors.iter().flat_map(|(_, row)| row).copied().collect();
                stderr.write_all(&rows).ok()?;
            }
        }
    }
    let params = moved.as_ref().unwrap_or(params);
    let mut stdout = params.try_stdout(shell)?;
    if results.search_miss {
        // One atomic pipe write. If the reader closed, let JUtils handle SIGPIPE.
        params
            .try_stderr(shell)?
            .write_all(b"jutils: rg before :: returned 1\n")
            .ok()?;
    }
    let rg = searches(&stages[last]);
    let cut = if rg {
        jutils_reads::last_piece(&results.bytes)
    } else {
        results.bytes.len()
    };
    let mut write = |bytes: &[u8]| stdout.write_all(bytes).and_then(|()| stdout.flush());
    let written = write(&results.bytes[..cut]).and_then(|()| {
        write(&results.bytes[cut..]).or_else(|error| {
            // ripgrep ends without a signal, and here it does not look any more.
            (error.kind() == io::ErrorKind::BrokenPipe)
                .then_some(())
                .ok_or(error)
        })
    });
    if let Err(error) = written {
        let status = &mut results.statuses[last];
        if error.kind() == io::ErrorKind::BrokenPipe {
            *status = if rg { results.unread.unwrap_or(1) } else { 141 };
        } else {
            let tool = stages[last].iter().find(|word| !matches!(**word, "jutils" | "batch"));
            let (text, code) = match *tool.unwrap_or(&"jutils") {
                "git" => ("fatal: write failure on standard output".to_owned(), 128),
                "rg" => ("rg: stdout".to_owned(), 2),
                tool @ ("grep" | "sort") => (format!("{tool}: stdout"), 2),
                tool => (format!("{tool}: stdout"), 1),
            };
            // The programs of macOS do not name the number of the error.
            let error = error.to_string();
            let error = error.split(" (os error").next().filter(|_| !rg).unwrap_or(&error);
            let _ = writeln!(params.stderr(shell), "{text}: {error}");
            *status = code;
        }
    }
    if let Some((name, arg)) = results.completed {
        // Only a bare command name belongs in the PATH cache.
        if name == commands[0].1 {
            // In a scope of its own, as a command. The one around it can be that of an `eval`.
            let mut scoped = shell.enter_scope(EnvironmentScope::Command);
            if files.found.is_empty() {
                let _ = scoped.resolve_external_command(name);
            } else {
                scoped.remember_place(name.to_owned(), files.found.into());
                scoped.program_location_cache_mut().count(name);
            }
        }
        shell.update_last_arg_variable(Some(arg));
    }
    Some(results.statuses)
}

/// A fault in a read must not end the script. Nothing is written yet, so the programs run.
fn guarded<T>(read: impl FnOnce() -> Option<T>) -> Option<T> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        #[cfg(debug_assertions)]
        assert!(std::env::var_os("JBASH_TEST_FAULT").is_none(), "asked for");
        read()
    }))
    .unwrap_or(None)
}

/// Whether no option, trap or variable changes what the commands do.
fn allowed(pipeline: &Pipeline, shell: &Shell<impl ShellExtensions>) -> bool {
    let opts = shell.options();
    (1..=8).contains(&pipeline.seq.len())
        && pipeline.timed.is_none()
        && !opts.interactive
        && !opts.posix_mode
        && !opts.enable_job_control
        && !opts.run_last_pipeline_cmd_in_current_shell
        && !opts.print_commands_and_arguments
        && !opts.do_not_execute_commands
        && !opts.expand_aliases
        && !opts.enable_debugger
        && shell.working_dir().is_absolute()
        && shell.traps().is_empty()
        && !crate::commands::caller_ignores_sigpipe()
        && shell
            .env()
            .get("COMMAND_MODE")
            .is_none_or(|(_, v)| v.ascii_string() == Some("unix2003"))
        && !["GREP_OPTIONS", "POSIXLY_CORRECT"]
            .iter()
            .any(|key| shell.env().is_set(key))
}

/// Whether expanding this text a second time gives the same and changes nothing. No command,
/// arithmetic, assignment or error message may be in it.
fn quiet(text: &str, shell: &Shell<impl ShellExtensions>) -> bool {
    harmless::harmless(text, &|name| {
        // Its value could be an expression of its own.
        !harmless::CHANGING.contains(&name)
            && shell.env_str(name).is_some_and(|v| {
                (1..10).contains(&v.len()) && v.bytes().all(|b| b.is_ascii_digit())
            })
    })
}

/// The words of a command, the name of the tool first.
async fn expand(
    command: &SimpleCommand,
    tool: &str,
    shell: &mut Shell<impl ShellExtensions>,
    params: &ExecutionParameters,
) -> Option<Vec<String>> {
    let mut argv = Vec::with_capacity(6);
    argv.push(tool.to_owned());
    for item in command.suffix.iter().flat_map(|s| &s.0) {
        let Item::Word(word) = item else {
            continue;
        };
        let text = word.value.as_str();
        let plain = |b: u8| b.is_ascii_alphanumeric() || b"%_-.+/:".contains(&b);
        if literal::literal(text.as_bytes()) || (text.contains('%') && text.bytes().all(plain)) {
            argv.push(text.to_owned());
        } else if let Some(value) = expansion::borrow_word(shell, text, false) {
            argv.push(value.into_owned());
        } else if quiet(text, shell) {
            expansion::append_word(shell, params, text, &mut argv)
                .await
                .ok()?;
        } else {
            return None;
        }
        let search = tool == "rg" || tool == "jutils" && argv.get(1).is_some_and(|word| word == "rg");
        if argv.len() > if search { SEARCH_WORDS } else { 64 } {
            return None;
        }
    }
    (!argv.iter().any(|arg| arg.contains('\0'))).then_some(argv)
}

/// The path in a redirection.
async fn place(
    word: &str,
    shell: &mut Shell<impl ShellExtensions>,
    params: &ExecutionParameters,
) -> Option<std::path::PathBuf> {
    if !quiet(word, shell) {
        return None;
    }
    let mut fields: Vec<String> = Vec::with_capacity(1);
    expansion::append_word(shell, params, word, &mut fields)
        .await
        .ok()?;
    let [path] = fields.as_slice() else {
        return None;
    };
    (!path.is_empty()).then(|| shell.absolute_path(Path::new(path)))
}

fn regular(path: &Path) -> Option<fs::File> {
    if jutils_reads::private_path(path.as_os_str().as_bytes()) {
        return None;
    }
    // Whoever writes to a FIFO would go on as soon as this opens it.
    fs::metadata(path).ok().filter(fs::Metadata::is_file)?;
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY)
        .open(path)
        .ok()?;
    let meta = file.metadata().ok()?;
    (meta.is_file() && meta.len() <= 8 << 20).then_some(file)
}

/// Whether this is a search of files or folders. Its first word is the name of the tool.
fn searches(first: &[&str]) -> bool {
    matches!(first, ["rg", ..] | ["jutils", "rg", ..])
}

/// Whether Git or ripgrep could read rules or settings from a file of this name.
fn has_rules(path: &Path) -> bool {
    let Ok(real) = fs::canonicalize(path) else {
        return true;
    };
    let name = real.file_name().unwrap_or_default().to_string_lossy();
    let name = name.to_lowercase();
    ["ignore", "exclude", "config"]
        .iter()
        .any(|part| name.contains(part))
}

/// Whether macOS grep searches folders here. `source` starts with the name of the tool.
fn recursive(source: &[&str]) -> bool {
    matches!(source, ["grep", args @ ..] if jutils_reads::recursive(args))
}

/// The shell empties the file for the output before the programs read, here it is emptied
/// afterwards. That is the same only if no command can see the file. Its device and number come
/// back if it is there already.
fn separate(
    output: &Path,
    stages: &[Vec<&str>],
    input: Option<&Input>,
    shell: &Shell<impl ShellExtensions>,
) -> Option<Option<(u64, u64)>> {
    let words = || stages.iter().flatten().copied();
    if words().any(|word| matches!(word, "ls" | "find" | "stat")) {
        return None;
    }
    // A list of changed files has the new file in it, too.
    if stages[0][0] == "git"
        && (jutils_reads::git_state(&stages[0][1..]) || seen_by_git(output, &stages[0]))
    {
        return None;
    }
    let known = match fs::metadata(output) {
        Ok(meta) if meta.is_file() => (meta.dev(), meta.ino()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Some(None),
        _ => return None,
    };
    let same = |meta: io::Result<fs::Metadata>| meta.is_ok_and(|m| (m.dev(), m.ino()) == known);
    let read = matches!(input, Some(Input::File(file)) if same(file.metadata()))
        || words().any(|word| same(fs::metadata(shell.absolute_path(Path::new(word)))));
    (!read).then_some(Some(known))
}

/// Whether Git could find this file, which the shell makes or empties before Git starts: as a
/// part of a repository, as settings, or as a file with the name of a revision.
fn seen_by_git(output: &Path, words: &[&str]) -> bool {
    let name = output.to_string_lossy().to_lowercase();
    let settings = [".gitconfig", "gitconfig", "config"];
    let inside = |folder: &Path| {
        let there = |name| fs::symlink_metadata(folder.join(name)).is_ok();
        folder.ends_with(".git") || there("HEAD") && there("objects")
    };
    let Some(folder) = output.parent().and_then(|p| fs::canonicalize(p).ok()) else {
        return true;
    };
    settings.iter().any(|end| Path::new(&name).ends_with(end))
        || words
            .iter()
            .any(|word| !word.is_empty() && Path::new(&name).ends_with(word.to_lowercase()))
        || folder.ancestors().any(inside)
}

/// Whether macOS has the locale of every category. If it lacks one, programs use `C` for all.
fn locales_exist<'a>(exported: impl Fn(&'static str) -> Option<&'a str>) -> bool {
    let all = exported("LC_ALL");
    if matches!(all, Some("C" | "en_US.UTF-8" | "C.UTF-8")) {
        return true;
    }
    let lang = exported("LANG");
    let exists = |category| {
        let name = all.or_else(|| exported(category)).or(lang).unwrap_or("C");
        matches!(name, "C" | "POSIX" | "C.UTF-8" | "en_US.UTF-8")
            || category == "LC_CTYPE" && name == "UTF-8"
            || !name.contains('/')
                && Path::new("/usr/share/locale")
                    .join(name)
                    .join(category)
                    .exists()
    };
    [
        "LC_COLLATE",
        "LC_CTYPE",
        "LC_MESSAGES",
        "LC_MONETARY",
        "LC_NUMERIC",
        "LC_TIME",
    ]
    .into_iter()
    .all(exists)
}

fn diagnostic_pipe(stderr: Option<OpenFile>) -> bool {
    let Some(OpenFile::Stderr(fd)) = stderr else {
        return false;
    };
    !jutils_reads::stdio::inherited_closed(fd.as_raw_fd())
        && jutils_reads::stdio::writable(fd.as_raw_fd())
        && nix::sys::stat::fstat(fd).is_ok_and(|s| s.st_mode & libc::S_IFMT == libc::S_IFIFO)
}

#[allow(clippy::too_many_arguments)]
fn read_all<'a>(
    commands: &[(&'a SimpleCommand, &str, bool)],
    stages: &[Vec<&str>],
    scoped: &[bool],
    input: Option<Input>,
    shell: &Shell<impl ShellExtensions>,
    params: &ExecutionParameters,
    stdout: &Option<OpenFile>,
    in_place: bool,
    output: Option<(u64, u64)>,
    messages: Errors,
    left: &mut Left,
) -> Option<Results<'a>> {
    let opts = shell.options();
    let single = stages.len() == 1;
    let first = stages[0].as_slice();
    if stages.iter().any(|stage| stage.contains(&"rg")) {
        use nix::sys::signal::{SigSet, Signal};
        // When no signal is delivered JUtils treats EPIPE on a search as success.
        if shell.env().is_set("RIPGREP_CONFIG_PATH")
            || SigSet::thread_get_mask().ok()?.contains(Signal::SIGPIPE)
        {
            return None;
        }
        if let Some(out) = stdout {
            let fd = out.try_borrow_as_fd().ok()?;
            // SAFETY: this reads the flag on a borrowed pipe or socket without changing it.
            if unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_GETNOSIGPIPE) } != 0 {
                return None;
            }
        }
    }
    let second = stages.get(1).map_or(&[][..], Vec::as_slice);
    let last = stages.last()?.as_slice();
    let mut statuses = [0; 8];
    let exported = |key| {
        let (_, var) = shell.env().get(key)?;
        if !var.is_exported() {
            return None;
        }
        Some(var.ascii_string().unwrap_or("unknown")).filter(|s| !s.is_empty())
    };
    let locale = |category| {
        ["LC_ALL", category, "LANG"]
            .into_iter()
            .find_map(exported)
            .unwrap_or("C")
    };
    if scoped.contains(&false) && !locales_exist(exported) {
        return None;
    }
    let ctype = locale("LC_CTYPE");
    let shell_c = matches!(ctype, "C" | "POSIX");
    let bytewise = matches!(locale("LC_COLLATE"), "C" | "POSIX");
    // Without it a range such as `[a-z]` has other letters in it than the reader thinks.
    if shell_c && !bytewise && scoped.contains(&false) {
        return None;
    }
    let scoped_c = scoped[0];
    let c = scoped_c || shell_c;
    let mut completed = None;
    let mut search_miss = false;
    let (mut threads, mut unread) = (false, None);
    let mut errors = Vec::new();
    // These paths can replace several live pipes and child stdio handles.
    // Probe actual headroom, including inherited descriptors, before reading.
    if let Some(stdout) = stdout
        && (matches!(input, Some(Input::Document(_)))
            || (first[0] == "cat" && stages.len() > 2 && last == ["wc", "-l"]))
    {
        let fd = stdout.try_borrow_as_fd().ok()?;
        let mut reserve = Vec::with_capacity(4 * stages.len() + 4);
        for _ in 0..(4 * stages.len() + 4) {
            reserve.push(fd.try_clone_to_owned().ok()?);
        }
    }
    let bytes = match first {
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
            if input.is_some() {
                return None;
            }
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
            // The reader orders text as `C` or as American English does.
            let english = ["LC_COLLATE", "LC_CTYPE"]
                .iter()
                .all(|key| locale(key) == "en_US.UTF-8");
            let ordered = english || shell_c && bytewise;
            if first.contains(&"ls")
                && (!(scoped_c || ordered)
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
            if first.contains(&"date")
                && !scoped_c
                && !matches!(locale("LC_TIME"), "C" | "POSIX" | "C.UTF-8" | "en_US.UTF-8")
            {
                return None;
            }
            if (!c || !single && !shell_c) && !ctype.ends_with(".UTF-8") && ctype != "UTF-8" {
                return None;
            }
            // A prefix assignment applies only to the first jutils invocation.
            // Its own batch is checked above. Every ordinary filter inherits the shell locale.
            if !ordered
                && stages
                    .iter()
                    .zip(scoped)
                    .any(|(stage, scoped)| !scoped && matches!(stage[0], "sort" | "uniq" | "comm"))
            {
                return None;
            }
            let mut filters = stages[1..].iter().take_while(|stage| head(stage).is_none());
            let at_once = shell.statuses_unread() && filters.all(|stage| hands_on(stage));
            let source = first.strip_prefix(&["jutils"]).unwrap_or(first);
            // The file that takes the answer.
            let target = || {
                let fd = stdout.as_ref()?.try_borrow_as_fd().ok()?;
                let file = nix::sys::stat::fstat(fd).ok()?;
                (file.st_mode & libc::S_IFMT == libc::S_IFREG)
                    .then_some((file.st_dev as u64, file.st_ino))
            };
            let (status, bytes, paired) = if let ["git", args @ ..] = first {
                // A redirect can truncate the index and a pipeline can close early.
                if matches!(args, ["ls-files", ..] | ["-C", _, "ls-files", ..])
                    && (params.piped || !single || stdout.is_none())
                {
                    return None;
                }
                let long = by_file(args);
                if input.is_some() || long && params.piped && !shell.statuses_unread() {
                    return None;
                }
                if !single {
                    let mut readers = stages[1..].iter().take_while(|stage| !waits(stage));
                    if long && !shell.statuses_unread() && readers.any(|stage| leaves(stage)) {
                        return None;
                    }
                    // Nothing is read for a filter that is not known here, or for one that can end
                    // before all changes are written.
                    let text = vec![b'\n'; if long { 5000 } else { 1 }];
                    let c = |index: usize| shell_c || scoped[index];
                    pass(stages, 1, false, at_once, c, text, &mut [0; 8])?;
                    left.lines = taken(&stages[1..]).filter(|_| args.contains(&"grep"));
                }
                let name = commands[0].0.word_or_name.as_ref()?.value.as_str();
                let (status, bytes) = git(shell, name, args, target())?;
                (status, bytes, false)
            } else if input.is_none() && (searches(first) || recursive(source)) {
                let args = &source[1..];
                let grep = source[0] == "grep";
                // How macOS grep ends depends on the moment when its reader leaves.
                if grep
                    && (stdout.is_none()
                        || !shell.statuses_unread()
                            && !stages[1..].iter().all(|stage| stays(stage)))
                {
                    return None;
                }
                let output = output.or_else(|| target().filter(|_| single));
                let merged = !single && messages == Errors::Piped;
                let run = |enough: Option<&Enough<'_>>| {
                    let mut found = if grep {
                        let (cwd, block) = (shell.working_dir(), if merged { BLOCK } else { 1 });
                        jutils_reads::grep_folders(cwd, args, c, output, block, enough)?
                    } else {
                        search(shell, params, args, output, enough)?
                    };
                    if merged {
                        found.bytes = among(found.bytes, &found.errors, BLOCK);
                    }
                    Some(found)
                };
                let c = |index: usize| shell_c || scoped[index];
                // A long search must not turn out useless because a filter is not known here.
                pass(stages, 1, true, at_once, c, b"\n".to_vec(), &mut [0; 8])?;
                let enough = enough(stages, at_once, c);
                let mut found = run(enough.as_deref())?;
                if found.early {
                    let (text, gone) =
                        pass(stages, 1, true, at_once, c, found.bytes, &mut statuses)?;
                    if gone {
                        statuses[0] = found.code;
                        return Some(Results {
                            bytes: text,
                            statuses,
                            search_miss,
                            unread,
                            errors: found.errors,
                            completed,
                        });
                    }
                    // The filters leave so little that they would have read on.
                    found = run(None)?;
                }
                threads = found.threads;
                unread = Some(found.unread).filter(|_| single);
                errors = found.errors;
                (found.code, found.bytes, false)
            } else if let Some(input) = input {
                let (status, bytes) = from_input(input, first, c)?;
                (status, bytes, false)
            } else if single
                && in_place
                && c
                && first.starts_with(&["jutils", "batch", "rg"])
                && first.contains(&"head")
                && !first.contains(&":::")
                && diagnostic_pipe(params.try_stderr(shell))
            {
                let (code, bytes) =
                    jutils_reads::single_search(shell.working_dir(), &first[2..], c)?;
                search_miss = code == 1;
                (code, bytes, false)
            } else if matches!(source, ["head" | "tail", ..])
                && matches!(second, ["cut", flag] if flag.starts_with("-c1-"))
            {
                let bytes = jutils_reads::preview(
                    shell.working_dir(),
                    source,
                    second,
                    shell_c || scoped[1],
                )?;
                (0, bytes, true)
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
                    // The input moves on, so nothing may go wrong afterwards.
                    let OpenFile::Stdin(stdin) = params.try_stdin(shell).filter(|_| in_place)?
                    else {
                        return None;
                    };
                    let (status, data) = regular_stdin(stdin, first, c)?;
                    (status, data, false)
                } else {
                    read(shell.working_dir(), stages, c, &mut left.original)?
                }
            } else {
                read(shell.working_dir(), stages, c, &mut left.original)?
            };
            statuses[0] = status;
            if single {
                let name = commands[0].0.word_or_name.as_ref()?.value.as_str();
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
                let c = |index: usize| shell_c || scoped[index];
                let from = if paired { 2 } else { 1 };
                pass(stages, from, threads, at_once, c, bytes, &mut statuses)?.0
            }
        }
    };
    Some(Results {
        bytes,
        statuses,
        search_miss,
        unread,
        errors,
        completed,
    })
}

/// Runs what ripgrep would do for these files and folders. It can stop with `enough` of it.
fn search(
    shell: &Shell<impl ShellExtensions>,
    params: &ExecutionParameters,
    args: &[&str],
    output: Option<(u64, u64)>,
    enough: Option<&Enough<'_>>,
) -> Option<jutils_reads::Search> {
    // Git's list of ignored files is looked for where this process has its home.
    let same = |key: &&str| shell.env_str(key).as_deref() == std::env::var(key).ok().as_deref();
    if !["HOME", "XDG_CONFIG_HOME"].iter().all(same) {
        return None;
    }
    let stdin = params.try_stdin(shell)?;
    let ignored = jutils_reads::rg_ignores(stdin.try_borrow_as_fd().ok()?.as_raw_fd());
    jutils_reads::rg(shell.working_dir(), args, output, ignored, enough)
}

/// Puts messages between lines that a program writes in blocks of this size, a full one only when
/// the next byte comes. ripgrep looks at all paths before it has the first answer, so its messages
/// stand at the start.
fn among(lines: Vec<u8>, errors: &[(usize, Vec<u8>)], block: usize) -> Vec<u8> {
    if errors.is_empty() {
        return lines;
    }
    let mut all = Vec::with_capacity(lines.len());
    let mut from = 0;
    for (at, row) in errors {
        let at = at.saturating_sub(1) / block * block;
        all.extend_from_slice(&lines[from..at]);
        all.extend_from_slice(row);
        from = at;
    }
    all.extend_from_slice(&lines[from..]);
    all
}

/// Gets each piece of what the first command finds and tells when nobody reads any more.
type Enough<'a> = dyn Fn(&[u8]) -> bool + Sync + 'a;

/// What a search has given to its reader so far.
#[derive(Default)]
struct Given {
    /// What the filters have not seen yet, and how many lines it has to have for them.
    text: Vec<u8>,
    due: usize,
    rows: usize,
    bytes: usize,
    /// Lines that come to `head`.
    left: usize,
}

/// Counts what comes to `head`. With `at_once` its last line ends the search. Without it there
/// has to be so much more that the commands before it are likely to end early too.
fn enough<'a>(
    stages: &'a [Vec<&'a str>],
    at_once: bool,
    c: impl Fn(usize) -> bool + Sync + 'a,
) -> Option<Box<Enough<'a>>> {
    let at = stages.iter().position(|stage| head(stage).is_some())?;
    let wanted = head(&stages[at]).filter(|_| !stages[1..at].iter().any(|stage| waits(stage)))?;
    let bytes = match at {
        1 => 0,
        2 => 2 * BLOCK,
        _ => 2 * SHORT,
    };
    let count = |text: &[u8]| memchr_iter(b'\n', text).count();
    let given = Mutex::new(Given::default());
    Some(Box::new(move |piece: &[u8]| {
        let given = &mut *given.lock().unwrap();
        given.rows += count(piece);
        given.bytes += piece.len();
        if !at_once {
            return given.rows >= wanted && given.bytes >= bytes;
        }
        given.text.extend_from_slice(piece);
        if given.rows < given.due.max(wanted) {
            return false;
        }
        let mut text = std::mem::take(&mut given.text);
        for (index, stage) in stages[..at].iter().enumerate().skip(1) {
            if stage.as_slice() != ["cat"] {
                let kept = jutils_reads::filter(stage, &text, c(index));
                text = kept.map(|(_, text)| text).unwrap_or_default();
            }
        }
        given.left += count(&text);
        // If the filters go on to leave as little, the next look is the last one.
        let missing = wanted.saturating_sub(given.left);
        given.due = given.rows + (missing * given.rows / given.left.max(1)).clamp(1, given.rows);
        missing == 0
    }))
}

/// Whether this filter passes each line on before it knows the next one, and nothing in between.
fn hands_on(stage: &[&str]) -> bool {
    match stage {
        ["cat" | "rev"] | ["cut" | "tr", ..] => true,
        ["grep" | "rg", args @ ..] => (args.iter().filter_map(|arg| arg.strip_prefix('-')))
            .all(|letters| letters.bytes().all(|letter| b"EFeinovwx".contains(&letter))),
        _ => false,
    }
}

/// Whether this filter reads everything.
fn stays(stage: &[&str]) -> bool {
    hands_on(stage) || matches!(stage[0], "sort" | "tail" | "uniq" | "wc")
}

/// Whether this filter reads everything before it writes.
fn waits(stage: &[&str]) -> bool {
    let from_start = |arg: &&str| arg.contains('+');
    matches!(stage[0], "sort" | "wc") || stage[0] == "tail" && !stage.iter().any(from_start)
}

/// What the filters after the first command make of its text. `folders` says that it comes from
/// ripgrep with several threads. Then it also tells whether `head` ends all commands before it.
/// With `at_once` it is enough that `head` has its lines, and nobody asks for the codes.
fn pass(
    stages: &[Vec<&str>],
    from: usize,
    mut folders: bool,
    at_once: bool,
    c: impl Fn(usize) -> bool,
    mut bytes: Vec<u8>,
    statuses: &mut [u8; 8],
) -> Option<(Vec<u8>, bool)> {
    // Git writes one commit after the other and ends with the first filter that does not wait
    // for the last one. The changes of files come in blocks.
    let blocks = || !at_once && bytes.len() > 4096 && jutils_reads::git_state(&stages[0][1..]);
    let mut live = stages[0][0] == "git" && (stages[0].contains(&"log") || blocks());
    let mut sizes = [0; 8];
    let mut gone = false;
    for (index, stage) in stages.iter().enumerate().skip(from) {
        if live && ends_early(stage, &bytes) {
            return None;
        }
        live &= matches!(stage[0], "cat" | "head");
        sizes[index - 1] = bytes.len();
        if let Some(limit) = head(stage) {
            let last = memchr_iter(b'\n', &bytes).nth(limit - 1);
            let end = last.map_or(bytes.len(), |end| end + 1);
            if folders {
                gone = if at_once {
                    last.is_some()
                } else {
                    left(&stages[1..index], &sizes, end, &mut statuses[1..])?
                };
                folders = false;
            } else if bytes.len() >= SHORT && !(at_once && stages[0][0] == "git") {
                return None;
            }
            bytes.truncate(end);
        } else if stage.as_slice() != ["cat"] {
            let (code, next) = jutils_reads::filter(stage, &bytes, c(index))?;
            statuses[index] = code;
            bytes = next;
        }
    }
    Some((bytes, gone))
}

/// Gives the filters between ripgrep and `head` their codes when `head` leaves after `end` bytes
/// of what the last one writes, and tells whether all of them end that way. `sizes` are the bytes
/// that ripgrep and each filter have to write. ripgrep itself ends with 0.
///
/// The filters of macOS write 16 KiB at a time, ripgrep 8. A search of folders is so slow that the
/// reader is gone before the next block, and that one ends its writer. By then the one before it
/// has written as much as was read, in its own blocks. Measured on a Mac with little else to do,
/// where it was the same in nearly every run.
fn left(filters: &[Vec<&str>], sizes: &[usize], end: usize, codes: &mut [u8]) -> Option<bool> {
    let known = |stage: &Vec<&str>| {
        let lines = ["cut", "grep", "rev", "rg", "sed", "tail", "tr", "uniq"];
        waits(stage) || lines.contains(&stage[0])
    };
    if !filters.iter().all(known) {
        return None;
    }
    // After a filter that waits for the end all of the text comes at once.
    let quick = filters.iter().rev().skip(1).any(|stage| waits(stage));
    let mut read = end;
    for (at, stage) in filters.iter().enumerate().rev() {
        let rg = stage[0] == "rg";
        let block = if rg { BLOCK / 2 } else { BLOCK };
        let written = read.next_multiple_of(block);
        // So much more goes into the pipe before the reader is gone.
        let room = match stage[0] {
            "tail" if waits(stage) => SHORT - BLOCK,
            _ if waits(stage) => SHORT,
            _ if !quick => 0,
            _ if at + 1 == filters.len() && !rg => BLOCK / 2,
            _ => SHORT,
        };
        // ripgrep does not look at what happens to its last block.
        if sizes[at + 1] <= written + room + if rg { block } else { 0 } {
            return Some(false);
        }
        codes[at] = if rg { 1 } else { 141 };
        if waits(stage) {
            return Some(false);
        }
        // What it has read when it comes to that block. If it ends before, this is more than all.
        read = (written + block) * sizes[at] / sizes[at + 1] + 1;
    }
    Some(true)
}

/// Reads a here-document or `< FILE` in place of a pipe.
fn from_input(input: Input, first: &[&str], c: bool) -> Option<(u8, Vec<u8>)> {
    let first = first.strip_prefix(&["jutils"]).unwrap_or(first);
    let bytes = match input {
        Input::Document(text) => {
            // Leave a missing descriptor for the pipe to the ordinary way.
            drop(crate::sys::pipes::pipe().ok()?);
            text.into_bytes()
        }
        Input::File(mut file) => {
            let mut bytes = Vec::new();
            file.read_to_end(&mut bytes).ok()?;
            bytes
        }
    };
    match first {
        ["cat"] => Some((0, bytes)),
        ["wc", "-l"] => Some((0, count(memchr_iter(b'\n', &bytes).count()))),
        // Any other word could be a file.
        ["cut", args @ ..] if !args.iter().all(|arg| arg.starts_with('-')) => None,
        _ => jutils_reads::filter(first, &bytes, c),
    }
}

// Resolve through the same hash/PATH policy as SimpleCommand, without
// populating the parent cache (normal pipeline stages run in subshells).
fn stage<'a>(
    command: &'a Command,
    shell: &Shell<impl ShellExtensions>,
    place: (bool, bool),
    files: &mut Files<'a>,
) -> Option<(&'a SimpleCommand, &'static str, bool)> {
    let Command::Simple(cmd) = command else {
        return None;
    };
    let name = cmd.word_or_name.as_ref()?.value.as_str();
    // Only $var or "$var" holding an absolute JUtils path. The literal path
    // check below also rules out whitespace and glob patterns before fusion.
    let name = if name.starts_with(['$', '"']) {
        let quoted = name.strip_prefix('"').and_then(|s| s.strip_suffix('"'));
        let var = quoted.unwrap_or(name).strip_prefix('$')?;
        let path = expansion::string_parameter(shell, var)?;
        if !path.starts_with('/')
            || !path.ends_with("/jutils")
            || (quoted.is_none() && shell.ifs() != " \t\n")
        {
            return None;
        }
        path
    } else {
        name
    };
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
        path if path == "rg"
            || path.starts_with('/')
                && path.ends_with("/rg")
                && literal::literal(path.as_bytes()) =>
        {
            ("rg", "")
        }
        // Which one it is counts later. It never reads what comes before it.
        path if place.0
            && (path == "git"
                || path.starts_with('/')
                    && path.ends_with("/git")
                    && literal::literal(path.as_bytes())) =>
        {
            ("git", "")
        }
        "jutils" | "~/.local/bin/jutils" => ("jutils", ""),
        path if path.starts_with('/')
            && path.ends_with("/jutils")
            && literal::literal(path.as_bytes()) =>
        {
            ("jutils", "")
        }
        _ => return None,
    };
    let mut scoped = false;
    for item in cmd.prefix.iter().flat_map(|p| &p.0) {
        match item {
            Item::AssignmentWord(_, word) if word.value == "LC_ALL=C" && !scoped => {
                scoped = true;
            }
            Item::IoRedirect(redirect) => file(redirect, place, files)?,
            _ => return None,
        }
    }
    for item in cmd.suffix.iter().flat_map(|s| &s.0) {
        match item {
            Item::Word(_) => {}
            Item::IoRedirect(redirect) => file(redirect, place, files)?,
            _ => return None,
        }
    }
    if scoped
        && shell.env().get("LC_ALL").is_some_and(|(_, v)| {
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
    if shell.funcs().get(name).is_some()
        || shell.builtins().get(name).is_some()
        || shell.aliases().contains_key(name)
        || (!expected.is_empty()
            && nix::unistd::access(expected, nix::unistd::AccessFlags::X_OK).is_err())
    {
        return None;
    }
    if tool == "jutils" {
        let path = if name.starts_with('~') {
            shell.home_dir()?.join(".local/bin/jutils")
        } else {
            program(shell, name)?
        };
        if !path.is_absolute() || !compatible_jutils(&path) {
            return None;
        }
    } else if tool == "rg" {
        if !known_ripgrep(&program(shell, name)?) {
            return None;
        }
    } else if name == tool && tool != "git" {
        if let Some(cached) = shell.remembered_place(name) {
            if cached != Path::new(expected) {
                return None;
            }
        } else if leads_to(&shell.path_var(), name, expected) {
            files.found = expected;
        } else if shell.resolve_command_in_path(name)? != Path::new(expected) {
            return None;
        }
    }
    Some((cmd, tool, scoped))
}

/// Whether PATH leads from this name to this tool, which can run. One question for each folder is
/// enough while nothing there has the name. Everything else is left to the ordinary search.
fn leads_to(path: &str, name: &str, tool: &str) -> bool {
    use nix::{errno::Errno, unistd};
    let mut seen = Vec::with_capacity(32);
    for folder in path.split(':') {
        if seen.contains(&folder) {
            continue;
        }
        let place = format!("{folder}/{name}");
        if !folder.starts_with('/') || place == tool {
            return place == tool;
        }
        let missing = unistd::access(place.as_str(), unistd::AccessFlags::X_OK);
        if !matches!(missing, Err(Errno::ENOENT | Errno::ENOTDIR)) {
            return false;
        }
        seen.push(folder);
    }
    false
}

/// The program that this name starts.
fn program(shell: &Shell<impl ShellExtensions>, name: &str) -> Option<std::path::PathBuf> {
    if name.starts_with('/') {
        return Some(name.into());
    }
    shell
        .remembered_place(name)
        .or_else(|| shell.resolve_command_in_path(name))
}

/// Homebrew's ripgrep of a release that gives the same answers as the reader here. Another one can
/// have other rules, so its program runs.
fn known_ripgrep(program: &Path) -> bool {
    // `realpath` opens folders, for which macOS lets only one process in at a time.
    let Some(program) = jutils_reads::physical(program) else {
        return false;
    };
    let mut names = program.iter().rev().map(|name| name.to_str());
    let [file, folder, version, formula, cellar] = std::array::from_fn(|_| names.next().flatten());
    [file, folder, formula, cellar] == ["rg", "bin", "ripgrep", "Cellar"].map(Some)
        && version.is_some_and(|v| ["15.2.", "16.0."].iter().any(|known| v.starts_with(known)))
}

/// The exit code of Git and what it would print. Its refs, objects and settings and the tracked
/// files are read here, without its program. `output` is the file that takes the answer.
fn git(
    shell: &Shell<impl ShellExtensions>,
    name: &str,
    args: &[&str],
    output: Option<(u64, u64)>,
) -> Option<(u8, Vec<u8>)> {
    use crate::variables::ShellValue;
    let program = program(shell, name)?;
    let variables = shell.env().iter_exported().filter_map(|(name, var)| {
        let ShellValue::String(value) = var.value() else {
            return None; // compose_env skips arrays and unset variables.
        };
        Some((name.into(), value.into()))
    });
    let read = || jutils_reads::git(shell.working_dir(), &program, variables, args, output);
    let answer = crate::sys::unix::folder::return_after(read);
    // A search was not tried here, in the files or in the history.
    let search = |arg: &&str| matches!(*arg, "grep" | "log");
    if answer.is_none()
        && !args.iter().any(search)
        && let Ok(mut left) = FOR_GIT.lock()
    {
        *left = args.iter().map(|&word| word.to_owned()).collect();
    }
    answer
}

/// The words of the last call that needs Git itself. The JUtils next to this shell would only find
/// that out again.
static FOR_GIT: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Whether Git writes what it finds about one file or commit after the other. Its code then shows
/// whether its reader left before the last one.
fn by_file(args: &[&str]) -> bool {
    let whole = ["--stat", "--name-only", "--name-status", "--check"];
    let search = |arg: &&str| arg.starts_with("-S") || arg.starts_with("-G");
    args.contains(&"grep")
        || args.contains(&"log") && args.iter().any(search)
        || args.contains(&"diff") && !args.iter().any(|arg| whole.contains(arg))
}

/// Whether this filter can leave while there is more to read.
fn leaves(stage: &[&str]) -> bool {
    let first = |word: &str| match word.strip_prefix("--") {
        Some(long) => ["files-with", "max-count", "quiet"]
            .iter()
            .any(|start| long.starts_with(start)),
        None => word.starts_with('-') && word.contains(['l', 'L', 'm', 'q']),
    };
    head(stage).is_some()
        || ends_early(stage, b"\n")
        || matches!(stage[0], "grep" | "rg") && stage[1..].iter().any(|word| first(word))
}

/// Takes a redirection that a read can follow. Only a search has error messages here, and it is
/// the first command. Another file that cannot be opened goes to the program.
fn file<'a>(
    redirect: &'a IoRedirect,
    (first, last): (bool, bool),
    files: &mut Files<'a>,
) -> Option<()> {
    let writes = |kind: &Kind| matches!(kind, Kind::Write | Kind::Append | Kind::Clobber);
    match redirect {
        IoRedirect::File(Some(2), kind, Target::Filename(word))
            if writes(kind) && word.value == "/dev/null" =>
        {
            files.errors = if first { Errors::Dropped } else { files.errors };
        }
        IoRedirect::File(Some(2), Kind::DuplicateOutput, Target::Fd(1)) => {
            files.errors = if first { Errors::Piped } else { files.errors };
        }
        IoRedirect::File(Some(2), Kind::DuplicateOutput, Target::Duplicate(word))
            if word.value == "1" =>
        {
            files.errors = if first { Errors::Piped } else { files.errors };
        }
        IoRedirect::File(None | Some(1), kind, Target::Filename(_)) if last && writes(kind) => {
            files.moved = true;
        }
        IoRedirect::OutputAndError(..) if last => files.moved = true,
        IoRedirect::File(None | Some(0), Kind::Read, Target::Filename(word))
            if first && files.input.is_none() && files.document.is_none() =>
        {
            files.input = Some(&word.value);
            return Some(());
        }
        IoRedirect::HereDocument(None | Some(0), doc)
            if first && files.input.is_none() && files.document.is_none() =>
        {
            files.document = Some(doc);
            return Some(());
        }
        _ => return None,
    }
    if last {
        files.output.push(redirect);
    }
    Some(())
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

/// How many lines `head` takes, directly or behind `cut`, which writes one for each that it reads.
fn taken(filters: &[Vec<&str>]) -> Option<usize> {
    // With `-s` it leaves some out.
    let cut = |stage: &Vec<&str>| stage[0] == "cut" && !stage.iter().any(|word| word.contains('s'));
    head(filters.iter().find(|stage| !cut(stage))?)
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

/// Whether this filter can end before it has read all of the text.
fn ends_early(stage: &[&str], text: &[u8]) -> bool {
    match stage[0] {
        "head" => head(stage).is_none_or(|limit| {
            let mut ends = memchr_iter(b'\n', text);
            ends.nth(limit - 1).is_some_and(|end| end + 1 < text.len())
        }),
        "grep" | "rg" => stage.iter().any(|word| {
            let list = word.contains('l') && !word.starts_with("--");
            word.starts_with('-') && (list || word.contains(['q', 'm', 's']))
        }),
        "sed" => stage.iter().any(|word| word.contains('q')),
        _ => false,
    }
}

fn count(n: usize) -> Vec<u8> {
    format!("{n:8}\n").into_bytes()
}

/// Whether this is a search with plain options that reads a file which is too large to search in
/// the shell. macOS grep takes long there. With other options JUtils would only start it.
fn large_file(shell: &Shell<impl ShellExtensions>, args: &[String]) -> bool {
    let (options, mut words): (Vec<&String>, Vec<&String>) =
        args.iter().partition(|arg| arg.starts_with('-') && arg.len() > 1);
    let known = |arg: &&String| arg[1..].bytes().all(|b| b"nFEGcvxih".contains(&b));
    let large = |file: &&String| {
        fs::metadata(shell.absolute_path(Path::new(file.as_str())))
            .is_ok_and(|meta| meta.is_file() && meta.len() > 8 << 20)
    };
    // The first one is what it looks for.
    words.drain(..words.len().min(1));
    options.iter().all(known)
        && words.iter().any(large)
        && !words.iter().any(|file| jutils_reads::private_path(file.as_bytes()))
}

/// The JUtils next to this shell searches folders with several readers, and large files. With `-o`
/// it finds the text around a word in milliseconds where macOS grep takes minutes for a file with
/// long lines.
/// What it does not know, it hands to `/usr/bin/grep` in the same process.
pub(crate) fn folder_search(
    shell: &Shell<impl ShellExtensions>,
    program: &Path,
    args: &[String],
) -> Option<std::path::PathBuf> {
    if program != Path::new("/usr/bin/grep") {
        return None;
    }
    // macOS grep prints the first parts of a large file at once, as that JUtils does with these.
    let parts = || {
        let name = args.last();
        let args: Vec<_> = args.iter().map(String::as_str).collect();
        name.is_some_and(|name| shell.working_dir().join(name).is_file())
            && jutils_reads::grep_parts(&args)
    };
    let known = args.iter().take_while(|arg| *arg != "--").any(|arg| {
        let short = arg.starts_with('-') && !arg.starts_with("--");
        arg == "--recursive"
            || short && (arg.contains(['r', 'R']) || arg.contains('o') && parts())
    });
    if !(known || large_file(shell, args))
        || !shell.options().fuse_pipelines
        || !files_of_any_size(shell)
    {
        return None;
    }
    let jutils = std::env::current_exe().ok()?.with_file_name("jutils");
    compatible_jutils(&jutils).then_some(jutils)
}

/// The JUtils next to this shell compares files with Git's index faster than Git. What it does
/// not know, it hands to the first Git on PATH in the same process.
pub(crate) fn git_state(
    shell: &Shell<impl ShellExtensions>,
    program: &Path,
    args: &[String],
    piped: bool,
) -> Option<std::path::PathBuf> {
    let left = FOR_GIT.lock().is_ok_and(|mut left| std::mem::take(&mut *left) == args);
    let args: Vec<_> = args.iter().map(String::as_str).collect();
    if left
        || program.file_name().is_none_or(|name| name != "git")
        || !shell.options().fuse_pipelines
        || !jutils_reads::git_state(&args)
        // JUtils writes everything at once.
        || piped && by_file(&args) && !shell.statuses_unread()
        || !shell
            .env()
            .get("PATH")
            .is_some_and(|(_, path)| path.is_exported())
        || shell.resolve_command_in_path("git")? != program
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
    let Ok(mut file) = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY)
        .open(path)
    else {
        return false;
    };
    // Both packaged slices already have to identify themselves in their first 4 KiB.
    let mut header = [0u8; 4096];
    let Ok(n) = file.read(&mut header) else {
        return false;
    };
    let head = &header[..n];
    if !head.starts_with(b"\xca\xfe\xba\xbe") {
        return read_abi(head);
    }

    // Only the two-slice layout shipped by JUtils. Both programs must agree on the ABI.
    use std::os::unix::fs::FileExt as _;
    const X86_64: u32 = 0x0100_0007;
    const ARM64: u32 = 0x0100_000c;
    if n < 48 {
        return false;
    }
    let table: [u32; 12] =
        std::array::from_fn(|i| u32::from_be_bytes(header[4 * i..4 * i + 4].try_into().unwrap()));
    let [_, 2, X86_64, 3, 4096, xsize, 12, ARM64, 0, arm, asize, 14] = table else {
        return false;
    };
    let arm = u64::from(arm);
    if xsize < 4096
        || asize < 4096
        || !arm.is_multiple_of(16384)
        || 4096 + u64::from(xsize) > arm
        || !file
            .metadata()
            .is_ok_and(|m| m.len() == arm + u64::from(asize))
    {
        return false;
    }
    let mut slice = [0u8; 4096];
    [(4096, X86_64, 3u32), (arm, ARM64, 0)]
        .into_iter()
        .all(|(offset, cpu, subtype)| {
            file.read_exact_at(&mut slice, offset).is_ok()
                && slice[4..8] == cpu.to_le_bytes()
                && slice[8..12] == subtype.to_le_bytes()
                && read_abi(&slice)
        })
}

fn read_abi(header: &[u8]) -> bool {
    header.starts_with(b"\xcf\xfa\xed\xfe")
        && header.get(12..16) == Some(2u32.to_le_bytes().as_slice())
        && memmem::find(header, b"__jutils_read2\0\0__TEXT\0")
            .is_some_and(|i| header.get(i + 40..i + 48) == Some(1u64.to_le_bytes().as_slice()))
}

fn read(
    cwd: &Path,
    stages: &[Vec<&str>],
    c: bool,
    original: &mut Option<fs::File>,
) -> Option<(u8, Vec<u8>, bool)> {
    let (first, rest) = stages.split_first()?;
    let first = first.as_slice();
    let second = rest.first().map_or(&[][..], Vec::as_slice);
    if let ["cat", file] = first
        && head(second).is_some()
    {
        // At SHORT the head filter delegates for SIGPIPE, regardless of the remaining bytes.
        let args = ["head", "-c", &SHORT.to_string(), file];
        let (status, bytes) = jutils_reads::read(cwd, &args, c, original)?;
        return Some((status, bytes, false));
    }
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
    // Stop collecting once head would require a real pipe, even for dense grep output. A program
    // has the first matches of `-o` so soon that a longer try costs more than it saves, also when
    // a filter in front of head hands on all lines.
    let given = |arg: &str, letter| {
        arg.starts_with('-') && !arg.starts_with("--") && arg.contains(letter)
    };
    let only = first[0] == "grep" && first.iter().any(|arg| given(arg, 'o'));
    let hands_all = |stage: &&Vec<&str>| {
        matches!(stage[0], "cat" | "cut" | "rev" | "tr")
            || stage[0] == "sort" && !stage.iter().any(|arg| given(arg, 'u'))
    };
    let limit = match rest.iter().find(|stage| !(only && hands_all(stage))) {
        Some(stage) if head(stage).is_some() => if only { BLOCK } else { SHORT - 1 },
        _ => usize::MAX,
    };
    jutils_reads::read_limited(cwd, first, c, original, limit)
        .map(|(status, bytes)| (status, bytes, false))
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
        if jutils_reads::private_path(entry.to_bytes()) {
            return None;
        }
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
