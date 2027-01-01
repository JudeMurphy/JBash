use brush_parser::ast::{self, CommandPrefixOrSuffixItem};
use itertools::Itertools;
use std::borrow::Cow;
use std::io::Write;
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};

use crate::arithmetic;
use crate::commands::{self, CommandArg};
use crate::env::{EnvironmentLookup, EnvironmentScope, valid_variable_name};
use crate::extensions::TaskSpawner as _;
use crate::hot;
use crate::openfiles::{OpenFile, OpenFiles};
#[cfg(target_os = "macos")]
use crate::processes::ProcessGroup;
use crate::quick;
use crate::results::{
    ExecutionExitCode, ExecutionResult, ExecutionSpawnResult, ExecutionWaitResult,
};
use crate::shell::Shell;
use crate::variables::{
    ArrayLiteral, ShellValue, ShellValueLiteral, ShellValueUnsetType, ShellVariable,
};
use crate::{
    ShellFd, background, builtins, error, expansion, extendedtests, extensions, ioutils, jobs,
    openfiles, sys, tasks, timing,
};

/// Encapsulates the context of execution in a command pipeline.
struct PipelineExecutionContext<'a, SE: extensions::ShellExtensions> {
    /// The shell in which the command should be executed.
    shell: commands::ShellForCommand<'a, SE>,
    /// Process group ID for spawned processes.
    process_group_id: Option<i32>,
}

/// Parameters for execution.
#[derive(Clone, Default)]
pub struct ExecutionParameters {
    /// The open files tracked by the current context.
    open_files: openfiles::OpenFiles,
    #[cfg(target_os = "macos")]
    pub(crate) grep_from_stdin: bool,
    /// Whether another command of a pipeline reads what this one writes.
    #[cfg(target_os = "macos")]
    pub(crate) piped: bool,
    /// How many lines the reader takes, when this is a search and that is known.
    #[cfg(target_os = "macos")]
    pub(crate) lines: Option<usize>,
    #[cfg(target_os = "macos")]
    pub(crate) coprocess: bool,
    /// Policy for how to manage spawned external processes.
    pub process_group_policy: ProcessGroupPolicy,
    /// Whether `errexit` (exit on error) behavior should be
    /// suppressed in this execution context. Defaults to `false`.
    pub suppress_errexit: bool,
    /// JBash: whether the shell reads a file because it starts, not because of a command.
    pub at_start: bool,
    /// JBash: whether `eval` or `.` runs in a condition. As in Bash `errexit` is then off for
    /// the handlers, too, that run meanwhile.
    pub(crate) errexit_off: bool,
    /// JBash: what the loop around the command has read ahead.
    #[cfg(target_os = "macos")]
    pub(crate) ahead: Option<std::sync::Arc<hot::Ahead>>,
    /// JBash: the number of the line of an interactive shell that this is a part of. Ctrl-C ends it.
    pub(crate) line: Option<u32>,
    /// JBash: whether this belongs to a list such as `a; b` or `a || b` of that line.
    pub(crate) in_list: bool,
}

impl ExecutionParameters {
    /// Returns the standard input file; usable with `write!` et al.
    ///
    /// # Arguments
    ///
    /// * `shell` - The shell context.
    pub fn stdin(
        &self,
        shell: &Shell<impl extensions::ShellExtensions>,
    ) -> impl std::io::Read + 'static {
        self.try_stdin(shell).unwrap_or_else(|| {
            ioutils::FailingReaderWriter::new("standard input not available").into()
        })
    }

    /// Tries to retrieve the standard input file. Returns `None` if not set.
    ///
    /// # Arguments
    ///
    /// * `shell` - The shell context.
    pub fn try_stdin(&self, shell: &Shell<impl extensions::ShellExtensions>) -> Option<OpenFile> {
        self.try_fd(shell, openfiles::OpenFiles::STDIN_FD)
    }

    /// Whether builtins can use Rust's stdout, which silently discards EBADF.
    #[cfg(target_os = "macos")]
    pub fn inherited_stdout_writable() -> bool {
        // Redirections replace OpenFile entries, never the inherited access mode.
        static WRITABLE: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| {
            // SAFETY: F_GETFL only reads the status flags of stdout.
            let flags = unsafe { libc::fcntl(libc::STDOUT_FILENO, libc::F_GETFL) };
            !jutils_reads::stdio::inherited_closed(libc::STDOUT_FILENO)
                && flags >= 0
                && flags & libc::O_ACCMODE != libc::O_RDONLY
        });
        *WRITABLE
    }

    /// Returns the standard output file; usable with `write!` et al. In the event that
    /// no such file is available, returns a valid implementation of `std::io::Write`
    /// that fails all I/O requests.
    ///
    ///
    /// # Arguments
    ///
    /// * `shell` - The shell context.
    pub fn stdout(
        &self,
        shell: &Shell<impl extensions::ShellExtensions>,
    ) -> impl std::io::Write + 'static {
        match self.try_stdout(shell) {
            #[cfg(target_os = "macos")]
            Some(OpenFile::Stdout(_)) if !Self::inherited_stdout_writable() => {}
            Some(out) => return out,
            None => {}
        }
        ioutils::FailingReaderWriter::new("Bad file descriptor").into()
    }

    /// Tries to retrieve the standard output file. Returns `None` if not set.
    ///
    /// # Arguments
    ///
    /// * `shell` - The shell context.
    pub fn try_stdout(&self, shell: &Shell<impl extensions::ShellExtensions>) -> Option<OpenFile> {
        self.try_fd(shell, openfiles::OpenFiles::STDOUT_FD)
    }

    /// Returns the standard error file; usable with `write!` et al. In the event that
    /// no such file is available, returns a valid implementation of `std::io::Write`
    /// that fails all I/O requests.
    ///
    /// # Arguments
    ///
    /// * `shell` - The shell context.
    pub fn stderr(
        &self,
        shell: &Shell<impl extensions::ShellExtensions>,
    ) -> impl std::io::Write + 'static {
        self.try_stderr(shell).unwrap_or_else(|| {
            ioutils::FailingReaderWriter::new("standard error not available").into()
        })
    }

    /// Tries to retrieve the standard error file. Returns `None` if not set.
    ///
    /// # Arguments
    ///
    /// * `shell` - The shell context.
    pub fn try_stderr(&self, shell: &Shell<impl extensions::ShellExtensions>) -> Option<OpenFile> {
        self.try_fd(shell, openfiles::OpenFiles::STDERR_FD)
    }

    /// Returns the file descriptor with the given number. Returns `None`
    /// if the file descriptor is not open.
    ///
    /// # Arguments
    ///
    /// * `shell` - The shell context.
    /// * `fd` - The file descriptor number to retrieve.
    pub fn try_fd(
        &self,
        shell: &Shell<impl extensions::ShellExtensions>,
        fd: ShellFd,
    ) -> Option<openfiles::OpenFile> {
        match self.open_files.fd_entry(fd) {
            openfiles::OpenFileEntry::Open(f) => Some(f.clone()),
            openfiles::OpenFileEntry::NotPresent => None,
            openfiles::OpenFileEntry::NotSpecified => {
                // We didn't have this fd specified one way or the other; we fallback
                // to what's represented in the shell's open files.
                shell.persistent_open_files().find(fd)
            }
        }
    }

    /// Sets the given file descriptor to the provided open file.
    ///
    /// # Arguments
    ///
    /// * `fd` - The file descriptor number to set.
    /// * `file` - The open file to set.
    pub fn set_fd(&mut self, fd: ShellFd, file: openfiles::OpenFile) {
        self.open_files.set_fd(fd, file);
    }

    /// JBash: makes the files of a command those of the shell that runs it, so that `exec` in it
    /// changes them. Returns what they replace, for when the shell goes on after the command.
    pub(crate) fn give_files(
        &mut self,
        shell: &mut Shell<impl extensions::ShellExtensions>,
    ) -> openfiles::Replaced {
        let files = std::mem::take(&mut self.open_files);
        shell.open_files_mut().take_over(files)
    }

    /// JBash: returns what the number stands for in the command, or else in the shell.
    pub(crate) fn fd_entry<'a>(
        &'a self,
        shell: &'a Shell<impl extensions::ShellExtensions>,
        fd: ShellFd,
    ) -> openfiles::OpenFileEntry<'a> {
        match self.open_files.fd_entry(fd) {
            openfiles::OpenFileEntry::NotSpecified => shell.persistent_open_files().fd_entry(fd),
            entry => entry,
        }
    }

    /// JBash: returns the files for a program, also which ones of the shell's caller are closed.
    pub(crate) fn files_for_program(
        &self,
        shell: &Shell<impl extensions::ShellExtensions>,
    ) -> OpenFiles {
        let mut files: OpenFiles = self.iter_fds(shell).into();
        let of_shell = shell.persistent_open_files().closed();
        let of_shell = of_shell.filter(|fd| !self.open_files.contains_fd(*fd));
        for fd in self.open_files.closed().chain(of_shell) {
            files.remove_fd(fd);
        }
        files
    }

    /// Iterates over all open file descriptors in this context.
    ///
    /// # Arguments
    ///
    /// * `shell` - The shell context.
    pub fn iter_fds(
        &self,
        shell: &Shell<impl extensions::ShellExtensions>,
    ) -> impl Iterator<Item = (ShellFd, openfiles::OpenFile)> {
        let our_fds = self.open_files.iter_fds();
        let shell_fds = shell
            .persistent_open_files()
            .iter_fds()
            .filter(|(fd, _)| !self.open_files.contains_fd(*fd));

        #[allow(clippy::needless_collect)]
        let all_fds: Vec<_> = our_fds
            .chain(shell_fds)
            .map(|(fd, file)| (fd, file.clone()))
            .collect();

        all_fds.into_iter()
    }
}

#[derive(Clone, Debug, Default)]
/// Policy for how to manage spawned external processes.
pub enum ProcessGroupPolicy {
    /// Place the process in a new process group.
    #[default]
    NewProcessGroup,
    /// Place the process in the same process group as its parent.
    SameProcessGroup,
}

#[async_trait::async_trait]
pub trait Execute {
    async fn execute(
        &self,
        shell: &mut Shell<impl extensions::ShellExtensions>,
        params: &ExecutionParameters,
    ) -> Result<ExecutionResult, error::Error>;
}

#[async_trait::async_trait]
trait ExecuteInPipeline<SE: extensions::ShellExtensions> {
    async fn execute_in_pipeline(
        &self,
        context: PipelineExecutionContext<'_, SE>,
        params: ExecutionParameters,
    ) -> Result<ExecutionSpawnResult, error::Error>;
}

#[async_trait::async_trait]
impl Execute for ast::Program {
    async fn execute(
        &self,
        shell: &mut Shell<impl extensions::ShellExtensions>,
        params: &ExecutionParameters,
    ) -> Result<ExecutionResult, error::Error> {
        let mut result = ExecutionResult::success();

        for command in &self.complete_commands {
            // Execute the command and handle any errors without immediately propagating them.
            // This allows interactive shells to continue executing subsequent commands even after
            // errors.
            match run_list(command, shell, params).await {
                Ok(exec_result) => result = exec_result,
                Err(err) => {
                    // Display the error and convert to an execution result.
                    let _ = shell.display_error(&mut params.stderr(shell), &err);
                    let (err_unset, err_readonly) = (err.is_unset(), err.is_readonly());
                    let ends = err_readonly || err.is_bad_substitution();
                    let fatal = err.is_fatal();
                    let options = shell.options();
                    result = err.into_result(shell);
                    if err_unset
                        && options.command_string_mode
                        && !options.exit_on_nonzero_command_exit
                        && !shell.is_subshell()
                    {
                        result.exit_code = ExecutionExitCode::NotFound;
                    }
                    if params.suppress_errexit && !fatal {
                        // As in `eval … || …`, whose status this is.
                        result.next_control_flow = crate::ExecutionControlFlow::Normal;
                    } else if ends && !options.interactive {
                        shell.apply_errexit_if_enabled(&mut result);
                    }
                }
            }

            // Update status
            shell.set_last_exit_status(result.exit_code.into());

            // Check if we should stop executing subsequent commands
            if !result.is_normal_flow() {
                break;
            }
        }

        Ok(result)
    }
}

#[async_trait::async_trait]
impl Execute for ast::CompoundList {
    async fn execute(
        &self,
        shell: &mut Shell<impl extensions::ShellExtensions>,
        params: &ExecutionParameters,
    ) -> Result<ExecutionResult, error::Error> {
        match quick::list(self, shell, params) {
            Ok(result) => Ok(result),
            Err(stop) => finish_list(self, stop, shell, params).await,
        }
    }
}

/// Executes a list. Only what the shortcut refuses needs a future of its own.
pub(crate) async fn run_list(
    list: &ast::CompoundList,
    shell: &mut Shell<impl extensions::ShellExtensions>,
    params: &ExecutionParameters,
) -> Result<ExecutionResult, error::Error> {
    match quick::list(list, shell, params) {
        Ok(result) => Ok(result),
        Err(stop) => Box::pin(finish_list(list, stop, shell, params)).await,
    }
}

/// Executes what the shortcut left of a list.
pub(crate) async fn finish_list(
    list: &ast::CompoundList,
    mut stop: quick::Stop,
    shell: &mut Shell<impl extensions::ShellExtensions>,
    params: &ExecutionParameters,
) -> Result<ExecutionResult, error::Error> {
    while let Some(ast::CompoundListItem(and_or, separator)) = list.0.get(stop.index) {
        // JBash: nothing of a line starts after Ctrl-C.
        #[cfg(target_os = "macos")]
        if params.line.is_some_and(sys::unix::pending::is_over) {
            return Ok(end_of_line());
        }
        let quick::Stop {
            index,
            mut stage,
            mut result,
            call,
        } = stop;
        if let Some(call) = call {
            result = Box::pin(quick::resume(shell, params, call)).await?;
        } else if matches!(separator, ast::SeparatorOperator::Async)
            && traces(shell)
            && let Some(ended) = Box::pin(before_background(and_or, shell, params)).await
        {
            result = ended;
            stage = and_or.additional.len();
        } else if matches!(separator, ast::SeparatorOperator::Async) {
            let job = start_background(and_or, shell, params).await?;
            let job_formatted = job.to_pid_style_string();
            shell.jobs_mut().last_background_pid = job.last_pid();
            shell.set_last_exit_status(0);

            if shell.options().interactive && !shell.is_subshell() {
                writeln!(params.stderr(shell), "{job_formatted}")?;
            }

            result = ExecutionResult::success();
            stage = and_or.additional.len();
        } else if let Some(pipeline) = quick::next_stage(and_or, stage, &result) {
            // Only the last command of an and-or list is subject to errexit.
            let mut params = Cow::Borrowed(params);
            if stage < and_or.additional.len() {
                params.to_mut().suppress_errexit = true;
            }
            if params.line.is_some()
                && !params.in_list
                && (list.0.len() > 1 || !and_or.additional.is_empty())
            {
                params.to_mut().in_list = true;
            }
            result = run_pipeline(pipeline, shell, &params).await?;
        }
        if !result.is_normal_flow() {
            return Ok(result);
        }
        match quick::from(list, (index, stage + 1), result, shell, params, true) {
            Ok(result) => return Ok(result),
            Err(next) => stop = next,
        }
    }
    Ok(stop.result)
}

/// JBash: whether a `DEBUG` handler has to run.
pub(crate) fn traces(shell: &Shell<impl extensions::ShellExtensions>) -> bool {
    shell.traps().handles(crate::traps::TrapSignal::Debug)
}

/// JBash: runs the `DEBUG` handler for the programs of a background job. As in Bash the shell that
/// starts them does it. Returns the result if the handler ends the script or skips the job.
async fn before_background(
    list: &ast::AndOrList,
    shell: &mut Shell<impl extensions::ShellExtensions>,
    params: &ExecutionParameters,
) -> Option<ExecutionResult> {
    for part in list.first.seq.iter().filter(|_| list.additional.is_empty()) {
        if let ast::Command::Simple(command) = part {
            shell.set_current_cmd(command);
            let ended = commands::on_preexecute(shell, command, params).await;
            if ended.is_some() {
                return ended;
            }
        }
    }
    None
}

/// JBash: what the parts of a line return that Ctrl-C has ended.
#[cfg(target_os = "macos")]
fn end_of_line() -> ExecutionResult {
    let mut result = ExecutionResult::from(ExecutionExitCode::Interrupted);
    result.next_control_flow = crate::results::ExecutionControlFlow::ExitShell;
    result
}

/// JBash: whether the status of a compound command is one of its own. That of the others is the
/// one of a command in it, and as in Bash only that counts for `set -e` and the ERR trap, and only
/// that is in `PIPESTATUS`.
pub(crate) const fn fails_itself(command: &ast::CompoundCommand) -> bool {
    use ast::CompoundCommand as C;
    matches!(
        command,
        C::Arithmetic(_) | C::ExtendedTest(_) | C::Subshell(_) | C::Coprocess(_)
    )
}

/// Runs the ERR trap and ends the shell with `set -e` if a command failed.
/// JBash: `handled` says whether there was an `ERR` handler when the command began.
async fn count_failure(
    mut result: ExecutionResult,
    handled: bool,
    shell: &mut Shell<impl extensions::ShellExtensions>,
    params: &ExecutionParameters,
) -> Result<ExecutionResult, error::Error> {
    // We reuse `suppress_errexit` here because bash suppresses the ERR trap in
    // exactly the same contexts it suppresses errexit (conditionals, `!`-prefixed
    // pipelines, etc.). A pipeline that leaves this shell through `exit` or `return`
    // hasn't failed; its status is the one it leaves with. Only a stage run in this
    // shell can leave it: a stage in a shell of its own ended as a subshell, so
    // `: | exit 3` comes back here as a plain failed status.
    if params.suppress_errexit || result.is_success() || !result.is_normal_flow() {
        return Ok(result);
    }
    let mut flow = crate::ExecutionControlFlow::Normal;
    if handled {
        let trap_result = shell
            .invoke_trap_handler(crate::traps::TrapSignal::Err, params)
            .await?;

        // An `exit` or `return` in the handler takes effect here, with its own status.
        if trap_result.is_return_or_exit() {
            result = trap_result;
            shell.set_last_exit_status(result.exit_code.into());
        } else {
            flow = trap_result.next_control_flow;
        }
    }
    shell.apply_errexit_if_enabled(&mut result);
    // JBash: so does a `break` or `continue`, with the status of the command that failed.
    if result.is_normal_flow() {
        result.next_control_flow = flow;
    }
    Ok(result)
}

/// Executes a pipeline. A lone compound command needs none of its machinery.
async fn run_pipeline(
    pipeline: &ast::Pipeline,
    shell: &mut Shell<impl extensions::ShellExtensions>,
    params: &ExecutionParameters,
) -> Result<ExecutionResult, error::Error> {
    #[cfg(target_os = "macos")]
    let is_job = |command: &ast::Command| needs_own_shell(command, shell, params);
    #[cfg(not(target_os = "macos"))]
    let is_job = |_: &ast::Command| false;
    if let [command @ ast::Command::Compound(compound, None)] = pipeline.seq.as_slice()
        && !is_job(command)
        && !pipeline.bang
        && pipeline.timed.is_none()
        && !shell.options().do_not_execute_commands
    {
        shell.set_current_cmd(command);
        let handled = shell.traps().handles_failures();
        let result = compound.execute(shell, params).await?;
        // The handler of a function's caller asks what has failed.
        if quick::settles(shell, &result) && (result.is_success() || !shell.traps().has_outer()) {
            if fails_itself(compound) {
                return Ok(quick::settle(shell, params.suppress_errexit, result));
            }
            shell.set_last_exit_status(result.exit_code.into());
            return Ok(result);
        }
        let results = std::iter::once(ExecutionSpawnResult::Completed(result));
        return Box::pin(finish_pipeline(
            pipeline, results, None, handled, shell, params,
        ))
        .await;
    }
    pipeline.execute(shell, params).await
}

/// Starts running a compound command in a subshell of its own.
///
/// Borrowing `shell` for its task spawner inside an `async fn` makes the
/// compiler keep the whole `Shell` in that function's future across the next
/// `.await`, even after the task has taken it. Doing it here, in a function
/// that isn't `async`, keeps `Command::execute_in_pipeline`'s future small.
fn spawn_compound_in_subshell<SE: extensions::ShellExtensions>(
    mut shell: Shell<SE>,
    compound: ast::CompoundCommand,
    mut params: ExecutionParameters,
) -> impl Future<Output = tasks::TaskHandle<Result<ExecutionResult, error::Error>>> + use<SE> {
    params.give_files(&mut shell);
    let spawner = shell.task_spawner().clone();
    let apart = shell.options().runs_last_stage();
    let stage = async move {
        let result = compound.execute(&mut shell, &params).await;
        Ok(shell.leave_subshell(result, &params).await)
    };
    spawner.spawn_stage(stage, apart)
}

/// JBash: runs a part of a pipeline on a thread of its own, which opens its files, too.
///
/// Like [`spawn_compound_in_subshell`] this isn't `async`, for the same reason.
fn spawn_whole_stage<SE: extensions::ShellExtensions>(
    command: ast::Command,
    target: Box<Shell<SE>>,
    params: ExecutionParameters,
    stderr: Option<OpenFile>,
) -> impl Future<Output = tasks::TaskHandle<Result<ExecutionResult, error::Error>>> + use<SE> {
    let spawner = target.task_spawner().clone();
    let apart = target.options().runs_last_stage();
    let stage = async move {
        let mut parent = target.clone();
        parent.alone = target.alone;
        let context = PipelineExecutionContext {
            shell: commands::ShellForCommand::OwnedShell {
                target,
                parent: &mut parent,
            },
            process_group_id: None,
        };
        let ended = match command.execute_in_pipeline(context, params).await {
            Ok(started) => started.wait().await,
            Err(err) => Err(err),
        };
        Ok(parent.end_subshell(ended.map(ExecutionResult::from), || stderr))
    };
    spawner.spawn_stage(stage, apart)
}

/// JBash: returns the pipeline or the program that a background list is, if it is just that. This
/// shell then starts each part itself. As in Bash `$!` is the last one, which gets the signals and
/// whose status counts. The rest runs as a task.
async fn background_pipeline<'a, SE: extensions::ShellExtensions>(
    mut list: &'a ast::AndOrList,
    shell: &mut Shell<SE>,
    params: &ExecutionParameters,
) -> Option<&'a ast::Pipeline> {
    let single = |list: &ast::AndOrList| {
        list.additional.is_empty() && !list.first.bang && list.first.timed.is_none()
    };
    // `( program ) &` is the program too.
    while single(list)
        && let [ast::Command::Compound(ast::CompoundCommand::Subshell(sub), None)] =
            list.first.seq.as_slice()
        && let [ast::CompoundListItem(inner, ast::SeparatorOperator::Sequence)] =
            sub.list.0.as_slice()
        && inner.first.seq.len() == 1
    {
        list = inner;
    }
    let parts = list.first.seq.as_slice();
    if !single(list) || shell.options().do_not_execute_commands {
        return None;
    }
    #[cfg(target_os = "macos")]
    let any = parts.len() > 1 && sys::unix::fork::is_possible();
    #[cfg(not(target_os = "macos"))]
    let any = false;
    for part in parts {
        if !any && !starts_at_once(part, shell, params).await {
            return None;
        }
    }
    Some(&list.first)
}

/// JBash: whether a word runs no command.
fn is_plain(word: &str) -> bool {
    !word.contains("$(") && !word.contains('`')
}

/// JBash: returns the word that names the file of a redirection.
fn named_file(redirect: &ast::IoRedirect) -> Option<&ast::Word> {
    use ast::IoFileRedirectTarget::{Duplicate, Filename};
    use ast::IoRedirect::{File, OutputAndError};

    let is_number = |word: &str| word.bytes().all(|b| b.is_ascii_digit() || b == b'-');
    match redirect {
        File(_, _, Filename(word)) | OutputAndError(word, _) => Some(word),
        // As in `>& file`, but not in `2>&1`.
        File(_, _, Duplicate(word)) if !is_number(&word.value) => Some(word),
        _ => None,
    }
}

/// JBash: returns whether opening one of these files can wait for somebody at its other side, or
/// `None` if only a command tells the name of one.
async fn can_wait<SE: extensions::ShellExtensions>(
    files: Vec<&ast::Word>,
    shell: &Shell<SE>,
    params: &ExecutionParameters,
) -> Option<bool> {
    let is_text = |text: &str| text.is_empty() || crate::literal::literal(text.as_bytes());
    let ifs = shell.ifs();
    // What a variable gives without quotes is no name if it is several words.
    let is_name = |text: &str| is_text(text) && !text.contains(|c| ifs.contains(c));
    // The look happens in a copy, as a word such as `${a[i++]}` counts up.
    let mut copy = None;
    let mut answer = Some(false);
    for file in files {
        let word = file.value.as_str();
        let path: Cow<'_, str> = if crate::literal::literal(word.as_bytes()) {
            word.into()
        } else if let Some(path) = expansion::borrow_word(shell, word, true)
            .filter(|path| word.starts_with(['"', '\'']) || is_name(path))
        {
            path
        } else if word.split(['$', '{', '}']).all(is_text)
            && let Some(path) = expansion::join_fields(shell, word).filter(|path| is_name(path))
        {
            path.into()
        } else if !is_plain(word) {
            answer = None;
            continue;
        } else {
            let copy = copy.get_or_insert_with(|| shell.clone());
            let found = expansion::full_expand_and_split_word(copy, params, word).await;
            let Some(path) = found.ok().and_then(|mut fields| fields.pop()) else {
                answer = None;
                continue;
            };
            path.into()
        };
        if path != "/dev/null"
            && std::fs::metadata(shell.absolute_path(&*path))
                .is_ok_and(|found| !found.is_file() && !found.is_dir())
        {
            return Some(true);
        }
    }
    answer
}

/// JBash: returns whether a part of a pipeline opens a FIFO in this process. That waits for the
/// other side, which may be another part.
async fn opens_fifo<SE: extensions::ShellExtensions>(
    command: &ast::Command,
    shell: &Shell<SE>,
    params: &ExecutionParameters,
) -> bool {
    let mut files: Vec<_> = match command {
        ast::Command::Simple(ast::SimpleCommand { prefix, suffix, .. }) => {
            let prefix = prefix.iter().flat_map(|prefix| &prefix.0);
            let suffix = suffix.iter().flat_map(|suffix| &suffix.0);
            let redirects = prefix.chain(suffix).filter_map(|item| match item {
                CommandPrefixOrSuffixItem::IoRedirect(redirect) => Some(redirect),
                _ => None,
            });
            redirects.filter_map(named_file).collect()
        }
        ast::Command::Compound(_, redirects) => {
            let redirects = redirects.iter().flat_map(|redirects| &redirects.0);
            redirects.filter_map(named_file).collect()
        }
        ast::Command::Function(_) => vec![],
    };
    // What is there opens at once.
    files.retain(|file| !file.value.starts_with("/dev/"));
    match can_wait(files, shell, params).await {
        Some(false) => return false,
        _ => (),
    }
    // A process of its own opens them itself.
    #[cfg(target_os = "macos")]
    if stage_needs_process(command, shell) && sys::unix::fork::is_possible() {
        return false;
    }
    true
}

/// JBash: whether a part of a pipeline surely runs in this process, not as a program.
fn runs_in_shell(command: &ast::Command, shell: &Shell<impl extensions::ShellExtensions>) -> bool {
    let ast::Command::Simple(command) = command else {
        return true;
    };
    command.word_or_name.as_ref().is_none_or(|name| {
        shell.builtins().get(&name.value).is_some() || shell.funcs().get(&name.value).is_some()
    })
}

/// JBash: whether a command is a program and nothing in it could hold up the shell here, such as
/// substitutions, here documents and named pipes.
async fn starts_at_once<SE: extensions::ShellExtensions>(
    command: &ast::Command,
    shell: &mut Shell<SE>,
    params: &ExecutionParameters,
) -> bool {
    use ast::IoFileRedirectTarget::{Duplicate, Fd, Filename};

    let ast::Command::Simple(cmd) = command else {
        return false;
    };
    let Some(name) = cmd.word_or_name.as_ref().map(|name| name.value.as_str()) else {
        return false;
    };
    if !is_plain(name) {
        return false;
    }
    // Only a program has a slash in its name.
    let variable = name.trim_matches('"').strip_prefix('$');
    let is_program = if crate::literal::literal(name.as_bytes()) {
        shell.builtins().get(name).is_none()
            && shell.funcs().get(name).is_none()
            && !shell.aliases().contains_key(name)
    } else if let Some(variable) = variable.filter(|v| valid_variable_name(v)) {
        shell.env_str(variable).is_some_and(|v| v.contains('/'))
    } else {
        name.contains('/')
    };
    if !is_program {
        return false;
    }

    let prefix = cmd.prefix.iter().flat_map(|prefix| &prefix.0);
    let suffix = cmd.suffix.iter().flat_map(|suffix| &suffix.0);
    let mut files = vec![];
    for item in prefix.chain(suffix) {
        let word = match item {
            CommandPrefixOrSuffixItem::Word(word)
            | CommandPrefixOrSuffixItem::AssignmentWord(
                ast::Assignment {
                    value: ast::AssignmentValue::Scalar(_),
                    ..
                },
                word,
            ) => word,
            CommandPrefixOrSuffixItem::IoRedirect(redirect) => {
                files.extend(named_file(redirect));
                match redirect {
                    ast::IoRedirect::File(_, _, Filename(word) | Duplicate(word))
                    | ast::IoRedirect::OutputAndError(word, _) => word,
                    ast::IoRedirect::File(_, _, Fd(_)) => continue,
                    _ => return false,
                }
            }
            _ => return false,
        };
        if !is_plain(&word.value) {
            return false;
        }
    }
    can_wait(files, shell, params).await == Some(false)
}

fn is_simple(list: &ast::AndOrList) -> bool {
    let parts = list.first.seq.as_slice();
    list.additional.is_empty() && matches!(parts, [ast::Command::Simple(_)])
}

async fn start_background<'a, SE: extensions::ShellExtensions>(
    list: &ast::AndOrList,
    shell: &'a mut Shell<SE>,
    params: &ExecutionParameters,
) -> Result<&'a jobs::Job, error::Error> {
    let title = list.to_string();
    // As in Bash, `! program &` gives the status of the program.
    let mut list = list.clone();
    list.first.bang &= !list.additional.is_empty();
    let keeps_input = keeps_input(&list, shell, params);
    // `set -m` may have come after the parameters. In a subshell Bash doesn't control jobs.
    let mut params = Cow::Borrowed(params);
    if shell.options().enable_job_control && !shell.options().inherited_job_control {
        params.to_mut().process_group_policy = ProcessGroupPolicy::NewProcessGroup;
    }
    let params = &*params;
    let mut sub = shell.clone();
    sub.options_mut().interactive = false;
    sub.alone = is_simple(&list) && !shell.is_subshell();
    sub.traps_mut().seen = is_simple(&list);
    let Some(pipeline) = background_pipeline(&list, &mut sub, params).await else {
        // Redirect stdin to null, per spec.
        let mut params = params.clone();
        if !keeps_input && let Ok(null) = openfiles::null() {
            params.set_fd(OpenFiles::STDIN_FD, null);
        }
        return Ok(spawn_async_ao_list_in_task(list, title, shell, params, true));
    };
    let mut child_params = params.clone();
    child_params.line = None;
    if !keeps_input {
        child_params.set_fd(OpenFiles::STDIN_FD, openfiles::null()?);
    }
    start_pipeline(pipeline, title, shell, &mut sub, &child_params).await
}

/// JBash: whether a background job starts with the input of the shell. As in Bash it does if its
/// first program redirects its own input, so that `<&0` has a meaning. In Bash every pipeline and
/// a job inside of `… done < list` have one, too. Here they don't: they would take the lines that
/// the script still has to read, or wait for them.
fn keeps_input(
    list: &ast::AndOrList,
    shell: &Shell<impl extensions::ShellExtensions>,
    params: &ExecutionParameters,
) -> bool {
    use ast::Command::{Compound, Simple};
    use ast::IoFileRedirectKind::{DuplicateInput, Read, ReadAndWrite};
    let opens = |redirect: &ast::IoRedirect| {
        matches!(redirect, ast::IoRedirect::File(fd, Read | ReadAndWrite | DuplicateInput, _)
            if fd.unwrap_or_default() == OpenFiles::STDIN_FD)
    };
    // `time` belongs to a program or a pipeline, which then runs inside of the job.
    let timed = list.first.timed.is_some();
    let asks = match list.first.seq.as_slice() {
        [Compound(_, redirects), others @ ..] if !timed || others.is_empty() => {
            redirects.iter().flat_map(|all| &all.0).any(opens)
        }
        [Simple(command), ..] if !timed => {
            let before = command.prefix.iter().flat_map(|prefix| &prefix.0);
            let mut all = before.chain(command.suffix.iter().flat_map(|suffix| &suffix.0));
            all.any(|item| matches!(item, CommandPrefixOrSuffixItem::IoRedirect(one) if opens(one)))
        }
        _ => false,
    };
    if !asks || !list.additional.is_empty() {
        return false;
    }
    let options = shell.options();
    match params.try_stdin(shell) {
        // The rest of the script is not for the job either.
        Some(OpenFile::Stdin(_)) => !(options.interactive || options.read_commands_from_stdin),
        input => input.is_some(),
    }
}

async fn start_pipeline<'a, SE: extensions::ShellExtensions>(
    pipeline: &ast::Pipeline,
    title: String,
    shell: &'a mut Shell<SE>,
    sub: &mut Shell<SE>,
    child_params: &ExecutionParameters,
) -> Result<&'a jobs::Job, error::Error> {
    let started = spawn_pipeline_processes(pipeline, sub, child_params, true).await;
    let parts = started.unwrap_or_else(|err| {
        let ended = sub.end_subshell(Err(err), || child_params.try_stderr(sub));
        vec![ended.into()]
    });
    let tasks = parts.into_iter().map(|part| match part {
        ExecutionSpawnResult::StartedProcess(child) => {
            jobs::JobTask::External(child.reaped_by(shell.task_spawner()))
        }
        ExecutionSpawnResult::StartedTask(task) => jobs::JobTask::Internal(task),
        ExecutionSpawnResult::Completed(result) => jobs::JobTask::ended(Ok(result)),
    });
    let job = jobs::Job::new(tasks, title, jobs::JobState::Running)
        .with_pipefail(shell.options().return_last_failure_from_pipeline)
        .or_pid(background::number);
    Ok(shell.jobs_mut().add_as_current(job))
}

async fn run_background(
    list: &ast::AndOrList,
    shell: &mut Shell<impl extensions::ShellExtensions>,
    params: &mut ExecutionParameters,
) -> Result<ExecutionResult, error::Error> {
    #[cfg(target_os = "macos")]
    {
        params.line = None;
    }
    // `( … ) &` needs only the one subshell it is in already. A signal then finds the handlers
    // that its commands set.
    if list.additional.is_empty()
        && !list.first.bang
        && list.first.timed.is_none()
        && let [ast::Command::Compound(ast::CompoundCommand::Subshell(sub), redirects)] =
            list.first.seq.as_slice()
    {
        if let Some(redirects) = redirects
            && let Some(failed) = open_own_files(&redirects.0, shell, params).await
        {
            return Ok(failed);
        }
        params.give_files(shell);
        return match enter_nested(&sub.list, shell, params).await {
            Ok(list) => list.execute(shell, params).await,
            Err(failed) => Ok(failed),
        };
    }
    params.give_files(shell);
    list.execute(shell, params).await
}

/// JBash: takes the redirections that apply to all of a background job out of it.
#[cfg(target_os = "macos")]
fn take_redirects(list: &mut ast::AndOrList) -> Vec<ast::IoRedirect> {
    let ([], [command]) = (list.additional.as_slice(), list.first.seq.as_mut_slice()) else {
        return vec![];
    };
    match command {
        ast::Command::Compound(_, redirects) => redirects.take().map_or(vec![], |all| all.0),
        // Such as a function. What its arguments run still has the old files.
        ast::Command::Simple(ast::SimpleCommand {
            prefix: None,
            suffix: Some(suffix),
            ..
        }) if suffix.0.iter().all(|item| match item {
            CommandPrefixOrSuffixItem::IoRedirect(_) => true,
            CommandPrefixOrSuffixItem::Word(word) => !word.value.contains(['$', '`']),
            _ => false,
        }) =>
        {
            let items = std::mem::take(&mut suffix.0).into_iter();
            let (redirects, rest) = items.partition_map(|item| match item {
                CommandPrefixOrSuffixItem::IoRedirect(redirect) => {
                    itertools::Either::Left(redirect)
                }
                item => itertools::Either::Right(item),
            });
            suffix.0 = rest;
            redirects
        }
        _ => vec![],
    }
}

/// JBash: runs a list in a process of its own. Returns `None` if there can't be one.
#[cfg(target_os = "macos")]
fn start_process<SE: extensions::ShellExtensions>(
    job: &mut Option<(ast::AndOrList, Shell<SE>, ExecutionParameters)>,
    background: bool,
    group: ProcessGroup,
) -> Option<crate::processes::ChildProcess> {
    let folder = job.as_ref()?.1.folder.clone();
    let prepare = move |(mut list, mut shell, mut params): (_, Shell<SE>, ExecutionParameters)| {
        // Only the new process gets here.
        let options = shell.options_mut();
        // A job with a group of its own gets no interrupts that are meant for others.
        let background = background && !options.enable_job_control;
        if options.enable_job_control || options.interactive {
            options.leave_jobs_to_parent();
            sys::signal::leave_stops_to_parent();
        }
        params.process_group_policy = ProcessGroupPolicy::SameProcessGroup;
        shell.folder.settle();
        shell.traps_mut().own_process = true;
        let mut files = openfiles::Unshared::default();
        files.unshare(shell.open_files_mut())?;
        files.unshare(&mut params.open_files)?;
        sys::unix::fork::close_other_pipes(&files.descriptors());
        sys::unix::pending::update(shell.traps_mut())?;
        if background {
            sys::unix::pending::ignore_interrupts()?;
        }
        let pid = std::process::id().to_string();
        shell
            .env_mut()
            .set_global("BASHPID", ShellVariable::new(pid))?;
        Ok(async move {
            let ended = tokio::select! {
                biased;
                signal = crate::traps::ended_by_signal() => Err(signal),
                result = async {
                    // The job's own redirections are those of the process, so that it doesn't
                    // keep open what it doesn't use.
                    let redirects = take_redirects(&mut list);
                    if let Some(failed) =
                        open_own_files(&redirects, &mut shell, &mut params).await
                    {
                        return Ok(failed);
                    }
                    params.give_files(&mut shell);
                    shell.open_files_mut().settle()?;
                    let depth = shell.call_stack().function_call_depth();
                    *shell.last_mut() = Some(background::Last::new(None, &list, depth));
                    run_background(&list, &mut shell, &mut params).await
                } => Ok(result),
            };
            let result = match ended {
                Ok(result) => shell.leave_subshell(result, &params).await,
                Err(signal) => {
                    let _ = shell.end_by_signal(signal).await;
                    ExecutionResult::new(1)
                }
            };
            // A substitution on another thread that reads from the job sees its end.
            drop((shell, params));
            background::finish().await;
            result.exit_code.into()
        })
    };
    sys::unix::fork::start(job, folder, group, prepare).ok()
}

/// JBash: whether a subshell has to be a process of its own. Others can tell when it asks for
/// process numbers, or says what signals do.
pub(crate) fn needs_process(list: &ast::CompoundList) -> bool {
    let signals = |command: &ast::Command| {
        let command = match command {
            ast::Command::Simple(command) => command,
            ast::Command::Compound(ast::CompoundCommand::BraceGroup(group), _) => {
                return needs_process(&group.list);
            }
            ast::Command::Compound(ast::CompoundCommand::IfClause(command), _) => {
                let mut others = command.elses.iter().flatten();
                return needs_process(&command.then)
                    || others.any(|other| needs_process(&other.body));
            }
            _ => return false,
        };
        // A pipeline thread cannot lower Darwin's stack limit for its children.
        if command
            .word_or_name
            .as_ref()
            .is_some_and(|name| name.value == "ulimit")
        {
            return true;
        }
        let args = command.suffix.iter().flat_map(|suffix| &suffix.0);
        command
            .word_or_name
            .as_ref()
            .is_some_and(|name| name.value == "trap")
            && args.skip(1).any(|arg| {
                let CommandPrefixOrSuffixItem::Word(word) = arg else {
                    return false;
                };
                let own = ["EXIT", "0", "ERR", "DEBUG", "RETURN"];
                !own.contains(&word.value.as_str())
            })
    };
    crate::shell::names_processes()
        || list.0.iter().any(|ast::CompoundListItem(list, _)| {
            let rest = list.additional.iter().map(|next| match next {
                ast::AndOr::And(pipeline) | ast::AndOr::Or(pipeline) => pipeline,
            });
            let mut pipelines = std::iter::once(&list.first).chain(rest);
            pipelines.any(|pipeline| matches!(&*pipeline.seq, [command] if signals(command)))
        })
}

/// JBash: the same for a part of a pipeline.
#[cfg(target_os = "macos")]
fn stage_needs_process(
    command: &ast::Command,
    shell: &Shell<impl extensions::ShellExtensions>,
) -> bool {
    match command {
        // A program is a process anyway.
        ast::Command::Simple(command) => {
            crate::shell::names_processes()
                && command.word_or_name.as_ref().is_some_and(|name| {
                    shell.builtins().get(&name.value).is_some()
                        || shell.funcs().get(&name.value).is_some()
                })
        }
        ast::Command::Compound(ast::CompoundCommand::Subshell(command), _) => {
            needs_process(&command.list)
        }
        ast::Command::Compound(ast::CompoundCommand::BraceGroup(command), _) => {
            needs_process(&command.list)
        }
        ast::Command::Compound(..) => crate::shell::names_processes(),
        ast::Command::Function(_) => false,
    }
}

/// JBash: whether a part of a job is to be a process, as the job belongs to a line that somebody
/// typed. Only then Ctrl-Z stops all of it.
#[cfg(target_os = "macos")]
fn is_typed_job(
    shell: &Shell<impl extensions::ShellExtensions>,
    params: &ExecutionParameters,
) -> bool {
    params.line.is_some()
        && shell.options().interactive
        && shell.options().enable_job_control
        && sys::unix::fork::is_possible()
}

/// JBash: whether a command that somebody typed is a job with a shell of its own: `( … )`, or a
/// program with a redirection such as `< <( … )`, which then ends together with it.
#[cfg(target_os = "macos")]
fn needs_own_shell(
    command: &ast::Command,
    shell: &Shell<impl extensions::ShellExtensions>,
    params: &ExecutionParameters,
) -> bool {
    use ast::IoFileRedirectTarget::ProcessSubstitution;
    let fits = match command {
        ast::Command::Compound(compound, _) => {
            matches!(compound, ast::CompoundCommand::Subshell(_))
        }
        ast::Command::Simple(simple) => {
            let items = simple.suffix.iter().flat_map(|suffix| &suffix.0);
            let mut items = items.filter_map(|item| match item {
                CommandPrefixOrSuffixItem::IoRedirect(redirect) => Some(redirect),
                _ => None,
            });
            items.any(|redirect| {
                matches!(
                    redirect,
                    ast::IoRedirect::File(_, _, ProcessSubstitution(..))
                )
            }) && !runs_in_shell(command, shell)
        }
        ast::Command::Function(_) => false,
    };
    fits && is_typed_job(shell, params)
}

/// JBash: returns the process group of a new process of the shell.
///
/// # Arguments
///
/// * `params` - What the process starts with.
/// * `joins` - The group of the other parts of its pipeline.
/// * `foreground` - Whether the group gets the terminal.
#[cfg(target_os = "macos")]
fn group_for(params: &ExecutionParameters, joins: Option<i32>, foreground: bool) -> ProcessGroup {
    match params.process_group_policy {
        ProcessGroupPolicy::NewProcessGroup => ProcessGroup::New {
            take_foreground: foreground,
        },
        ProcessGroupPolicy::SameProcessGroup => {
            joins.map_or(ProcessGroup::Inherit, ProcessGroup::Join)
        }
    }
}

/// JBash: starts a process for a command in a subshell. Returns the subshell if there can't be one.
#[cfg(target_os = "macos")]
fn start_subshell<SE: extensions::ShellExtensions>(
    command: ast::Command,
    mut subshell: Shell<SE>,
    params: ExecutionParameters,
    background: bool,
    group: ProcessGroup,
) -> Result<crate::processes::ChildProcess, Box<(Shell<SE>, ExecutionParameters)>> {
    if !sys::unix::fork::is_possible() {
        return Err(Box::new((subshell, params)));
    }
    let list = ast::AndOrList {
        first: ast::Pipeline {
            timed: None,
            bang: false,
            seq: vec![command],
        },
        additional: vec![],
    };
    let fuses = std::mem::replace(&mut subshell.options_mut().fuse_pipelines, false);
    let mut job = Some((list, subshell, params));
    if let Some(child) = start_process(&mut job, background, group) {
        return Ok(child);
    }
    let Some((_, mut subshell, params)) = job else {
        unreachable!("only a new process takes it");
    };
    subshell.options_mut().fuse_pipelines = fuses;
    Err(Box::new((subshell, params)))
}

/// JBash: goes into the subshells of `( ( … ) )` and opens their files. As in Bash they are one,
/// which fails once, but `BASH_SUBSHELL` counts them. Returns the result if a file can't be opened.
async fn enter_nested<'a>(
    mut list: &'a ast::CompoundList,
    subshell: &mut Shell<impl extensions::ShellExtensions>,
    params: &mut ExecutionParameters,
) -> Result<&'a ast::CompoundList, ExecutionResult> {
    while let [ast::CompoundListItem(only, ast::SeparatorOperator::Sequence)] = list.0.as_slice()
        && only.additional.is_empty()
        && !only.first.bang
        && only.first.timed.is_none()
        && let [ast::Command::Compound(ast::CompoundCommand::Subshell(inner), redirects)] =
            only.first.seq.as_slice()
    {
        let depth = subshell.depth();
        subshell.replace_depth(depth + 1);
        if let Some(redirects) = redirects {
            if let Some(failed) = open_own_files(&redirects.0, subshell, params).await {
                return Err(failed);
            }
            params.give_files(subshell);
        }
        list = &inner.list;
    }
    Ok(list)
}

/// JBash: opens the files of a subshell in there. Returns its result if one can't be opened.
async fn open_own_files(
    redirects: &[ast::IoRedirect],
    subshell: &mut Shell<impl extensions::ShellExtensions>,
    params: &mut ExecutionParameters,
) -> Option<ExecutionResult> {
    for redirect in redirects {
        if let Err(err) = setup_redirect(subshell, params, redirect).await {
            if let Some(ended) = err.from_handler() {
                return Some(ended);
            }
            let _ = subshell.display_error(&mut params.stderr(subshell), &err);
            return Some(err.status_of_files(subshell));
        }
    }
    None
}

/// A single literal writer has no shell state to isolate. Returns its builtin, name and word.
fn literal_subshell<'a, SE: extensions::ShellExtensions>(
    list: &'a ast::CompoundList,
    shell: &Shell<SE>,
) -> Option<(crate::builtins::Registration<SE>, &'a str, &'a str)> {
    if let [item] = list.0.as_slice()
        && let Some(cmd) = simple_sync_command(item)
        && cmd.prefix.is_none()
        && let Some(name) = &cmd.word_or_name
        && let Some([CommandPrefixOrSuffixItem::Word(word)]) =
            cmd.suffix.as_ref().map(|suffix| suffix.0.as_slice())
    {
        let builtin = commands::literal_writer(shell, &name.value, &word.value)?;
        return Some((builtin, &name.value, &word.value));
    }
    None
}

/// Runs what [`literal_subshell`] has returned, with the output and errors of the subshell.
async fn run_literal_subshell<SE: extensions::ShellExtensions>(
    (builtin, name, word): (crate::builtins::Registration<SE>, &str, &str),
    shell: &mut Shell<SE>,
    params: &ExecutionParameters,
) -> Result<ExecutionResult, error::Error> {
    let args = vec![
        CommandArg::String(name.to_owned()),
        CommandArg::String(word.to_owned()),
    ];
    let context = commands::ExecutionContext::new(shell, name.to_owned(), params.clone());
    let result = commands::execute_builtin_command(&builtin, context, args).await;
    Ok(shell.end_subshell(result, || Some(params.stderr(shell))))
}

/// JBash: whether the redirection has a plain name or number, so that the shell can open it for a
/// subshell: nothing is worked out that could change it or go wrong in it.
fn has_literal_target(redirect: &ast::IoRedirect) -> bool {
    use ast::IoFileRedirectTarget::{Duplicate, Fd, Filename};
    match redirect {
        ast::IoRedirect::File(_, _, Fd(_)) => true,
        ast::IoRedirect::File(_, _, Filename(word) | Duplicate(word))
        | ast::IoRedirect::OutputAndError(word, _) => {
            crate::literal::literal(word.value.as_bytes())
        }
        _ => false,
    }
}

/// JBash: runs a subshell with redirections. As in Bash it opens its files itself, so that what
/// their names change or get wrong stays in there.
pub(crate) async fn run_redirected_subshell(
    list: &ast::CompoundList,
    redirects: &ast::RedirectList,
    shell: &mut Shell<impl extensions::ShellExtensions>,
    mut params: ExecutionParameters,
) -> Result<ExecutionResult, error::Error> {
    if redirects.0.iter().all(has_literal_target)
        && let Some(writer) = literal_subshell(list, shell)
    {
        return match open_own_files(&redirects.0, shell, &mut params).await {
            Some(failed) => Ok(failed),
            None => run_literal_subshell(writer, shell, &params).await,
        };
    }
    let mut subshell = shell.clone();
    *subshell.loops_mut() = 0;
    if let Some(failed) = open_own_files(&redirects.0, &mut subshell, &mut params).await {
        return Ok(failed);
    }
    params.give_files(&mut subshell);
    run_subshell(list, subshell, params).await
}

/// JBash: runs the commands of a subshell and ends it. It gets a process of its own if it needs
/// one and there can be one.
pub(crate) async fn run_subshell<SE: extensions::ShellExtensions>(
    list: &ast::CompoundList,
    mut subshell: Shell<SE>,
    mut params: ExecutionParameters,
) -> Result<ExecutionResult, error::Error> {
    let list = match enter_nested(list, &mut subshell, &mut params).await {
        Ok(list) => list,
        Err(failed) => return Ok(failed),
    };
    #[cfg(target_os = "macos")]
    if needs_process(list) {
        let command = ast::CompoundCommand::Subshell(ast::SubshellCommand {
            list: list.clone(),
            loc: brush_parser::SourceSpan::default(),
        });
        let command = ast::Command::Compound(command, None);
        match start_subshell(command, subshell, params, false, ProcessGroup::Inherit) {
            Ok(mut child) => loop {
                if let crate::processes::ProcessWaitResult::Completed(result) = child.wait().await?
                {
                    return Ok(result);
                }
            },
            Err(back) => (subshell, params) = *back,
        }
    }
    #[cfg(target_os = "macos")]
    let _stay = subshell.folder.stay();
    // Handle errors within the subshell context to prevent fatal errors
    // from propagating to the parent shell.
    #[cfg(target_os = "macos")]
    if params.line.is_some() {
        let result = tokio::select! {
            biased;
            result = list.execute(&mut subshell, &params) => Some(result),
            () = sys::unix::pending::interrupted_here() => None,
        };
        let result = result.unwrap_or_else(|| {
            // All around it ends, too, but its handler can clean up first.
            subshell.give_back_all_files();
            sys::unix::pending::pass_on_interrupt();
            let _ = writeln!(subshell.stderr());
            Ok(ExecutionExitCode::Interrupted.into())
        });
        return Ok(subshell.leave_subshell(result, &params).await);
    }
    let result = list.execute(&mut subshell, &params).await;
    Ok(subshell.leave_subshell(result, &params).await)
}

fn spawn_async_ao_list_in_task<'a, SE: extensions::ShellExtensions>(
    ao_list: ast::AndOrList,
    title: String,
    shell: &'a mut Shell<SE>,
    params: ExecutionParameters,
    seen: bool,
) -> &'a jobs::Job {
    let mut cloned_shell = shell.clone();
    let alone = is_simple(&ao_list);
    cloned_shell.alone = alone && !shell.is_subshell();
    cloned_shell.traps_mut().seen = alone && seen;
    if !alone {
        *cloned_shell.loops_mut() = 0;
    }

    // Mark the child shell as not interactive; we don't want it messing with the terminal too much.
    cloned_shell.options_mut().interactive = false;
    #[cfg(target_os = "macos")]
    {
        cloned_shell.options_mut().fuse_pipelines = false;
    }

    #[cfg(target_os = "macos")]
    let group = group_for(&params, None, false);
    let mut job = Some((ao_list, cloned_shell, params));
    #[cfg(target_os = "macos")]
    if sys::unix::fork::is_possible()
        && let Some(child) = start_process(&mut job, true, group)
    {
        let task = jobs::JobTask::External(child.reaped_by(shell.task_spawner()));
        let job = jobs::Job::new([task], title, jobs::JobState::Running);
        return shell.jobs_mut().add_as_current(job);
    }

    let Some((ao_list, mut cloned_shell, mut params)) = job else {
        unreachable!("only a new process takes it");
    };
    let running = background::start(title.clone());
    let pid = running.0.pid;
    // What this shell ignores, the job ignores from its first moment.
    running.0.set_handled(cloned_shell.traps());
    cloned_shell.traps_mut().background = Some(running.0.clone());
    let _ = cloned_shell
        .env_mut()
        .set_global("BASHPID", ShellVariable::new(pid.to_string()));

    // The job runs in a shell of its own, so only its status leaves it.
    let join_handle = shell.task_spawner().spawn_apart(async move {
        let depth = cloned_shell.call_stack().function_call_depth();
        *cloned_shell.last_mut() = Some(background::Last::new(Some(&running.0), &ao_list, depth));
        let ended = tokio::select! {
            biased;
            signal = running.0.ended() => Err(signal),
            result = run_background(&ao_list, &mut cloned_shell, &mut params) => {
                Ok(result)
            }
        };
        Ok(match ended {
            Ok(result) => cloned_shell.leave_subshell(result, &params).await,
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            Err(signal) => {
                let result = ExecutionResult::new(128 + signal as u8);
                if signal != 9 {
                    let _ = cloned_shell
                        .leave_subshell(Ok(ExecutionResult::new(128 + signal as u8)), &params)
                        .await;
                }
                result
            }
        })
    });

    let job = jobs::Job::new(
        [jobs::JobTask::Internal(join_handle)],
        title,
        jobs::JobState::Running,
    );
    shell.jobs_mut().add_as_current(job.or_pid(|| pid))
}

#[async_trait::async_trait]
impl Execute for ast::AndOrList {
    async fn execute(
        &self,
        shell: &mut Shell<impl extensions::ShellExtensions>,
        params: &ExecutionParameters,
    ) -> Result<ExecutionResult, error::Error> {
        let has_operators = !self.additional.is_empty();

        // For the first command, suppress errexit if there are more commands after it
        let mut first_params = Cow::Borrowed(params);
        if has_operators {
            first_params.to_mut().suppress_errexit = true;
        }

        let mut result = self.first.execute(shell, &first_params).await?;

        for (index, next_ao) in self.additional.iter().enumerate() {
            // Check for non-normal control flow.
            if !result.is_normal_flow() {
                break;
            }

            let (is_and, pipeline) = match next_ao {
                ast::AndOr::And(p) => (true, p),
                ast::AndOr::Or(p) => (false, p),
            };

            // If we short-circuit, then we don't break out of the whole loop
            // but we skip evaluating the current pipeline. We'll then continue
            // on and possibly evaluate a subsequent one (depending on the
            // operator before it).
            if is_and {
                if !result.is_success() {
                    continue;
                }
            } else if result.is_success() {
                continue;
            }

            // For the last command in the chain, use original params (errexit not suppressed)
            // For earlier commands, suppress errexit
            let mut params = Cow::Borrowed(params);

            let is_last = index == self.additional.len() - 1;
            if !is_last {
                params.to_mut().suppress_errexit = true;
            }

            result = pipeline.execute(shell, &params).await?;
        }

        Ok(result)
    }
}

#[async_trait::async_trait]
impl Execute for ast::Pipeline {
    async fn execute(
        &self,
        shell: &mut Shell<impl extensions::ShellExtensions>,
        params: &ExecutionParameters,
    ) -> Result<ExecutionResult, error::Error> {
        // Loops such as `while [ $(jobs -r | wc -l) -ge 4 ]` depend on the jobs' state.
        shell.jobs_mut().refresh();
        // Before the job enters a function, whose own commands count.
        let handled = shell.traps().handles_failures() && !shell.is_whole_job(self);
        shell.enter_pipeline(self);

        // Capture current timing if so requested.
        let stopwatch = self
            .timed
            .is_some()
            .then(timing::start_timing)
            .transpose()?;

        let mut params = Cow::Borrowed(params);

        // If this pipeline is negated, suppress errexit for commands within it
        if self.bang {
            params.to_mut().suppress_errexit = true;
        }

        // Spawn all the processes required for the pipeline, connecting outputs/inputs with pipes
        // as needed.
        // A single command runs in this shell, without a pipe, job group or
        // heap-allocated queue. Keep the shared wait and status handling.
        #[cfg(target_os = "macos")]
        let fused = if shell.options().fuse_pipelines {
            let mut left = crate::fuse::Left::default();
            let result = crate::fuse::run(self, shell, &params, &mut left).await;
            if result.is_none()
                && let Some(mut file) = left.original
            {
                // Finish reading the original inode, even after rename or unlink.
                use std::io::Seek as _;
                file.rewind()?;
                params.to_mut().set_fd(OpenFiles::STDIN_FD, file.into());
                params.to_mut().grep_from_stdin = true;
            }
            if left.lines != params.lines {
                params.to_mut().lines = left.lines;
            }
            result
        } else {
            None
        };
        #[cfg(not(target_os = "macos"))]
        let fused: Option<[u8; 8]> = None;
        let (single, stages) = if let Some(codes) = fused {
            if shell.traps().has_outer()
                && let Some(last) = self.seq.last()
            {
                name_command(last, shell);
            }
            let completed = |&code| ExecutionSpawnResult::Completed(ExecutionResult::new(code));
            if self.seq.len() == 1 {
                (Some(completed(&codes[0])), Vec::new())
            } else {
                (
                    None,
                    codes[..self.seq.len()].iter().map(completed).collect(),
                )
            }
        } else if let [command] = self.seq.as_slice() {
            let context = PipelineExecutionContext {
                shell: commands::ShellForCommand::ParentShell(shell),
                process_group_id: None,
            };
            let result = command
                .execute_in_pipeline(context, params.as_ref().clone())
                .await?;
            (Some(result), Vec::new())
        } else {
            let stages = spawn_pipeline_processes(self, shell, &params, false).await?;
            (None, stages)
        };
        if single
            .iter()
            .chain(&stages)
            .all(|stage| matches!(stage, ExecutionSpawnResult::StartedProcess(_)))
        {
            shell.programs_started();
        }
        let spawn_results = single.into_iter().chain(stages);
        finish_pipeline(self, spawn_results, stopwatch, handled, shell, &params).await
    }
}

/// JBash: puts a command into `BASH_COMMAND`.
fn name_command(command: &ast::Command, shell: &mut Shell<impl extensions::ShellExtensions>) {
    use std::fmt::Write as _;

    commands::set_command_variable(shell, |text| {
        let _ = write!(text, "{command}");
    });
}

/// JBash: tells the handlers which part of a pipeline failed: the last one that this shell has
/// started, or `(( … ))`, `[[ … ]]` or `( … )`. A simple command on its own has done that itself.
fn name_failure(pipeline: &ast::Pipeline, shell: &mut Shell<impl extensions::ShellExtensions>) {
    let command = match pipeline.seq.as_slice() {
        [ast::Command::Simple(_)] => None,
        [command] => Some(command),
        commands => commands.iter().rfind(|command| {
            use ast::{Command, CompoundCommand::Subshell};
            matches!(
                command,
                Command::Simple(_) | Command::Compound(Subshell(_), _)
            )
        }),
    };
    if let Some(command) = command {
        name_command(command, shell);
    }
}

/// Waits for a pipeline's commands and applies everything that follows from their status.
async fn finish_pipeline(
    pipeline: &ast::Pipeline,
    spawn_results: impl Iterator<Item = ExecutionSpawnResult> + Send,
    stopwatch: Option<timing::Stopwatch>,
    handled: bool,
    shell: &mut Shell<impl extensions::ShellExtensions>,
    params: &ExecutionParameters,
) -> Result<ExecutionResult, error::Error> {
    // Wait for the processes. This also has a side effect of updating pipeline status.
    let mut result =
        wait_for_pipeline_processes_and_update_status(pipeline, spawn_results, shell, params)
            .await?;

    // Invert the exit code if requested.
    if pipeline.bang && !result.is_return_or_exit() {
        result.exit_code = ExecutionExitCode::from(if result.is_success() { 1 } else { 0 });
        // JBash: as in Bash, these two leave the inverted code.
        use ast::CompoundCommand::{Arithmetic, ExtendedTest};
        if let [ast::Command::Compound(Arithmetic(_) | ExtendedTest(_), _)] = &pipeline.seq[..] {
            *shell.last_pipeline_statuses_mut() = vec![result.exit_code.into()];
        }
    }

    // Update exit status.
    shell.set_last_exit_status(result.exit_code.into());

    // JBash: run trap commands between pipelines.
    #[cfg(target_os = "macos")]
    if let Some(ended) = shell.run_signal_handlers(params).await? {
        return Ok(ended);
    }

    let counted = matches!(pipeline.seq.as_slice(), [ast::Command::Compound(command, _)] if !fails_itself(command));
    if !counted && !pipeline.bang {
        if !result.is_success() && (!shell.traps().is_empty() || shell.traps().has_outer()) {
            name_failure(pipeline, shell);
        }
        result = count_failure(result, handled, shell, params).await?;
    }

    // If requested, report timing.
    if let (Some(timed), Some(stopwatch)) = (&pipeline.timed, &stopwatch)
        && let Some(mut stderr) = params.try_fd(shell, openfiles::OpenFiles::STDERR_FD)
    {
        let timing = stopwatch.stop()?;
        if timed.is_posix_output() {
            std::write!(
                stderr,
                "real {}\nuser {}\nsys {}\n",
                timing::format_duration_posixly(&timing.wall),
                timing::format_duration_posixly(&timing.user),
                timing::format_duration_posixly(&timing.system),
            )?;
        } else {
            std::write!(
                stderr,
                "\nreal\t{}\nuser\t{}\nsys\t{}\n",
                timing::format_duration_non_posixly(&timing.wall),
                timing::format_duration_non_posixly(&timing.user),
                timing::format_duration_non_posixly(&timing.system),
            )?;
        }
    }

    Ok(result)
}

async fn spawn_pipeline_processes(
    pipeline: &ast::Pipeline,
    shell: &mut Shell<impl extensions::ShellExtensions>,
    params: &ExecutionParameters,
    background: bool,
) -> Result<Vec<ExecutionSpawnResult>, error::Error> {
    let pipeline_len = pipeline.seq.len();
    let alone = shell.depth() == usize::from(background);
    let mut pipe_readers = vec![];
    let mut pipe_writers = vec![];
    let mut spawn_results = Vec::with_capacity(pipeline_len);
    let mut process_group_id: Option<i32> = None;
    #[cfg(target_os = "macos")]
    let typed = !background && is_typed_job(shell, params);
    #[cfg(not(target_os = "macos"))]
    let typed = false;
    // JBash: what somebody types has to reach all parts, and some run in this process.
    let one_group = params.line.is_some()
        && !background
        && !typed
        && pipeline_len > 1
        && pipeline.seq.iter().any(|part| runs_in_shell(part, shell));

    // Create pipes to use between commands, but only bother doing so if there's more than one
    // command.
    if pipeline_len > 1 {
        pipe_readers.reserve_exact(pipeline_len - 1);
        pipe_writers.reserve_exact(pipeline_len - 1);

        for _ in 0..(pipeline_len - 1) {
            let (reader, writer) = sys::pipes::pipe()?;
            pipe_readers.push(Some(reader.into()));
            pipe_writers.push(Some(writer.into()));
        }
        // Push `None` to the readers; it will be popped off by the *first* command, which will
        // mean that command gets its stdin from the execution parameters' current stdin.
        pipe_readers.push(None);
    }

    for (current_pipeline_index, command) in pipeline.seq.iter().enumerate() {
        //
        // We run a command directly in the current shell if either of the following is true:
        //     * There's only one command in the pipeline.
        //     * This is the *last* command in the pipeline, the lastpipe option is enabled, and job
        //       monitoring is disabled.
        // Otherwise, we spawn a separate subshell for each command in the pipeline.
        //

        let run_in_current_shell = pipeline_len == 1
            || (current_pipeline_index == pipeline_len - 1
                && shell.options().runs_last_stage()
                && !background);

        // Set up parameters appropriate for this command.
        let mut cmd_params = params.clone();
        #[cfg(target_os = "macos")]
        {
            cmd_params.grep_from_stdin &= current_pipeline_index == 0;
            cmd_params.piped |= current_pipeline_index + 1 < pipeline_len;
            cmd_params.lines = params.lines.filter(|_| current_pipeline_index == 0);
        }

        // Install pipes.
        if let Some(Some(reader)) = pipe_readers.pop() {
            cmd_params.open_files.set_fd(OpenFiles::STDIN_FD, reader);
        }
        if let Some(Some(writer)) = pipe_writers.pop() {
            cmd_params.open_files.set_fd(OpenFiles::STDOUT_FD, writer);
        }

        // A stage in a shell of its own is a subshell: an error ends the stage
        // alone, reported on the stage's standard error.
        let stage_stderr = if run_in_current_shell {
            None
        } else {
            cmd_params.try_stderr(shell)
        };

        let pipeline_context = if !run_in_current_shell {
            // Make sure that all commands in the pipeline are in the same process group.
            if current_pipeline_index > 0 || one_group {
                cmd_params.process_group_policy = ProcessGroupPolicy::SameProcessGroup;
            }

            let simple = matches!(command, ast::Command::Simple(_));
            if let ast::Command::Simple(command) = command
                && !background
                && traces(shell)
                && let Some(ended) = {
                    shell.set_current_cmd(command);
                    Box::pin(commands::on_preexecute(shell, command, params)).await
                }
            {
                // What the handler skips leaves no status.
                if ended.is_normal_flow() {
                    continue;
                }
                spawn_results.push(ended.into());
                break;
            }
            let mut target = Box::new(shell.clone());
            // A job has a copy of the shell already.
            target.alone = alone && simple;
            target.traps_mut().seen = simple;
            // JBash: as in Bash, `break` alone ends such a stage silently.
            if !matches!(command, ast::Command::Simple(_)) {
                *target.loops_mut() = 0;
            }
            // JBash: what is no program needs a shell, which is a process of its own in a job.
            #[cfg(target_os = "macos")]
            if background || typed {
                if background {
                    // `shell` is a copy for the job already. Both are one subshell.
                    target.replace_depth(shell.depth());
                }
                if starts_at_once(command, &mut target, &cmd_params).await {
                    // Programs ignore interrupts as such a shell does.
                    cmd_params.coprocess = background && !shell.options().enable_job_control;
                } else {
                    let group = group_for(&cmd_params, process_group_id, typed);
                    match start_subshell(command.clone(), *target, cmd_params, background, group) {
                        Ok(child) => {
                            process_group_id = process_group_id.or(child.pgid());
                            spawn_results.push(ExecutionSpawnResult::StartedProcess(child));
                            continue;
                        }
                        // As in the foreground a thread runs it when there can't be a process.
                        Err(back) => {
                            let shell;
                            (shell, cmd_params) = *back;
                            target = Box::new(shell);
                        }
                    }
                }
            }
            // JBash: as in Bash each part opens its own files. This thread has to start the others,
            // and to notice when their programs end.
            if opens_fifo(command, &target, &cmd_params).await {
                // No other part gets to know its process group.
                cmd_params.process_group_policy = ProcessGroupPolicy::SameProcessGroup;
                let task = spawn_whole_stage(command.clone(), target, cmd_params, stage_stderr);
                spawn_results.push(ExecutionSpawnResult::StartedTask(task.await));
                continue;
            }
            PipelineExecutionContext {
                shell: commands::ShellForCommand::OwnedShell {
                    target,
                    parent: shell,
                },
                process_group_id,
            }
        } else {
            // JBash: a program alone in the background, as above.
            #[cfg(target_os = "macos")]
            if background {
                cmd_params.coprocess = !shell.options().enable_job_control;
            }
            PipelineExecutionContext {
                shell: commands::ShellForCommand::ParentShell(shell),
                process_group_id,
            }
        };

        let spawn_result = match command
            .execute_in_pipeline(pipeline_context, cmd_params)
            .await
        {
            // A stage in a shell of its own that's done already ends here.
            Ok(ExecutionSpawnResult::Completed(result)) if !run_in_current_shell => {
                shell.end_subshell(Ok(result), || stage_stderr).into()
            }
            Ok(spawn_result) => spawn_result,
            Err(error) if !run_in_current_shell => {
                let alone = alone && matches!(command, ast::Command::Simple(_));
                let alone = std::mem::replace(&mut shell.alone, alone);
                let ended = shell.end_subshell(Err(error), || stage_stderr);
                shell.alone = alone;
                ended.into()
            }
            Err(error) => return Err(error),
        };

        // Update the process group ID if something was spawned.
        if let ExecutionSpawnResult::StartedProcess(child) = &spawn_result {
            if process_group_id.is_none() {
                process_group_id = child.pgid();
            }
        }

        spawn_results.push(spawn_result);
    }

    Ok(spawn_results)
}

async fn wait_for_pipeline_processes_and_update_status(
    pipeline: &ast::Pipeline,
    process_spawn_results: impl Iterator<Item = ExecutionSpawnResult> + Send,
    shell: &mut Shell<impl extensions::ShellExtensions>,
    params: &ExecutionParameters,
) -> Result<ExecutionResult, error::Error> {
    let mut result = ExecutionResult::success();
    let mut stopped_children = vec![];
    let mut last_failure_exit_code: Option<ExecutionExitCode> = None;
    #[cfg(target_os = "macos")]
    let mut interrupted = false;

    // JBash: a command that runs others leaves their codes.
    let own = match pipeline.seq.as_slice() {
        [ast::Command::Compound(command, _)] => fails_itself(command),
        [ast::Command::Function(_)] => false,
        _ => true,
    };
    // Clear our the pipeline status so we can start filling it out.
    if own {
        shell.last_pipeline_statuses_mut().clear();
    }

    for child in process_spawn_results {
        // JBash: `wait` and a group in braces pass on what they waited for. Only the command that
        // started the program says how it ended.
        #[cfg(target_os = "macos")]
        let started = matches!(child, ExecutionSpawnResult::StartedProcess(_));
        let wait_result = match child {
            ExecutionSpawnResult::Completed(result) => ExecutionWaitResult::Completed(result),
            child if !stopped_children.is_empty() => child.poll().await?,
            child => child.wait().await?,
        };

        // A signal ends the shell: whoever waits for that drops this future.
        #[cfg(target_os = "macos")]
        if sys::unix::pending::ending() {
            std::future::pending::<()>().await;
        }

        match wait_result {
            ExecutionWaitResult::Completed(current_result) => {
                result = current_result;
                #[cfg(target_os = "macos")]
                {
                    let by_interrupt = matches!(result.exit_code, ExecutionExitCode::Signaled(sig) if i32::from(sig) == libc::SIGINT);
                    interrupted |= started && by_interrupt;
                }
                #[cfg(target_os = "macos")]
                if started
                    && matches!(result.exit_code, ExecutionExitCode::Signaled(sig) if i32::from(sig) == libc::SIGTERM)
                    && pipeline.seq.len() == 1
                    && !shell.options().interactive
                {
                    writeln!(params.stderr(shell), "{:<27}{}", "Terminated: 15", pipeline)?;
                }
                shell.set_last_exit_status(result.exit_code.into());
                if own {
                    let statuses = shell.last_pipeline_statuses_mut();
                    statuses.push(result.exit_code.into());
                }

                // Track the last failure for pipefail option
                if !result.is_success() {
                    last_failure_exit_code = Some(result.exit_code);
                }
                // JBash: the last part has the status of the job, also if it has ended.
                if !stopped_children.is_empty() {
                    let ended = ExecutionResult::new(result.exit_code.into());
                    stopped_children.push(jobs::JobTask::ended(Ok(ended)));
                }
            }
            ExecutionWaitResult::Stopped(child) => {
                result = ExecutionResult::stopped();
                shell.set_last_exit_status(result.exit_code.into());
                shell
                    .last_pipeline_statuses_mut()
                    .push(result.exit_code.into());

                stopped_children.push(jobs::JobTask::External(child));
            }
        }
    }

    // Apply pipefail semantics if enabled
    // JBash: as in Bash, `exit` and `return` leave their own code.
    if shell.options().return_last_failure_from_pipeline && !result.is_return_or_exit() {
        if let Some(failure_exit_code) = last_failure_exit_code {
            result.exit_code = failure_exit_code;
        }
    }

    if shell.options().interactive {
        sys::terminal::move_self_to_foreground()?;
    }

    // JBash: Ctrl-C ends the line, unless a handler decides that. As in Bash 5.3, `if` and the like go
    // on if the program is in no list and no loop.
    #[cfg(target_os = "macos")]
    if let Some(line) = params.line {
        let interrupt = crate::traps::TrapSignal::Signal(nix::sys::signal::Signal::SIGINT);
        if interrupted && !sys::unix::pending::is_over(line) {
            if (params.in_list || shell.loops() > 0) && !shell.traps().handles(interrupt) {
                sys::unix::pending::interrupt();
            } else {
                // What comes next isn't to stand behind the `^C`.
                let _ = writeln!(params.stderr(shell));
            }
        }
        if sys::unix::pending::is_over(line) {
            // This thread drops the line. A part of it on another one ends itself.
            if sys::unix::pending::ending() {
                std::future::pending::<()>().await;
            }
            // As in Bash 5.3, the ERR handler still runs for a command, but not for a pipeline.
            let by_interrupt = u8::from(result.exit_code) == 130 && result.is_normal_flow();
            if !by_interrupt || params.suppress_errexit || pipeline.seq.len() > 1 {
                return Ok(end_of_line());
            }
        }
    }

    // If there were stopped jobs, then encapsulate the pipeline as a managed job and hand it
    // off to the job manager.
    if !stopped_children.is_empty() {
        let job = shell.jobs_mut().add_as_current(jobs::Job::new(
            stopped_children,
            pipeline.to_string(),
            jobs::JobState::Stopped,
        ));

        let formatted = job.to_string();

        // N.B. We use the '\r' to overwrite any ^Z output.
        writeln!(params.stderr(shell), "\r{formatted}")?;
    }

    Ok(result)
}

#[async_trait::async_trait]
impl<SE: extensions::ShellExtensions> ExecuteInPipeline<SE> for ast::Command {
    async fn execute_in_pipeline(
        &self,
        mut pipeline_context: PipelineExecutionContext<'_, SE>,
        mut params: ExecutionParameters,
    ) -> Result<ExecutionSpawnResult, error::Error> {
        if pipeline_context.shell.options().do_not_execute_commands {
            return Ok(ExecutionSpawnResult::Completed(ExecutionResult::success()));
        }

        // Updates the shell with information about the currently executing command.
        pipeline_context.shell.set_current_cmd(self);

        #[cfg(target_os = "macos")]
        {
            pipeline_context.shell = match pipeline_context.shell {
                commands::ShellForCommand::ParentShell(shell)
                    if needs_own_shell(self, shell, &params) =>
                {
                    let group = group_for(&params, None, true);
                    let mut subshell = shell.clone();
                    *subshell.loops_mut() = 0;
                    match start_subshell(self.clone(), subshell, params, false, group) {
                        Ok(child) => return Ok(ExecutionSpawnResult::StartedProcess(child)),
                        Err(back) => (_, params) = *back,
                    }
                    commands::ShellForCommand::ParentShell(shell)
                }
                commands::ShellForCommand::OwnedShell { target, parent }
                    if stage_needs_process(self, &target) =>
                {
                    let group = group_for(&params, pipeline_context.process_group_id, false);
                    match start_subshell(self.clone(), *target, params, false, group) {
                        Ok(child) => return Ok(ExecutionSpawnResult::StartedProcess(child)),
                        Err(back) => {
                            let target;
                            (target, params) = *back;
                            let target = Box::new(target);
                            commands::ShellForCommand::OwnedShell { target, parent }
                        }
                    }
                }
                shell => shell,
            };
        }

        match self {
            Self::Simple(simple) => simple.execute_in_pipeline(pipeline_context, params).await,
            Self::Compound(compound, redirects) => {
                // JBash: in a pipeline the subshell is there already.
                if let (ast::CompoundCommand::Subshell(sub), Some(redirects)) =
                    (compound, redirects)
                    && let commands::ShellForCommand::ParentShell(shell) =
                        &mut pipeline_context.shell
                {
                    let result = run_redirected_subshell(&sub.list, redirects, shell, params);
                    return Ok(Box::pin(result).await?.into());
                }
                // Set up any additional redirects.
                if let Some(redirects) = redirects {
                    for redirect in &redirects.0 {
                        let shell = &mut pipeline_context.shell;
                        let Err(err) = setup_redirect(shell, &mut params, redirect).await else {
                            continue;
                        };
                        // As in Bash the command fails, and the script goes on.
                        if let Some(ended) = err.from_handler() {
                            return Ok(ended.into());
                        }
                        let commands::ShellForCommand::ParentShell(shell) = shell else {
                            return Err(err);
                        };
                        if err.ends_script() {
                            return Err(err);
                        }
                        let _ = shell.display_error(&mut params.stderr(shell), &err);
                        let mut result = ExecutionResult::general_error();
                        if !fails_itself(compound) {
                            shell.set_last_exit_status(result.exit_code.into());
                            let handled = shell.traps().handles_failures();
                            result = count_failure(result, handled, shell, &params).await?;
                        }
                        return Ok(result.into());
                    }
                }

                #[cfg(target_os = "macos")]
                if let ast::CompoundCommand::WhileClause(clause) = compound {
                    use ast::{
                        IoFileRedirectKind::Read, IoFileRedirectTarget::ProcessSubstitution,
                    };
                    let piped = matches!(
                        pipeline_context.shell,
                        commands::ShellForCommand::OwnedShell { .. }
                    );
                    let own = redirects
                        .iter()
                        .flat_map(|redirects| &redirects.0)
                        .any(|one| {
                            matches!(
                                one,
                                ast::IoRedirect::File(
                                    None | Some(0),
                                    Read,
                                    ProcessSubstitution(..)
                                )
                            )
                        });
                    if piped || own {
                        let shell = &pipeline_context.shell;
                        params.ahead = hot::reads_all(shell, &params, clause, !own);
                    }
                }

                match pipeline_context.shell {
                    // An owned shell is a discarded clone, so this stage can run asynchronously.
                    // That lets the pipeline start readers before writers fill the pipe.
                    commands::ShellForCommand::OwnedShell { target, .. } => {
                        let task = spawn_compound_in_subshell(*target, compound.clone(), params);
                        Ok(ExecutionSpawnResult::StartedTask(task.await))
                    }
                    commands::ShellForCommand::ParentShell(shell) => {
                        let replaced = params.give_files(shell);
                        let lent = shell.lend_files(replaced);
                        let mut result = compound.execute(shell, &params).await;
                        if redirects.is_some() {
                            result =
                                result.map_err(|e| commands::leave_function(shell, &params, e));
                        }
                        shell.give_back_files(lent);
                        Ok(result?.into())
                    }
                }
            }
            Self::Function(func) => Ok(func
                .execute(&mut pipeline_context.shell, &params)
                .await?
                .into()),
        }
    }
}

enum WhileOrUntil {
    While,
    Until,
}

pub(crate) fn simple_sync_command(item: &ast::CompoundListItem) -> Option<&ast::SimpleCommand> {
    let ast::CompoundListItem(list, sep) = item;
    let p = &list.first;
    if matches!(sep, ast::SeparatorOperator::Async)
        || !list.additional.is_empty()
        || p.bang
        || p.timed.is_some()
    {
        return None;
    }
    let [ast::Command::Simple(c)] = p.seq.as_slice() else {
        return None;
    };
    Some(c)
}

#[async_trait::async_trait]
impl Execute for ast::CompoundCommand {
    async fn execute(
        &self,
        shell: &mut Shell<impl extensions::ShellExtensions>,
        params: &ExecutionParameters,
    ) -> Result<ExecutionResult, error::Error> {
        match self {
            Self::BraceGroup(ast::BraceGroupCommand { list, .. }) => {
                run_list(list, shell, params).await
            }
            Self::Subshell(ast::SubshellCommand { list, .. }) => {
                if let Some(writer) = literal_subshell(list, shell) {
                    return run_literal_subshell(writer, shell, params).await;
                }
                // Clone off a new subshell, and run the body of the subshell there.
                // TODO(source-info): Do we need to reset the line number?
                let mut subshell = shell.clone();
                *subshell.loops_mut() = 0;
                let mut params = params.clone();
                params.give_files(&mut subshell);
                run_subshell(list, subshell, params).await
            }
            Self::CaseClause(c) => c.execute(shell, params).await,
            Self::IfClause(i) => i.execute(shell, params).await,
            Self::Arithmetic(a) => a.execute(shell, params).await,
            Self::Coprocess(c) => c.execute(shell, params).await,
            Self::ExtendedTest(e) => {
                if traces(shell)
                    && let Some(ended) =
                        Box::pin(commands::before_part(shell, params, self.to_string())).await
                {
                    return Ok(ended);
                }
                let holds = extendedtests::eval_extended_test_expr(&e.expr, shell, params).await?;
                Ok(ExecutionResult::new(u8::from(!holds)))
            }
            Self::ForClause(_)
            | Self::SelectClause(_)
            | Self::WhileClause(_)
            | Self::UntilClause(_)
            | Self::ArithmeticForClause(_) => {
                *shell.loops_mut() += 1;
                let result = match self {
                    Self::ForClause(f) => f.execute(shell, params).await,
                    Self::SelectClause(s) => crate::select::execute(s, shell, params).await,
                    Self::WhileClause(w) => (WhileOrUntil::While, w).execute(shell, params).await,
                    Self::UntilClause(u) => (WhileOrUntil::Until, u).execute(shell, params).await,
                    Self::ArithmeticForClause(a) => a.execute(shell, params).await,
                    _ => unreachable!(),
                };
                *shell.loops_mut() -= 1;
                result
            }
        }
    }
}

#[async_trait::async_trait]
impl Execute for ast::CoprocessCommand {
    async fn execute(
        &self,
        shell: &mut Shell<impl extensions::ShellExtensions>,
        params: &ExecutionParameters,
    ) -> Result<ExecutionResult, error::Error> {
        if shell.options().do_not_execute_commands {
            return Ok(ExecutionResult::success());
        }

        // Resolve the name of the variable that will receive the coprocess's file descriptors.
        let name = self
            .name
            .as_ref()
            .map_or(Cow::Borrowed("COPROC"), |w| Cow::Owned(w.to_string()));

        if !valid_variable_name(&name) {
            writeln!(
                params.stderr(shell),
                "coproc {name}: not a valid identifier"
            )?;
            return Ok(ExecutionExitCode::GeneralError.into());
        }

        // Set up the pipes that we'll use to communicate with the coprocess.
        let (stdin_reader, stdin_writer) = sys::pipes::pipe()?;
        let (stdout_reader, stdout_writer) = sys::pipes::pipe()?;

        let mut child_params = params.clone();
        child_params
            .open_files
            .set_fd(OpenFiles::STDIN_FD, stdin_reader.into());
        child_params
            .open_files
            .set_fd(OpenFiles::STDOUT_FD, stdout_writer.into());

        let list = ast::AndOrList {
            first: ast::Pipeline {
                timed: None,
                bang: false,
                seq: vec![(*self.body).clone()],
            },
            additional: vec![],
        };
        let title = format!("coproc {name}");
        // Publishing a forked shell's PID before it execs can lose an immediate
        // kill on Darwin. Start a plain external program with its pipes in place.
        #[cfg(target_os = "macos")]
        let direct = if !shell.options().enable_job_control
            && !shell.options().interactive
            && let [ast::Command::Simple(cmd)] = list.first.seq.as_slice()
            && cmd.prefix.is_none()
            && let Some(word) = &cmd.word_or_name
            && crate::literal::literal(word.value.as_bytes())
            && cmd.suffix.iter().flat_map(|s| &s.0).all(|item| {
                matches!(item, CommandPrefixOrSuffixItem::Word(w) if crate::literal::literal(w.value.as_bytes()))
            })
        {
            let mut sub = shell.clone();
            sub.options_mut().interactive = false;
            sub.options_mut().fuse_pipelines = false;
            if let Some(pipeline) = background_pipeline(&list, &mut sub, &child_params).await
                && sub.resolve_external_command(&word.value).is_some()
            {
                child_params.coprocess = true;
                Some(start_pipeline(pipeline, title.clone(), shell, &mut sub, &child_params).await?)
            } else {
                None
            }
        } else {
            None
        };
        #[cfg(not(target_os = "macos"))]
        let direct: Option<&jobs::Job> = None;
        let job = match direct {
            Some(job) => job,
            None => spawn_async_ao_list_in_task(list, title, shell, child_params, false),
        };
        let pid = job.last_pid();
        shell.jobs_mut().last_background_pid = pid;

        // Allocate new fds in the (parent) shell for the read end of the coprocess's stdout
        // and the write end of the coprocess's stdin. The coprocess has started already: with its own writer
        // it would never see the end of its input.
        let stdout_fd = shell.open_files_mut().add(stdout_reader.into())?;
        let stdin_fd = shell.open_files_mut().add(stdin_writer.into())?;

        // Fill out the fd variable.
        let arr_value = ShellValue::from(vec![stdout_fd.to_string(), stdin_fd.to_string()]);
        shell
            .env_mut()
            .set_global(name.clone(), ShellVariable::new(arr_value))?;

        // Set the process ID of the coprocess in a separate variable with the _PID suffix.
        let pid_name = format!("{name}_PID");
        let pid = pid.map(|pid| pid.to_string()).unwrap_or_default();
        shell
            .env_mut()
            .set_global(pid_name, ShellVariable::new(pid))?;

        Ok(ExecutionResult::success())
    }
}

/// JBash: as in Bash a loop whose variable has no valid name fails, and the script goes on.
pub(crate) fn check_loop_name(
    name: &str,
    shell: &mut Shell<impl extensions::ShellExtensions>,
    params: &ExecutionParameters,
) -> Option<ExecutionResult> {
    if valid_variable_name(name) {
        return None;
    }
    let _ = writeln!(
        params.stderr(shell),
        "error: `{name}': not a valid identifier"
    );
    shell.set_last_exit_status(1);
    Some(ExecutionResult::general_error())
}

/// Returns the words of a `for` or `select`, which are the positional parameters without `in`.
pub(crate) async fn loop_values(
    each: &ast::ForClauseCommand,
    shell: &mut Shell<impl extensions::ShellExtensions>,
    params: &ExecutionParameters,
) -> Result<Vec<String>, error::Error> {
    match &each.values {
        Some(values) => expand_words(shell, params, values).await,
        None => Ok(shell.current_shell_args().to_vec()),
    }
}

/// Sets the variable of a `for` or `select`. Returns the result of the loop if that ends it.
pub(crate) async fn set_loop_variable(
    name: &str,
    value: String,
    shell: &mut Shell<impl extensions::ShellExtensions>,
    params: &ExecutionParameters,
) -> Result<Option<ExecutionResult>, error::Error> {
    let lookup = EnvironmentLookup::Anywhere;
    let value = arithmetic::integer_value(shell, params, name, lookup, value).await?;
    let updated = shell.env_mut().update_or_add(
        name,
        ShellValueLiteral::Scalar(value),
        |_| Ok(()),
        lookup,
        EnvironmentScope::Global,
    );
    let Err(err) = updated else {
        return Ok(None);
    };
    if !err.is_readonly() {
        return Err(err);
    }
    let _ = shell.display_error(&mut params.stderr(shell), &err);
    Ok(Some(err.into_result(shell)))
}

#[async_trait::async_trait]
impl Execute for ast::ForClauseCommand {
    async fn execute(
        &self,
        shell: &mut Shell<impl extensions::ShellExtensions>,
        params: &ExecutionParameters,
    ) -> Result<ExecutionResult, error::Error> {
        let mut result = ExecutionResult::success();

        if let Some(failed) = check_loop_name(&self.variable_name, shell, params) {
            return Ok(failed);
        }
        let expanded_values = loop_values(self, shell, params).await?;

        let code = hot::Loop {
            until: false,
            test: hot::Test::Next(&self.variable_name),
            body: &self.body.list,
        };
        let mut attempt = hot::Attempt::default();
        let mut round = 0;
        while let Some(value) = expanded_values.get(round) {
            let value = value.clone();
            round += 1;
            if traces(shell) {
                shell.set_current_cmd(self);
                let mut head = String::new();
                let _ = self.write_head("for", &mut head);
                match Box::pin(commands::before_part(shell, params, head)).await {
                    Some(ended) => match after_handler(ended) {
                        ControlFlow::Break(ended) => {
                            result = ended;
                            break;
                        }
                        ControlFlow::Continue(()) => continue,
                    },
                    None => {}
                }
            }
            if shell.options().print_commands_and_arguments {
                let mut head = String::new();
                let _ = self.write_head("for", &mut head);
                shell.trace_command(params, head).await;
            }

            // Update the variable.
            if shell.env().nameref(&self.variable_name).is_some() {
                // As in Bash the reference itself gets the name of one variable after the other.
                let lookup = EnvironmentLookup::Anywhere;
                let name = self.variable_name.as_str();
                if let Some(var) = shell.env_mut().get_mut_using_policy(name, lookup) {
                    var.assign(ShellValueLiteral::Scalar(value), false)?;
                }
            } else if let Some(failed) =
                set_loop_variable(&self.variable_name, value, shell, params).await?
            {
                result = failed;
                break;
            }

            result = run_list(&self.body.list, shell, params).await?;
            if result.is_return_or_exit() {
                break;
            }

            let is_break = result.is_break();

            result.next_control_flow = result.next_control_flow.try_decrement_loop_levels();

            if is_break || result.is_continue() {
                break;
            }
            let rest = &expanded_values[round..];
            match attempt.run(shell, params, &code, rest) {
                Ok(0) => {}
                Ok(done) => {
                    round += done;
                    crate::sys::tasks::let_others_run().await;
                }
                Err(ended) => {
                    result = ended;
                    break;
                }
            }
        }

        shell.set_last_exit_status(result.exit_code.into());
        Ok(result)
    }
}

// Only borrow the subject while selection cannot mutate it. Fall through to
// the general expander before evaluating a dynamic pattern or a continuing arm.
fn simple_case(
    clause: &ast::CaseClauseCommand,
    shell: &Shell<impl extensions::ShellExtensions>,
) -> Option<usize> {
    if shell.options().case_insensitive_conditionals {
        return None;
    }
    let value = expansion::scalar_parameter(shell, &clause.value.value)?;
    for (index, case) in clause.cases.iter().enumerate() {
        for pattern in &case.patterns {
            if expansion::simple_pattern(shell, value, &pattern.value)? {
                return matches!(case.post_action, ast::CaseItemPostAction::ExitCase)
                    .then_some(index);
            }
        }
    }
    Some(clause.cases.len())
}

#[async_trait::async_trait]
impl Execute for ast::CaseClauseCommand {
    async fn execute(
        &self,
        shell: &mut Shell<impl extensions::ShellExtensions>,
        params: &ExecutionParameters,
    ) -> Result<ExecutionResult, error::Error> {
        // N.B. One would think it makes sense to trace the expanded value being switched
        // on, but that's not it.
        if shell.options().print_commands_and_arguments {
            shell
                .trace_command(params, std::format!("case {} in", self.value))
                .await;
        }

        if traces(shell) {
            let head = std::format!("case {} in ", self.value);
            if let Some(ended) = Box::pin(commands::before_part(shell, params, head)).await {
                return Ok(ended);
            }
        }

        if let Some(index) = simple_case(self, shell) {
            let result =
                if let Some(body) = self.cases.get(index).and_then(|case| case.cmd.as_ref()) {
                    run_list(body, shell, params).await?
                } else {
                    ExecutionResult::success()
                };
            shell.set_last_exit_status(result.exit_code.into());
            return Ok(result);
        }

        let expanded_value = expansion::basic_expand_word(shell, params, &self.value).await?;
        let mut result: ExecutionResult = ExecutionResult::success();
        let mut force_execute_next_case = false;

        for case in &self.cases {
            if force_execute_next_case {
                force_execute_next_case = false;
            } else {
                let mut matches = false;
                for pattern in &case.patterns {
                    let expanded_pattern = expansion::basic_expand_pattern(shell, params, pattern)
                        .await?
                        .set_extended_globbing(shell.options().extended_globbing)
                        .set_case_insensitive(shell.options().case_insensitive_conditionals);

                    if expanded_pattern.exactly_matches(expanded_value.as_str())? {
                        matches = true;
                        break;
                    }
                }

                if !matches {
                    continue;
                }
            }

            result = if let Some(case_cmd) = &case.cmd {
                run_list(case_cmd, shell, params).await?
            } else {
                ExecutionResult::success()
            };

            // Check for early return (return/exit) or loop control flow (break/continue)
            if !result.is_normal_flow() {
                break;
            }

            match case.post_action {
                ast::CaseItemPostAction::ExitCase => break,
                ast::CaseItemPostAction::UnconditionallyExecuteNextCaseItem => {
                    force_execute_next_case = true;
                }
                ast::CaseItemPostAction::ContinueEvaluatingCases => (),
            }
        }

        shell.set_last_exit_status(result.exit_code.into());

        Ok(result)
    }
}

#[async_trait::async_trait]
impl Execute for ast::IfClauseCommand {
    async fn execute(
        &self,
        shell: &mut Shell<impl extensions::ShellExtensions>,
        params: &ExecutionParameters,
    ) -> Result<ExecutionResult, error::Error> {
        // Execute condition with errexit suppressed
        let mut condition_params = params.clone();
        condition_params.suppress_errexit = true;
        let condition = run_list(&self.condition, shell, &condition_params).await?;

        // Check if the condition itself resulted in non-normal control flow.
        if !condition.is_normal_flow() {
            return Ok(condition);
        }

        if condition.is_success() {
            return run_list(&self.then, shell, params).await;
        }

        if let Some(elses) = &self.elses {
            for else_clause in elses {
                match &else_clause.condition {
                    Some(else_condition) => {
                        let else_condition_result =
                            run_list(else_condition, shell, &condition_params).await?;

                        // Check if the elif condition caused non-normal control flow.
                        if !else_condition_result.is_normal_flow() {
                            return Ok(else_condition_result);
                        }

                        if else_condition_result.is_success() {
                            return run_list(&else_clause.body, shell, params).await;
                        }
                    }
                    None => {
                        return run_list(&else_clause.body, shell, params).await;
                    }
                }
            }
        }

        // If we got down here, then no branch was taken; we make sure to
        // reset the last exit status to success and then return success.
        let result = ExecutionResult::success();
        shell.set_last_exit_status(result.exit_code.into());

        Ok(result)
    }
}

#[async_trait::async_trait]
impl Execute for (WhileOrUntil, &ast::WhileOrUntilClauseCommand) {
    async fn execute(
        &self,
        shell: &mut Shell<impl extensions::ShellExtensions>,
        params: &ExecutionParameters,
    ) -> Result<ExecutionResult, error::Error> {
        let is_while = match self.0 {
            WhileOrUntil::While => true,
            WhileOrUntil::Until => false,
        };
        let test_condition = &self.1.0;
        let body = &self.1.1;

        let mut result = ExecutionResult::success();

        // Execute loop condition with errexit suppressed
        let mut condition_params = params.clone();
        condition_params.suppress_errexit = true;

        let code = hot::Loop {
            until: !is_while,
            test: hot::Test::List(test_condition),
            body: &body.list,
        };
        let mut attempt = hot::Attempt::default();
        loop {
            let condition_result = run_list(test_condition, shell, &condition_params).await?;

            // Update status for condition
            shell.set_last_exit_status(condition_result.exit_code.into());

            if !condition_result.is_normal_flow() {
                result = condition_result;

                // If the condition has break/continue, the while/until loop itself
                // consumes one level. We need to decrement the level before returning.
                result.next_control_flow = result.next_control_flow.try_decrement_loop_levels();
                break;
            }

            if condition_result.is_success() != is_while {
                break;
            }

            result = run_list(&body.list, shell, params).await?;
            if result.is_return_or_exit() {
                break;
            }

            let is_break = result.is_break();

            result.next_control_flow = result.next_control_flow.try_decrement_loop_levels();

            if is_break || result.is_continue() {
                break;
            }
            if let Err(ended) = attempt.run(shell, params, &code, &[]) {
                result = ended;
                break;
            }
            crate::sys::tasks::let_others_run().await;
        }

        shell.set_last_exit_status(result.exit_code.into());
        Ok(result)
    }
}

#[async_trait::async_trait]
impl Execute for ast::ArithmeticCommand {
    async fn execute(
        &self,
        shell: &mut Shell<impl extensions::ShellExtensions>,
        params: &ExecutionParameters,
    ) -> Result<ExecutionResult, error::Error> {
        if traces(shell)
            && let Some(ended) =
                Box::pin(commands::before_part(shell, params, self.to_string())).await
        {
            return Ok(ended);
        }
        let value = arithmetic::eval_command(shell, params, &self.expr).await?;
        let result = if value.is_some_and(|value| value != 0) {
            ExecutionResult::success()
        } else {
            ExecutionResult::general_error()
        };

        shell.set_last_exit_status(result.exit_code.into());

        Ok(result)
    }
}

/// JBash: what a `DEBUG` handler for a part of a loop does to it. As in Bash its `break` and
/// `continue` mean this loop.
fn after_handler(mut ended: ExecutionResult) -> ControlFlow<ExecutionResult> {
    let is_break = ended.is_break();
    if !ended.is_return_or_exit() {
        ended.next_control_flow = ended.next_control_flow.try_decrement_loop_levels();
    }
    if is_break || !ended.is_normal_flow() {
        ControlFlow::Break(ended)
    } else {
        ControlFlow::Continue(())
    }
}

/// JBash: runs the `DEBUG` handler for a part of `for ((…))`. As in Bash a part that isn't there
/// is 1.
trait TracePart {
    async fn trace(
        &self,
        part: Option<&ast::UnexpandedArithmeticExpr>,
        shell: &mut Shell<impl extensions::ShellExtensions>,
        params: &ExecutionParameters,
    ) -> Option<ExecutionResult>;
}

impl TracePart for ast::ArithmeticForClauseCommand {
    async fn trace(
        &self,
        part: Option<&ast::UnexpandedArithmeticExpr>,
        shell: &mut Shell<impl extensions::ShellExtensions>,
        params: &ExecutionParameters,
    ) -> Option<ExecutionResult> {
        if !traces(shell) {
            return None;
        }
        shell.set_current_cmd(self);
        let text = part.map_or("", |part| part.value.as_str());
        let text = std::format!("(({}))", if text.is_empty() { "1" } else { text });
        let ended = Box::pin(commands::before_part(shell, params, text)).await;
        // As in Bash 5.3 a `continue` does nothing there.
        ended.filter(|ended| !ended.is_continue())
    }
}

#[async_trait::async_trait]
impl Execute for ast::ArithmeticForClauseCommand {
    async fn execute(
        &self,
        shell: &mut Shell<impl extensions::ShellExtensions>,
        params: &ExecutionParameters,
    ) -> Result<ExecutionResult, error::Error> {
        let mut result = ExecutionResult::success();
        if let Some(ended) = self.trace(self.initializer.as_ref(), shell, params).await
            && let ControlFlow::Break(ended) = after_handler(ended)
        {
            shell.set_last_exit_status(ended.exit_code.into());
            return Ok(ended);
        }
        if let Some(initializer) = &self.initializer
            && arithmetic::eval_command(shell, params, initializer)
                .await?
                .is_none()
        {
            return Ok(ExecutionResult::general_error());
        }

        let code = hot::Loop {
            until: false,
            test: hot::Test::Arithmetic(
                self.updater.as_ref().map(|part| part.value.as_str()),
                self.condition.as_ref().map(|part| part.value.as_str()),
            ),
            body: &self.body.list,
        };
        let mut attempt = hot::Attempt::default();
        loop {
            if let Some(ended) = self.trace(self.condition.as_ref(), shell, params).await {
                // Without its condition the loop ends, as in Bash.
                if let ControlFlow::Break(ended) = after_handler(ended) {
                    result = ended;
                }
                break;
            }
            if let Some(condition) = &self.condition {
                // An empty condition (e.g., `for (( ; ; ))`) means "always true".
                if !condition.value.is_empty() {
                    match arithmetic::eval_command(shell, params, condition).await? {
                        Some(0) => break,
                        Some(_) => (),
                        None => {
                            result = ExecutionResult::general_error();
                            break;
                        }
                    }
                }
            }

            result = run_list(&self.body.list, shell, params).await?;
            if result.is_return_or_exit() {
                break;
            }

            let is_break = result.is_break();

            result.next_control_flow = result.next_control_flow.try_decrement_loop_levels();

            if is_break || result.is_continue() {
                break;
            }

            if let Err(ended) = attempt.run(shell, params, &code, &[]) {
                result = ended;
                break;
            }
            crate::sys::tasks::let_others_run().await;
            if let Some(ended) = self.trace(self.updater.as_ref(), shell, params).await {
                match after_handler(ended) {
                    ControlFlow::Continue(()) => continue,
                    ControlFlow::Break(ended) => {
                        result = ended;
                        break;
                    }
                }
            }
            if let Some(updater) = &self.updater
                && arithmetic::eval_command(shell, params, updater)
                    .await?
                    .is_none()
            {
                result = ExecutionResult::general_error();
                break;
            }
        }

        shell.set_last_exit_status(result.exit_code.into());
        Ok(result)
    }
}

#[async_trait::async_trait]
impl Execute for ast::FunctionDefinition {
    async fn execute(
        &self,
        shell: &mut Shell<impl extensions::ShellExtensions>,
        _params: &ExecutionParameters,
    ) -> Result<ExecutionResult, error::Error> {
        let func_name = self.fname.value.clone();

        // In POSIX mode, function names can't shadow special builtins.
        if shell.options().posix_mode
            && shell
                .builtins()
                .get(&func_name)
                .is_some_and(|r| r.is_special())
        {
            return Err(
                error::Error::from(error::ErrorKind::FunctionNameShadowsSpecialBuiltin {
                    name: func_name,
                })
                .into_fatal(),
            );
        }

        // The function definition's source context should be the same as the current frame
        // so we directly pass that through.
        let source_info = shell
            .call_stack()
            .current_frame()
            .map_or_else(crate::SourceInfo::default, |frame| {
                frame.adjusted_source_info()
            });
        shell.define_func(func_name, self.clone(), &source_info);

        let result = ExecutionResult::success();
        shell.set_last_exit_status(result.exit_code.into());

        Ok(result)
    }
}

#[async_trait::async_trait]
#[allow(clippy::too_many_lines)]
impl<SE: extensions::ShellExtensions> ExecuteInPipeline<SE> for ast::SimpleCommand {
    async fn execute_in_pipeline(
        &self,
        mut context: PipelineExecutionContext<'_, SE>,
        mut params: ExecutionParameters,
    ) -> Result<ExecutionSpawnResult, error::Error> {
        if let Some(ended) = commands::on_preexecute(&mut context.shell, self, &params).await {
            return Ok(ended.into());
        }

        let prefix_iter = self.prefix.as_ref().map(|s| s.0.iter()).unwrap_or_default();
        let suffix_iter = self.suffix.as_ref().map(|s| s.0.iter()).unwrap_or_default();
        let mut assignments = vec![];
        let mut args: Vec<CommandArg> =
            Vec::with_capacity(self.word_or_name.iter().len() + suffix_iter.len());
        let mut command_takes_assignments = false;

        // Capture the status change count before expansion, so we can detect
        // if expansion (e.g., command substitution) set an exit status.
        let status_change_count_before_expansion = context.shell.last_exit_status_change_count();

        // In the ordinary case the command name is already its final word.
        // Avoid cloning the AST and re-expanding the literal. Aliases and
        // prefix redirections or assignments follow the original order below.
        let cmd_name_items = match self.word_or_name.as_ref() {
            Some(word)
                if self.prefix.is_none()
                    && !context.shell.options().expand_aliases
                    && (word.value == "[" || crate::literal::literal(word.value.as_bytes())) =>
            {
                args.push(CommandArg::String(word.value.clone()));
                command_takes_assignments =
                    context.shell.builtins().get(&word.value).is_some_and(|r| {
                        r.is_enabled() && r.declaration_role() == builtins::DeclarationRole::Utility
                    });
                None
            }
            other => other.cloned().map(CommandPrefixOrSuffixItem::Word),
        };

        for item in prefix_iter.chain(cmd_name_items.iter()).chain(suffix_iter) {
            match item {
                CommandPrefixOrSuffixItem::IoRedirect(redirect) => {
                    if let Err(e) = setup_redirect(&mut context.shell, &mut params, redirect).await
                    {
                        if let Some(ended) = e.from_handler() {
                            return Ok(ended.into());
                        }
                        // JBash: as in Bash a program opens its files itself, and only it fails.
                        let shell = &context.shell;
                        let name = match args.first() {
                            Some(CommandArg::String(name)) => Some(name),
                            _ => self.word_or_name.as_ref().map(|name| &name.value),
                        };
                        let in_script = matches!(shell, commands::ShellForCommand::ParentShell(_))
                            && name.is_none_or(|name| {
                                shell.builtins().get(name).is_some()
                                    || shell.funcs().get(name).is_some()
                            });
                        if in_script && e.ends_script() {
                            return Err(e);
                        }
                        writeln!(params.stderr(shell), "error: {e}")?;
                        return Ok(e.status_of_files(shell).into());
                    }
                }
                CommandPrefixOrSuffixItem::ProcessSubstitution(kind, subshell_command) => {
                    let substitution_file = setup_process_substitution(
                        &context.shell,
                        &params,
                        kind,
                        subshell_command,
                    )?;
                    // JBash: as in Bash the highest free number below 64, or one above. The program
                    // gets the files of the shell and those of its caller, too.
                    let installed_fd_num = (4..64)
                        .rev()
                        .chain(64..)
                        .find(|fd| match params.fd_entry(&context.shell, *fd) {
                            openfiles::OpenFileEntry::Open(_) => false,
                            openfiles::OpenFileEntry::NotPresent => true,
                            openfiles::OpenFileEntry::NotSpecified => !openfiles::is_inherited(*fd),
                        })
                        .ok_or(error::ErrorKind::InvalidRedirection)?;

                    params
                        .open_files
                        .set_fd(installed_fd_num, substitution_file);

                    args.push(CommandArg::String(std::format!(
                        "/dev/fd/{installed_fd_num}"
                    )));
                }
                CommandPrefixOrSuffixItem::AssignmentWord(assignment, word) => {
                    if args.is_empty() {
                        // If we haven't yet seen any arguments, then this must be a proper
                        // scoped assignment. Add it to the list we're accumulating.
                        assignments.push(assignment);
                    } else {
                        if command_takes_assignments {
                            // This looks like an assignment, and the command being invoked is a
                            // well-known builtin that takes arguments that need to function like
                            // assignments (but which are processed by the builtin).
                            let expanded =
                                expand_assignment(&mut context.shell, &params, assignment).await?;
                            args.push(CommandArg::Assignment(expanded));
                        } else {
                            // This *looks* like an assignment, but it's really a string we should
                            // fully treat as a regular looking
                            // argument.
                            expansion::append_word(
                                &mut context.shell,
                                &params,
                                &word.value,
                                &mut args,
                            )
                            .await?;
                        }
                    }
                }
                CommandPrefixOrSuffixItem::Word(arg) => {
                    let first = args.is_empty();
                    expansion::append_word(&mut context.shell, &params, &arg.value, &mut args)
                        .await?;
                    if first && let Some(CommandArg::String(name)) = args.first() {
                        // Expand the alias only after the first nonempty field list.
                        if context.shell.options().expand_aliases
                            && let Some(alias) = context.shell.aliases().get(name.as_str())
                        {
                            let words = tokenize_alias_body(&context.shell, alias);
                            let expanded = expand_words(&mut context.shell, &params, words).await?;
                            args.splice(..1, expanded.into_iter().map(CommandArg::String));
                        }

                        // The alias may have changed or removed the command name.
                        if let Some(CommandArg::String(name)) = args.first() {
                            command_takes_assignments = context
                                .shell
                                .builtins()
                                .get(name.as_str())
                                .is_some_and(|r| {
                                    r.is_enabled()
                                        && r.declaration_role()
                                            == builtins::DeclarationRole::Utility
                                });
                        }
                    }
                }
            }
        }

        // If we have a command, then execute it.
        if let Some(CommandArg::String(cmd_name)) = args.first() {
            let cmd_name = cmd_name.clone();
            let mut stderr = params.stderr(&context.shell);

            let (owned_shell, parent_shell) = match context.shell {
                commands::ShellForCommand::ParentShell(shell) => (None, shell),
                commands::ShellForCommand::OwnedShell { target, parent } => (Some(target), parent),
            };
            let in_owned_shell = owned_shell.is_some();

            let shell = if let Some(owned_shell) = owned_shell {
                commands::ShellForCommand::OwnedShell {
                    target: owned_shell,
                    parent: parent_shell,
                }
            } else {
                commands::ShellForCommand::ParentShell(parent_shell)
            };

            let context = PipelineExecutionContext {
                shell,
                process_group_id: context.process_group_id,
            };

            match execute_command(context, params, cmd_name, &assignments, args).await {
                Ok(result) => Ok(result),
                // In a shell of its own, as an expansion error in a prefix
                // assignment is, an error ends the stage alone.
                Err(err) if in_owned_shell => {
                    Ok(parent_shell.end_subshell(Err(err), || Some(stderr)).into())
                }
                Err(err) if err.unwinds() => Err(err),
                Err(err) => {
                    let _ = parent_shell.display_error(&mut stderr, &err);

                    let result = err.into_result(parent_shell);
                    Ok(result.into())
                }
            }
        } else {
            // No command to run; assignments must be applied to this shell.
            for assignment in assignments {
                // Apply the assignment. Don't mark as fatal - let errors be handled
                // at the program level so multiple complete_commands can execute independently.
                apply_assignment(
                    assignment,
                    &mut context.shell,
                    &params,
                    false,
                    None,
                    EnvironmentScope::Global,
                )
                .await?;
            }

            // Assignment-only statements clear $_ (set to empty string).
            // This matches bash behavior where assignments don't have a "last
            // argument".
            context.shell.update_last_arg_variable(None);

            // We need to set the last exit status to indicate assignment success,
            // but only if there was no status set during expansion. We use the
            // status count captured before expansion to detect if command
            // substitution (or other expansion) set an exit status.
            if status_change_count_before_expansion == context.shell.last_exit_status_change_count()
            {
                context.shell.set_last_exit_status(0);
            }

            // Return the last exit status we have; in some cases, an expansion
            // might result in a non-zero exit status stored in the shell.
            Ok(ExecutionResult::new(context.shell.last_exit_status()).into())
        }
    }
}

async fn execute_command(
    context: PipelineExecutionContext<'_, impl extensions::ShellExtensions>,
    params: ExecutionParameters,
    cmd_name: String,
    assignments: &[&ast::Assignment],
    args: Vec<CommandArg>,
) -> Result<ExecutionSpawnResult, error::Error> {
    // Run the command in a new ephemeral environment scope, for its variable assignments.
    let mut scoped;
    let mut shell = match context.shell {
        commands::ShellForCommand::ParentShell(shell) => {
            // The scope is left however the command ends, even if it's cancelled.
            scoped = shell.enter_scope(EnvironmentScope::Command);
            commands::ShellForCommand::ParentShell(&mut scoped)
        }
        commands::ShellForCommand::OwnedShell { mut target, parent } => {
            // The command's shell is discarded after it runs, scope and all.
            target.env_mut().push_scope(EnvironmentScope::Command);
            commands::ShellForCommand::OwnedShell { target, parent }
        }
    };

    for assignment in assignments {
        // Ensure it's tagged as exported and created in the command scope.
        apply_assignment(
            assignment,
            &mut shell,
            &params,
            true,
            Some(EnvironmentScope::Command),
            EnvironmentScope::Command,
        )
        .await
        .map_err(|err| {
            if err.is_arithmetic() {
                commands::leave_function(&shell, &params, err)
            } else {
                err
            }
        })?;
    }

    if shell.options().print_commands_and_arguments {
        shell
            .trace_command(
                &params,
                args.iter().map(|arg| arg.quote_for_tracing()).join(" "),
            )
            .await;
    }

    // Construct the command struct.
    let mut cmd = commands::SimpleCommand::new(shell, params, cmd_name, args);
    cmd.process_group_id = context.process_group_id;

    // Execute
    // TODO(jobs): do we need to move self back to foreground on error here?
    cmd.execute().await
}

/// Tokenizes the body of an alias into the unexpanded words that should replace the aliased command
/// name.
///
/// This only handles alias bodies that amount to a simple sequence of words; bodies containing
/// operators (pipes, redirections, `&&`, ...) and recursive expansion of chained aliases require
/// alias substitution to happen in the tokenizer instead (see issue #57).
fn tokenize_alias_body(
    shell: &Shell<impl extensions::ShellExtensions>,
    alias_value: &str,
) -> Vec<String> {
    // Tokenize the body the same way the shell would tokenize any other input it's given.
    let options = shell.parser_options().tokenizer_options();

    // If we can't tokenize the body, fall back to naively splitting it on whitespace.
    brush_parser::tokenize_str_with_options(alias_value, &options).map_or_else(
        |_| {
            alias_value
                .split_ascii_whitespace()
                .map(str::to_owned)
                .collect()
        },
        |tokens| tokens.iter().map(|t| t.to_str().to_owned()).collect(),
    )
}

/// Expands the given words, with splitting enabled, yielding the fields they expand to.
async fn expand_words(
    shell: &mut Shell<impl extensions::ShellExtensions>,
    params: &ExecutionParameters,
    words: impl IntoIterator<Item = impl AsRef<str>>,
) -> Result<Vec<String>, error::Error> {
    // N.B. Expansion needs `&mut shell`, so the words have to be expanded in sequence.
    let mut fields = vec![];
    for word in words {
        expansion::append_word(shell, params, word.as_ref(), &mut fields).await?;
    }
    Ok(fields)
}

async fn expand_assignment(
    shell: &mut Shell<impl extensions::ShellExtensions>,
    params: &ExecutionParameters,
    assignment: &ast::Assignment,
) -> Result<ast::Assignment, error::Error> {
    let value = expand_assignment_value(shell, params, &assignment.value).await?;
    Ok(ast::Assignment {
        name: basic_expand_assignment_name(shell, params, &assignment.name).await?,
        value,
        append: assignment.append,
        loc: assignment.loc.clone(),
    })
}

async fn basic_expand_assignment_name(
    shell: &mut Shell<impl extensions::ShellExtensions>,
    params: &ExecutionParameters,
    name: &ast::AssignmentName,
) -> Result<ast::AssignmentName, error::Error> {
    match name {
        ast::AssignmentName::VariableName(name) => {
            let expanded = expansion::basic_expand_word(shell, params, name).await?;
            Ok(ast::AssignmentName::VariableName(expanded))
        }
        ast::AssignmentName::ArrayElementName(name, index) => {
            let expanded_name = expansion::basic_expand_word(shell, params, name).await?;
            let expanded_index = expansion::basic_expand_word(shell, params, index).await?;
            Ok(ast::AssignmentName::ArrayElementName(
                expanded_name,
                expanded_index,
            ))
        }
    }
}

async fn expand_assignment_value(
    shell: &mut Shell<impl extensions::ShellExtensions>,
    params: &ExecutionParameters,
    value: &ast::AssignmentValue,
) -> Result<ast::AssignmentValue, error::Error> {
    let expanded = match value {
        ast::AssignmentValue::Scalar(s) => {
            let expanded_word = expansion::basic_expand_assignment_word(shell, params, s).await?;
            ast::AssignmentValue::Scalar(ast::Word::from(expanded_word))
        }
        ast::AssignmentValue::Array(arr) => {
            let mut expanded_values = vec![];
            for (key, value) in arr {
                if let Some(k) = key {
                    let expanded_key = expansion::basic_expand_assignment_word(shell, params, k)
                        .await?
                        .into();
                    let expanded_value =
                        expansion::basic_expand_assignment_word(shell, params, value)
                            .await?
                            .into();
                    expanded_values.push((Some(expanded_key), expanded_value));
                } else {
                    // Array elements are treated as regular words, not assignments
                    let split_expanded_value =
                        expansion::full_expand_and_split_word(shell, params, value).await?;
                    for expanded_value in split_expanded_value {
                        expanded_values.push((None, expanded_value.into()));
                    }
                }
            }

            ast::AssignmentValue::Array(expanded_values)
        }
    };

    Ok(expanded)
}

/// Returns whether subscripts of a variable are numbers, also if it is no array yet.
pub(crate) fn is_indexed(
    shell: &Shell<impl extensions::ShellExtensions>,
    name: &str,
    lookup: EnvironmentLookup,
) -> bool {
    shell
        .env()
        .find(name, lookup)
        .is_none_or(|variable| {
            !matches!(
                variable.value(),
                ShellValue::AssociativeArray(_)
                    | ShellValue::Unset(ShellValueUnsetType::AssociativeArray)
            )
        })
}

/// JBash: evaluates the subscript of an element, as in `a=([i + 1]=x)`.
pub(crate) async fn eval_key(
    shell: &mut Shell<impl extensions::ShellExtensions>,
    params: &ExecutionParameters,
    key: &mut String,
) -> Result<(), error::Error> {
    // `010` is 8.
    if key.parse::<i64>().is_err() || key.len() > 1 && key.starts_with('0') {
        *key = arithmetic::eval_subscript(shell, params, key)
            .await?
            .to_string();
    }
    Ok(())
}

#[expect(clippy::too_many_lines)]
async fn apply_assignment(
    assignment: &ast::Assignment,
    shell: &mut Shell<impl extensions::ShellExtensions>,
    params: &ExecutionParameters,
    mut export: bool,
    required_scope: Option<EnvironmentScope>,
    creation_scope: EnvironmentScope,
) -> Result<(), error::Error> {
    // JBash: `declare -n r=a[1]` makes `r` an element.
    if required_scope.is_none()
        && let ast::AssignmentName::VariableName(name) = &assignment.name
        && let Some(element) = shell.env().nameref_element(name)
        && let Some((name, index)) = arithmetic::split_element(element)
    {
        let assignment = ast::Assignment {
            name: ast::AssignmentName::ArrayElementName(name.to_owned(), index.to_owned()),
            ..assignment.clone()
        };
        let assigned = apply_assignment(
            &assignment,
            shell,
            params,
            export,
            required_scope,
            creation_scope,
        );
        return Box::pin(assigned).await;
    }

    // Figure out if we are trying to assign to a variable or assign to an element of an existing
    // array.
    let mut array_index;
    let variable_name = match &assignment.name {
        ast::AssignmentName::VariableName(name) => {
            array_index = None;
            name
        }
        ast::AssignmentName::ArrayElementName(name, index) => {
            let expanded = expansion::basic_expand_word(shell, params, index).await?;
            array_index = Some(expanded);
            name
        }
    };

    // Keep command-local assignments and tracing on the full expansion path.
    let mut append = assignment.append;
    let mut new_value = match &assignment.value {
        ast::AssignmentValue::Scalar(unexpanded_value) => {
            let value = if !append
                && array_index.is_none()
                && required_scope.is_none()
                && !shell.options().print_commands_and_arguments
                && let Some(suffix) =
                    expansion::append_suffix(shell, variable_name, &unexpanded_value.value)
            {
                append = true;
                suffix
            } else {
                expansion::basic_expand_assignment_word(shell, params, unexpanded_value).await?
            };
            ShellValueLiteral::Scalar(value)
        }
        ast::AssignmentValue::Array(unexpanded_values) => {
            let mut elements = vec![];
            for (unexpanded_key, unexpanded_value) in unexpanded_values {
                let key = match unexpanded_key {
                    Some(unexpanded_key) => Some(
                        expansion::basic_expand_assignment_word(shell, params, unexpanded_key)
                            .await?,
                    ),
                    None => None,
                };

                if key.is_some() {
                    let value =
                        expansion::basic_expand_assignment_word(shell, params, unexpanded_value)
                            .await?;
                    elements.push((key, value));
                } else {
                    // Array elements are treated as regular words, not assignments
                    let values =
                        expansion::full_expand_and_split_word(shell, params, unexpanded_value)
                            .await?;
                    for value in values {
                        elements.push((None, value));
                    }
                }
            }
            ShellValueLiteral::Array(ArrayLiteral(elements))
        }
    };

    if shell.options().print_commands_and_arguments {
        let op = if assignment.append { "+=" } else { "=" };
        shell
            .trace_command(params, std::format!("{}{op}{new_value}", assignment.name))
            .await;
    }

    // See if we need to eval an array index.
    if let Some(idx) = &array_index {
        // An array subscript is arithmetically evaluated unless the target is an
        // associative array (in which case the subscript is used as a literal key).
        // A scalar or unset/untyped variable becomes an indexed array, so its
        // subscript still needs to be evaluated.
        if is_indexed(shell, variable_name, EnvironmentLookup::Anywhere) {
            array_index = Some(
                arithmetic::eval_subscript(shell, params, idx.as_str())
                    .await?
                    .to_string(),
            );
            // There is no last element to count from.
            if let Some(idx) = array_index.as_ref().filter(|idx| idx.starts_with('-'))
                && !shell.env().is_set(variable_name)
            {
                return Err(error::ErrorKind::ArrayIndexOutOfRange(idx.clone()).into());
            }
        }
    }

    if let ShellValueLiteral::Array(ArrayLiteral(elements)) = &mut new_value
        && is_indexed(shell, variable_name, EnvironmentLookup::Anywhere)
    {
        for key in elements.iter_mut().filter_map(|(key, _)| key.as_mut()) {
            eval_key(shell, params, key).await?;
        }
    }

    // Read option before taking mutable borrow on env.
    let export_variables_on_modification = shell.options().export_variables_on_modification;

    // Like bash, a variable for one command can't override a readonly one: report that and
    // skip this assignment. The command still runs.
    if required_scope.is_some()
        && shell
            .env()
            .get(variable_name.as_str())
            .is_some_and(|(_, var)| var.is_readonly())
    {
        let err = error::Error::from(error::ErrorKind::ReadonlyVariable);
        if shell.options().exit_on_nonzero_command_exit {
            return Err(err);
        }
        let _ = shell.display_error(&mut params.stderr(shell), &err);
        return Ok(());
    }

    // See if we can find an existing value associated with the variable. A variable for one
    // command (e.g. `FOO=1 cmd`) can only be one already set for that same command, in its
    // own scope -- not one set for a command it was called from.
    let lookup = required_scope.map_or(
        EnvironmentLookup::Anywhere,
        EnvironmentLookup::OnlyInCurrent,
    );
    let is_integer = shell
        .env()
        .find(variable_name.as_str(), lookup)
        .is_some_and(|var| var.is_treated_as_integer() && !var.is_readonly());
    if is_integer {
        match &mut new_value {
            ShellValueLiteral::Scalar(s) if append && array_index.is_none() => {
                let value = std::mem::take(s);
                *s = arithmetic::eval_appended(shell, params, variable_name, lookup, value).await?;
            }
            ShellValueLiteral::Scalar(s) => {
                *s = arithmetic::eval_integer(shell, params, std::mem::take(s)).await?;
            }
            ShellValueLiteral::Array(ArrayLiteral(elements)) => {
                for (_, s) in elements {
                    *s = arithmetic::eval_integer(shell, params, std::mem::take(s)).await?;
                }
            }
        }
    }
    let existing_value = shell.env_mut().find_mut(variable_name.as_str(), lookup);
    if let Some(existing_value) = existing_value {
        if let Some(array_index) = array_index {
            match new_value {
                ShellValueLiteral::Scalar(s) => {
                    existing_value.assign_at_index(array_index, s, assignment.append)?;
                }
                ShellValueLiteral::Array(_) => {
                    return Err(error::ErrorKind::AssigningListToArrayMember.into());
                }
            }
        } else {
            if !export
                && export_variables_on_modification
                && !matches!(new_value, ShellValueLiteral::Array(_))
            {
                export = true;
            }

            existing_value.assign(new_value, append)?;
        }

        if export {
            existing_value.export();
        }

        // That's it!
        return Ok(());
    }

    // If we fell down here, then we need to add it.
    let new_value = if let Some(array_index) = array_index {
        match new_value {
            ShellValueLiteral::Scalar(s) => {
                ShellValue::indexed_array_from_literals(ArrayLiteral(vec![(Some(array_index), s)]))?
            }
            ShellValueLiteral::Array(_) => {
                return Err(error::ErrorKind::AssigningListToArrayMember.into());
            }
        }
    } else {
        match new_value {
            ShellValueLiteral::Scalar(s) => {
                export = export || shell.options().export_variables_on_modification;

                // A new variable for a command (e.g. `FOO+=x cmd`) appends to the value the
                // variable has where it's visible, as that variable would (e.g. adding, for
                // an integer); the result is a plain string.
                let s = match shell.env().get(variable_name.as_str()) {
                    Some((_, visible)) if assignment.append => {
                        let mut appended = visible.clone();
                        appended.assign(ShellValueLiteral::Scalar(s), true)?;
                        appended.value().to_cow_str(shell).into_owned()
                    }
                    _ => s,
                };
                ShellValue::String(s)
            }
            ShellValueLiteral::Array(values) => ShellValue::indexed_array_from_literals(values)?,
        }
    };

    let mut new_var = ShellVariable::new(new_value);

    if export {
        new_var.export();
    }

    let name = shell.env().name_to_add(variable_name.clone(), lookup);
    shell.env_mut().add(name, new_var, creation_scope)
}

#[expect(clippy::too_many_lines)]
pub(crate) async fn setup_redirect(
    shell: &mut Shell<impl extensions::ShellExtensions>,
    params: &'_ mut ExecutionParameters,
    redirect: &ast::IoRedirect,
) -> Result<(), error::Error> {
    match redirect {
        ast::IoRedirect::OutputAndError(f, append) => {
            let mut expanded_fields =
                expansion::full_expand_and_split_word(shell, params, f).await?;
            if expanded_fields.len() != 1 {
                return Err(error::ErrorKind::InvalidRedirection.into());
            }

            let expanded_file_path = expanded_fields.remove(0);
            setup_redirect_output_and_error_to(shell, params, &expanded_file_path, *append).await?;
        }

        ast::IoRedirect::File(specified_fd_num, kind, target) => {
            match target {
                ast::IoFileRedirectTarget::Filename(f) => {
                    let mut options = std::fs::File::options();

                    let mut expanded_fields =
                        expansion::full_expand_and_split_word(shell, params, f).await?;

                    if expanded_fields.len() != 1 {
                        return Err(error::ErrorKind::InvalidRedirection.into());
                    }

                    let expanded_file_path = PathBuf::from(expanded_fields.remove(0));

                    let default_fd_if_unspecified = get_default_fd_for_redirect_kind(kind);
                    match kind {
                        ast::IoFileRedirectKind::Read => {
                            options.read(true);
                        }
                        ast::IoFileRedirectKind::Write => {
                            if shell
                                .options()
                                .disallow_overwriting_regular_files_via_output_redirection
                            {
                                // First check to see if the path points to an existing regular
                                // file.
                                if !shell.absolute_path(&expanded_file_path).is_file() {
                                    options.create(true);
                                } else {
                                    options.create_new(true);
                                }
                                options.write(true);
                            } else {
                                options.create(true);
                                options.write(true);
                                options.truncate(true);
                            }
                        }
                        ast::IoFileRedirectKind::Append => {
                            options.create(true);
                            options.append(true);
                        }
                        ast::IoFileRedirectKind::ReadAndWrite => {
                            options.create(true);
                            options.read(true);
                            options.write(true);
                        }
                        ast::IoFileRedirectKind::Clobber => {
                            options.create(true);
                            options.write(true);
                            options.truncate(true);
                        }
                        ast::IoFileRedirectKind::DuplicateInput => {
                            options.read(true);
                        }
                        ast::IoFileRedirectKind::DuplicateOutput => {
                            options.create(true);
                            options.write(true);
                        }
                    }

                    let fd_num = specified_fd_num.unwrap_or(default_fd_if_unspecified);

                    let opened_file =
                        open_redirected(shell, params, kind, &options, &expanded_file_path).await?;

                    params.open_files.set_fd(fd_num, opened_file);
                }

                ast::IoFileRedirectTarget::Fd(fd) => {
                    let default_fd_if_unspecified = match kind {
                        ast::IoFileRedirectKind::DuplicateInput => 0,
                        ast::IoFileRedirectKind::DuplicateOutput => 1,
                        _ => {
                            return error::unimp("unexpected redirect kind");
                        }
                    };

                    let fd_num = specified_fd_num.unwrap_or(default_fd_if_unspecified);

                    if let Some(target_file) = params.try_fd(shell, *fd) {
                        params.open_files.set_fd(fd_num, target_file);
                    } else {
                        return Err(error::ErrorKind::BadFileDescriptor(*fd).into());
                    }
                }

                ast::IoFileRedirectTarget::Duplicate(word) => {
                    let default_fd_if_unspecified = match kind {
                        ast::IoFileRedirectKind::DuplicateInput => 0,
                        ast::IoFileRedirectKind::DuplicateOutput => 1,
                        _ => {
                            return error::unimp("unexpected redirect kind");
                        }
                    };

                    let fd_num = specified_fd_num.unwrap_or(default_fd_if_unspecified);

                    let mut expanded_fields =
                        expansion::full_expand_and_split_word(shell, params, word).await?;

                    if expanded_fields.len() != 1 {
                        return Err(error::ErrorKind::InvalidRedirection.into());
                    }

                    let mut expanded = expanded_fields.remove(0);

                    // JBash: with a written dash the file moves. One from a variable only closes.
                    let moves = expanded != "-" && word.value.ends_with('-');
                    if moves {
                        expanded.pop();
                    }

                    if expanded.is_empty() {
                        // Nothing to do
                    } else if expanded == "-" {
                        // Close the specified fd. Ignore it if it's not valid.
                        params.open_files.remove_fd(fd_num);
                    } else if expanded.chars().all(|c: char| c.is_ascii_digit()) {
                        let source_fd_num = expanded
                            .parse::<ShellFd>()
                            .map_err(|_| error::ErrorKind::InvalidRedirection)?;

                        // Reference the same open file as the source fd (shared handle; no OS-level duplication).
                        let Some(target_file) = params.try_fd(shell, source_fd_num) else {
                            return Err(error::ErrorKind::BadFileDescriptor(source_fd_num).into());
                        };

                        params.open_files.set_fd(fd_num, target_file);
                        if moves && source_fd_num != fd_num {
                            params.open_files.remove_fd(source_fd_num);
                        }
                    } else if fd_num == 1 && !moves {
                        // Special case for compatibility: redirect stdout and stderr to the file
                        // given by `expanded`.
                        setup_redirect_output_and_error_to(
                            shell, params, &expanded, false, /* append? */
                        )
                        .await?;
                    } else {
                        return Err(error::ErrorKind::InvalidRedirection.into());
                    }
                }

                ast::IoFileRedirectTarget::ProcessSubstitution(substitution_kind, subshell_cmd) => {
                    match kind {
                        ast::IoFileRedirectKind::Read
                        | ast::IoFileRedirectKind::Write
                        | ast::IoFileRedirectKind::Append
                        | ast::IoFileRedirectKind::ReadAndWrite
                        | ast::IoFileRedirectKind::Clobber => {
                            // JBash: only an argument needs a number of its own. `exec` would
                            // keep the file open under it.
                            let target_file = setup_process_substitution(
                                shell,
                                params,
                                substitution_kind,
                                subshell_cmd,
                            )?;

                            let fd_num = specified_fd_num
                                .unwrap_or_else(|| get_default_fd_for_redirect_kind(kind));

                            params.open_files.set_fd(fd_num, target_file);
                        }
                        _ => return error::unimp("invalid process substitution"),
                    }
                }
            }
        }

        ast::IoRedirect::HereDocument(fd_num, io_here) => {
            // If not specified, default to stdin (fd 0).
            let fd_num = fd_num.unwrap_or(0);

            // Expand if required.
            let io_here_doc = if io_here.requires_expansion {
                expansion::basic_expand_heredoc_word(shell, params, &io_here.doc).await?
            } else {
                io_here.doc.flatten()
            };

            let f = setup_open_file_with_contents(io_here_doc.as_str())?;

            params.open_files.set_fd(fd_num, f);
        }

        ast::IoRedirect::HereString(fd_num, word) => {
            // If not specified, default to stdin (fd 0).
            let fd_num = fd_num.unwrap_or(0);

            let mut expanded_word = expansion::basic_expand_word(shell, params, word).await?;
            expanded_word.push('\n');

            let f = setup_open_file_with_contents(expanded_word.as_str())?;

            params.open_files.set_fd(fd_num, f);
        }
    }

    // JBash: as in Bash, no file gets a number above the limit. A program couldn't have it.
    #[cfg(unix)]
    if let ast::IoRedirect::File(Some(number), ..)
    | ast::IoRedirect::HereDocument(Some(number), _)
    | ast::IoRedirect::HereString(Some(number), _) = redirect
        && *number > OpenFiles::STDERR_FD
        && params.open_files.try_fd(*number).is_some()
        && !shell.limits().allow_number(*number)
    {
        return Err(error::ErrorKind::BadFileDescriptor(*number).into());
    }

    Ok(())
}

/// Sets up redirection of both stdout and stderr to the same file, given by `file_path`.
///
/// # Arguments
///
/// * `shell` - The shell instance.
/// * `params` - The execution parameters to modify.
/// * `file_path` - The path to the file to redirect output and error to.
/// * `append` - Whether to append. If `false`, the file will be truncated.
async fn setup_redirect_output_and_error_to(
    shell: &mut Shell<impl extensions::ShellExtensions>,
    params: &mut ExecutionParameters,
    file_path: &str,
    append: bool,
) -> Result<(), error::Error> {
    let mut file_options = std::fs::File::options();
    file_options
        .create(true)
        .write(true)
        .truncate(!append)
        .append(append);

    let kind = ast::IoFileRedirectKind::Write;
    let stdout_file =
        open_redirected(shell, params, &kind, &file_options, Path::new(file_path)).await?;

    let stderr_file = stdout_file.clone();

    params.open_files.set_fd(OpenFiles::STDOUT_FD, stdout_file);
    params.open_files.set_fd(OpenFiles::STDERR_FD, stderr_file);

    Ok(())
}

/// Opens the file of a redirection.
async fn open_redirected(
    shell: &mut Shell<impl extensions::ShellExtensions>,
    params: &ExecutionParameters,
    kind: &ast::IoFileRedirectKind,
    options: &std::fs::OpenOptions,
    name: &Path,
) -> Result<OpenFile, error::Error> {
    let path = &shell.absolute_path(name);
    let failed = |err: std::io::Error| {
        let path = path.to_string_lossy().to_string();
        error::ErrorKind::RedirectionFailure(path, err.to_string()).into()
    };
    #[cfg(target_os = "macos")]
    if shell.has_to_wait_for(path) {
        use nix::fcntl::OFlag;
        let access = match kind {
            ast::IoFileRedirectKind::Read | ast::IoFileRedirectKind::DuplicateInput => {
                OFlag::O_RDONLY
            }
            ast::IoFileRedirectKind::ReadAndWrite => OFlag::O_RDWR,
            _ => OFlag::O_WRONLY,
        };
        let opened = Box::pin(shell.open_fifo(path, access, true, params)).await?;
        return opened.map_err(failed);
    }
    let mut opened = shell.open_file(options, path, params);
    // Somebody else may have deleted or renamed the folder.
    if opened.is_err() && name.is_relative() && shell.loses_folder() {
        opened = shell.open_file(options, name, params);
    }
    opened.map_err(failed)
}

const fn get_default_fd_for_redirect_kind(kind: &ast::IoFileRedirectKind) -> ShellFd {
    match kind {
        ast::IoFileRedirectKind::Read => 0,
        ast::IoFileRedirectKind::Write => 1,
        ast::IoFileRedirectKind::Append => 1,
        ast::IoFileRedirectKind::ReadAndWrite => 0,
        ast::IoFileRedirectKind::Clobber => 1,
        ast::IoFileRedirectKind::DuplicateInput => 0,
        ast::IoFileRedirectKind::DuplicateOutput => 1,
    }
}

fn setup_process_substitution(
    shell: &Shell<impl extensions::ShellExtensions>,
    params: &ExecutionParameters,
    kind: &ast::ProcessSubstitutionKind,
    subshell_cmd: &ast::SubshellCommand,
) -> Result<OpenFile, error::Error> {
    // TODO(execute): Don't execute synchronously!
    // Execute in a subshell.
    let mut subshell = shell.clone();

    // Set up execution parameters for the child execution.
    let mut child_params = params.clone();
    child_params.process_group_policy = ProcessGroupPolicy::SameProcessGroup;
    // JBash: as in `$( )` a condition holds for the handlers, too.
    child_params.errexit_off |= child_params.suppress_errexit;

    // Set up pipe so we can connect to the command.
    let (reader, writer) = sys::pipes::pipe()?;
    let (reader, writer) = (reader.into(), writer.into());

    let target_file = match kind {
        ast::ProcessSubstitutionKind::Read => {
            child_params.open_files.set_fd(OpenFiles::STDOUT_FD, writer);
            reader
        }
        ast::ProcessSubstitutionKind::Write => {
            child_params.open_files.set_fd(OpenFiles::STDIN_FD, reader);
            writer
        }
    };

    // Asynchronously spawn off the subshell; we intentionally don't block on its
    // completion.
    let list = ast::AndOrList {
        first: ast::Pipeline {
            timed: None,
            bang: false,
            seq: vec![ast::Command::Compound(
                ast::CompoundCommand::Subshell(subshell_cmd.to_owned()),
                None,
            )],
        },
        additional: vec![],
    };
    child_params.give_files(&mut subshell);
    let mut job = Some((list, subshell, child_params));
    // JBash: a thread shares the files of the process, which become those of the job next. It
    // would read what it writes. As in Bash the substitution is a process of its own there. A
    // shell with a signal handler has one too, as `exit` would wait for a thread.
    #[cfg(target_os = "macos")]
    if (shell.prepares_job() || shell.watch_traps().is_some())
        && !shell.options().interactive
        && sys::unix::fork::is_possible()
        && let Some(child) = start_process(
            &mut job,
            // Ctrl-C ends what somebody typed with all its parts.
            !shell.options().part_of_job,
            ProcessGroup::Inherit,
        )
    {
        drop(child.reaped_by(shell.task_spawner()));
        job = None;
    }
    if let Some((list, mut subshell, mut child_params)) = job {
        let running = background::start(format!("{kind}{subshell_cmd}"));
        shell.task_spawner().spawn_apart(async move {
            let depth = subshell.call_stack().function_call_depth();
            *subshell.last_mut() = Some(background::Last::new(Some(&running.0), &list, depth));
            // Intentionally ignore the result of the subshell command.
            let result = run_background(&list, &mut subshell, &mut child_params).await;
            let _ = subshell.leave_subshell(result, &child_params).await;
        });
    }

    Ok(target_file)
}

fn setup_open_file_with_contents(contents: &str) -> Result<OpenFile, error::Error> {
    let (reader, mut writer) = sys::pipes::pipe()?;

    let bytes = contents.as_bytes();

    // JBash: a full pipe waits for a reader, and nothing reads yet. Every pipe has room for
    // `PIPE_BUF` bytes, a longer text is tried without waiting.
    #[cfg(target_os = "macos")] // ast-grep-ignore: platform-cfg-outside-sys
    if bytes.len() > nix::libc::PIPE_BUF {
        use nix::fcntl::{FcntlArg, OFlag, fcntl};

        fcntl(&writer, FcntlArg::F_SETFL(OFlag::O_NONBLOCK))?;
        return if writer.write(bytes).is_ok_and(|n| n == bytes.len()) {
            Ok(reader.into())
        } else {
            Ok(sys::fs::unnamed_file_with(bytes)?.into())
        };
    }

    // ast-grep-ignore: platform-cfg-outside-sys
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        use std::os::fd::AsFd as _;

        let len = i32::try_from(bytes.len())
            .map_err(|_err| error::Error::from(error::ErrorKind::TooMuchData))?;
        nix::fcntl::fcntl(reader.as_fd(), nix::fcntl::FcntlArg::F_SETPIPE_SZ(len))?;
    }

    writer.write_all(bytes)?;
    drop(writer);

    Ok(reader.into())
}

// Sizes depend on the platform's types, so they're only checked where they were measured.
#[cfg(test)]
#[cfg(target_os = "linux")] // ast-grep-ignore: platform-cfg-outside-sys
#[allow(clippy::panic_in_result_fn, reason = "assertions in a fallible test")]
mod tests {
    use super::*;
    use crate::{ProfileLoadBehavior, RcLoadBehavior};

    /// Every simple command allocates these futures, so keep them small. A rarely
    /// taken branch can grow one by a kilobyte if it holds a `Shell` across an
    /// `.await`, and clippy's `large_futures` can't see futures whose layout
    /// depends on `SE`. The limits leave room for compiler updates; if one is
    /// exceeded, find out why before raising it.
    #[tokio::test]
    async fn futures_for_a_simple_command_stay_small() -> anyhow::Result<()> {
        let mut shell = Shell::builder()
            .profile(ProfileLoadBehavior::Skip)
            .rc(RcLoadBehavior::Skip)
            .build()
            .await?;
        let params = shell.default_exec_params();

        let program = shell.parse_string("true")?;
        let list = &program.complete_commands[0];
        let and_or = &list.0[0].0;
        let pipeline = &and_or.first;
        let command = &pipeline.seq[0];
        let ast::Command::Simple(simple) = command else {
            anyhow::bail!("expected a simple command");
        };

        let mut sizes = vec![];
        let context = PipelineExecutionContext {
            shell: commands::ShellForCommand::ParentShell(&mut shell),
            process_group_id: None,
        };
        let future = simple.execute_in_pipeline(context, params.clone());
        sizes.push((
            "SimpleCommand::execute_in_pipeline",
            size_of_val(&*future),
            3072,
        ));
        drop(future);

        let context = PipelineExecutionContext {
            shell: commands::ShellForCommand::ParentShell(&mut shell),
            process_group_id: None,
        };
        let future = command.execute_in_pipeline(context, params.clone());
        sizes.push(("Command::execute_in_pipeline", size_of_val(&*future), 768));
        drop(future);

        let future = pipeline.execute(&mut shell, &params);
        sizes.push(("Pipeline::execute", size_of_val(&*future), 768));
        drop(future);

        let future = and_or.execute(&mut shell, &params);
        sizes.push(("AndOrList::execute", size_of_val(&*future), 256));
        drop(future);

        let future = list.execute(&mut shell, &params);
        sizes.push(("CompoundList::execute", size_of_val(&*future), 128));
        drop(future);

        for (name, size, limit) in sizes {
            assert!(
                size <= limit,
                "{name}'s future takes {size} bytes; the limit is {limit}"
            );
        }

        Ok(())
    }
}
