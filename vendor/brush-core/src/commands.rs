//! Command execution

use std::{
    borrow::Cow,
    fmt::Display,
    path::{Path, PathBuf},
};

use brush_parser::ast::{self, SourceLocation as _};

use crate::{
    ErrorKind, ExecutionControlFlow, ExecutionExitCode, ExecutionParameters, ExecutionResult,
    Shell, ShellFd, arithmetic, builtins, env, error, escape,
    extensions::{self, ProcessLauncher as _, ShellExtensions, TaskSpawner as _},
    functions,
    interp::{self, Execute, ProcessGroupPolicy},
    openfiles::{self, OpenFiles},
    pathsearch, processes,
    results::ExecutionSpawnResult,
    shell, sys, trace_categories, traps,
    variables::{self, ShellValue, ShellValueUnsetType, ShellVariable},
};

/// Encapsulates the result of waiting for a command to complete.
pub enum CommandWaitResult {
    /// The command completed.
    CommandCompleted(ExecutionResult),
    /// The command was stopped before it completed.
    CommandStopped(ExecutionResult, processes::ChildProcess),
}

/// Represents the context for executing a command.
pub struct ExecutionContext<'a, SE: ShellExtensions = extensions::DefaultShellExtensions> {
    /// The shell in which the command is being executed.
    pub shell: &'a mut Shell<SE>,
    /// The name of the command being executed.
    pub command_name: String,
    /// The parameters for the execution.
    pub params: ExecutionParameters,
}

impl<'a, SE: ShellExtensions> ExecutionContext<'a, SE> {
    /// Returns a context for running `command_name` in `shell` with `params`;
    /// e.g., to run a builtin directly, outside of a script.
    ///
    /// # Arguments
    ///
    /// * `shell` - The shell to run the command in.
    /// * `command_name` - The name the command is invoked under.
    /// * `params` - The parameters to run it with.
    pub const fn new(
        shell: &'a mut Shell<SE>,
        command_name: String,
        params: ExecutionParameters,
    ) -> Self {
        Self {
            shell,
            command_name,
            params,
        }
    }
}

impl<SE: ShellExtensions> ExecutionContext<'_, SE> {
    /// Returns the builtin's state of type `S`, seeded with `S::default()` the
    /// first time it's asked for. The state is kept in the shell, keyed by its
    /// type alone, and cloned with the shell: a change made in a subshell
    /// stays there, as a change to a variable does.
    ///
    /// The type is the state's identity, so give each state a type of its own
    /// (a newtype, not a bare `usize`): a builtin registered under several
    /// names keeps one state, and builtins that share a state type share the
    /// state. Builtin state is kept out of a serialized shell (with the `serde`
    /// feature), so a shell restored from one starts each state afresh.
    pub fn state_mut<S: Clone + Default + Send + Sync + 'static>(&mut self) -> &mut S {
        self.shell.builtin_states_mut().get_mut_or_default()
    }

    /// Returns the standard input file; usable with `write!` et al.
    pub fn stdin(&self) -> impl std::io::Read + 'static {
        self.params.stdin(self.shell)
    }

    /// Returns the standard output file; usable with `write!` et al.
    pub fn stdout(&self) -> impl std::io::Write + 'static {
        self.params.stdout(self.shell)
    }

    /// Returns the standard error file; usable with `write!` et al.
    pub fn stderr(&self) -> impl std::io::Write + 'static {
        self.params.stderr(self.shell)
    }

    /// Returns the file descriptor with the given number. Returns `None`
    /// if the file descriptor is not open.
    ///
    /// # Arguments
    ///
    /// * `fd` - The file descriptor number to retrieve.
    pub fn try_fd(&self, fd: ShellFd) -> Option<openfiles::OpenFile> {
        self.params.try_fd(self.shell, fd)
    }

    /// Iterates over all open file descriptors.
    pub fn iter_fds(&self) -> impl Iterator<Item = (ShellFd, openfiles::OpenFile)> {
        self.params.iter_fds(self.shell)
    }
}

/// An argument to a command.
#[derive(Clone, Debug)]
pub enum CommandArg {
    /// A simple string argument.
    String(String),
    /// An assignment/declaration; typically treated as a string, but will
    /// be specially handled by a limited set of built-in commands.
    Assignment(ast::Assignment),
}

impl Display for CommandArg {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::String(s) => f.write_str(s),
            Self::Assignment(a) => write!(f, "{a}"),
        }
    }
}

impl From<String> for CommandArg {
    fn from(s: String) -> Self {
        Self::String(s)
    }
}

impl From<&String> for CommandArg {
    fn from(value: &String) -> Self {
        Self::String(value.clone())
    }
}

impl From<&str> for CommandArg {
    fn from(value: &str) -> Self {
        Self::String(value.to_owned())
    }
}

impl From<CommandArg> for String {
    /// Converts the argument to a string; an assignment renders as it was
    /// written. Like [`ToString::to_string`], but takes ownership instead of
    /// copying.
    fn from(value: CommandArg) -> Self {
        match value {
            CommandArg::String(s) => s,
            CommandArg::Assignment(a) => a.to_string(),
        }
    }
}

impl CommandArg {
    /// The text of a plain word.
    pub(crate) fn as_text(&self) -> Option<&str> {
        match self {
            Self::String(s) => Some(s),
            Self::Assignment(_) => None,
        }
    }

    pub(crate) fn quote_for_tracing(&self) -> Cow<'_, str> {
        match self {
            Self::String(s) => escape::quote_if_needed(s, escape::QuoteMode::SingleQuote),
            Self::Assignment(a) => {
                let mut s = a.name.to_string();
                let op = if a.append { "+=" } else { "=" };
                s.push_str(op);
                s.push_str(&escape::quote_if_needed(
                    a.value.to_string().as_str(),
                    escape::QuoteMode::SingleQuote,
                ));
                s.into()
            }
        }
    }
}

/// Encapsulates a possibly-owned reference to a `Shell` for command execution.
pub enum ShellForCommand<'a, SE: extensions::ShellExtensions> {
    /// The command is run in the same shell as its parent; the provided
    /// mutable reference allows modifying the parent shell.
    ParentShell(&'a mut Shell<SE>),
    /// The command is run in its own owned shell (which is also provided).
    OwnedShell {
        /// The owned shell.
        target: Box<Shell<SE>>,
        /// The parent shell.
        parent: &'a mut Shell<SE>,
    },
}

impl<SE: extensions::ShellExtensions> std::ops::Deref for ShellForCommand<'_, SE> {
    type Target = Shell<SE>;

    fn deref(&self) -> &Self::Target {
        match self {
            ShellForCommand::ParentShell(shell) => shell,
            ShellForCommand::OwnedShell { target, .. } => target,
        }
    }
}

impl<SE: extensions::ShellExtensions> std::ops::DerefMut for ShellForCommand<'_, SE> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        match self {
            ShellForCommand::ParentShell(shell) => shell,
            ShellForCommand::OwnedShell { target, .. } => target,
        }
    }
}

/// The environment to start an external program with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProgramEnvironment {
    /// No variables at all (as for `exec -c`).
    Empty,
    /// The shell's exported variables and functions, as they are (as for `exec`).
    Exported,
    /// The shell's exported variables and functions, with `_` set to the program's
    /// path, as for a command the shell runs.
    Command,
}

/// Composes the [`processes::LaunchRequest`] for the process that runs the given
/// external command.
///
/// The process gets the shell's working directory and the context's open files,
/// and runs in the shell's process group; callers may change that.
///
/// # Arguments
///
/// * `context` - The execution context in which the command is being composed.
/// * `program` - The resolved path of the program to execute.
/// * `argv0` - The value to use for `argv[0]` (may be different from the command).
/// * `args` - The arguments to pass to the command.
/// * `env` - The environment to start the program with.
pub fn compose_launch_request<S: AsRef<str>, SE: extensions::ShellExtensions>(
    context: &ExecutionContext<'_, SE>,
    program: &Path,
    argv0: &str,
    args: &[S],
    env: ProgramEnvironment,
) -> processes::LaunchRequest {
    processes::LaunchRequest {
        program: program.to_owned(),
        argv0: argv0.to_owned(),
        args: args.iter().map(|arg| arg.as_ref().to_owned()).collect(),
        env: match env {
            ProgramEnvironment::Empty => vec![],
            ProgramEnvironment::Exported => compose_env(context.shell, None),
            ProgramEnvironment::Command => {
                compose_env(context.shell, Some(&program.to_string_lossy()))
            }
        },
        working_dir: context.shell.starting_place().to_owned(),
        open_files: context.params.files_for_program(context.shell),
        process_group: processes::ProcessGroup::Inherit,
        kill_on_drop: context.shell.options().kill_external_commands_on_drop,
        #[cfg(target_os = "macos")]
        coprocess: context.params.coprocess,
        #[cfg(unix)]
        ignores_sigpipe: ignores_sigpipe(context.shell),
        #[cfg(unix)]
        limits: context.shell.limits().clone(),
    }
}

/// Composes the environment for an external command: the shell's exported
/// variables and functions.
///
/// # Arguments
///
/// * `shell` - The shell whose exported state should be used.
/// * `program` - The program's path, to set `_` to, if it's to be set.
pub fn compose_env(
    shell: &Shell<impl extensions::ShellExtensions>,
    program: Option<&str>,
) -> Vec<(String, String)> {
    let mut env = vec![];

    // Add in exported variables, but `_`, if it's to be set below.
    for (k, v) in shell.env().iter_exported() {
        // NOTE: To match bash behavior, we only include exported variables
        // that are set and are not arrays. Arrays retain their export attribute
        // in the shell but are not serialized into a child process's environment.
        if (program.is_none() || k != "_")
            && let variables::ShellValue::String(value) = v.resolve_value(shell)
        {
            env.push((k.clone(), value));
        }
    }

    if let Some(program) = program {
        env.push(("_".to_owned(), program.to_owned()));
    }

    // Add in exported functions.
    for (func_name, registration) in shell.funcs().iter() {
        if registration.is_exported() {
            let var_name = std::format!("BASH_FUNC_{func_name}%%");
            let value = std::format!("() {}", registration.definition().body);
            env.push((var_name, value));
        }
    }

    env
}

/// Sets `BASH_COMMAND` and runs the `DEBUG` handler. JBash: as in Bash before the command's words
/// are expanded and its files are opened. Returns the result if the handler ends or skips the
/// command.
pub(crate) async fn on_preexecute(
    shell: &mut Shell<impl extensions::ShellExtensions>,
    command: &ast::SimpleCommand,
    params: &ExecutionParameters,
) -> Option<ExecutionResult> {
    let named = set_command_variable(shell, |text| write_command(text, command));
    // The shell that started this one has run the handler already.
    if std::mem::take(&mut shell.traps_mut().seen)
        || !named
        || !shell.traps().handles(traps::TrapSignal::Debug)
    {
        return None;
    }
    run_debug_handler(shell, params).await
}

/// JBash: the same for what is no simple command, such as `[[ … ]]`. Ask first whether there is a
/// handler.
pub(crate) async fn before_part(
    shell: &mut Shell<impl extensions::ShellExtensions>,
    params: &ExecutionParameters,
    text: String,
) -> Option<ExecutionResult> {
    if !set_command_variable(shell, |name| name.push_str(&text)) {
        return None;
    }
    run_debug_handler(shell, params).await
}

async fn run_debug_handler(
    shell: &mut Shell<impl extensions::ShellExtensions>,
    params: &ExecutionParameters,
) -> Option<ExecutionResult> {
    let handler = Box::pin(shell.invoke_trap_handler(traps::TrapSignal::Debug, params)).await;
    let result = handler.ok()?;
    let skips = shell.options().enable_debugger && !result.is_success();
    if result.is_normal_flow() {
        skips.then(ExecutionResult::success)
    } else {
        Some(result)
    }
}

/// Sets `BASH_COMMAND`. Returns whether it could be set.
///
/// JBash: it holds a command as it is written, so that a handler that prints it shows no values. A
/// handler sees the command it runs for, not its own. That one would be in the next message, that
/// one in the next, and so on.
pub(crate) fn set_command_variable(
    shell: &mut Shell<impl extensions::ShellExtensions>,
    write: impl FnOnce(&mut String),
) -> bool {
    if shell.call_stack().in_trap_handler() {
        return true;
    }
    if let Some(text) = shell.env_mut().plain_text("BASH_COMMAND", false) {
        write(text);
        return true;
    }
    let mut full_cmd = String::new();
    write(&mut full_cmd);
    shell
        .env_mut()
        .update_or_add(
            "BASH_COMMAND",
            variables::ShellValueLiteral::Scalar(full_cmd),
            |_| Ok(()),
            env::EnvironmentLookup::Anywhere,
            env::EnvironmentScope::Global,
        )
        .is_ok()
}

/// JBash: writes a simple command as it is in the script.
pub(crate) fn write_command(text: &mut String, command: &ast::SimpleCommand) {
    use ast::CommandPrefixOrSuffixItem as Item;
    use std::fmt::Write as _;

    fn space(text: &mut String) {
        if !text.is_empty() {
            text.push(' ');
        }
    }
    fn add(text: &mut String, items: Option<&Vec<Item>>) {
        for item in items.into_iter().flatten() {
            space(text);
            match item {
                Item::Word(word) | Item::AssignmentWord(_, word) => text.push_str(&word.value),
                _ => {
                    let _ = write!(text, "{item}");
                }
            }
        }
    }

    add(text, command.prefix.as_ref().map(|items| &items.0));
    if let Some(name) = &command.word_or_name {
        space(text);
        text.push_str(&name.value);
    }
    add(text, command.suffix.as_ref().map(|items| &items.0));
}

/// Represents a simple command to be executed.
pub struct SimpleCommand<'a, SE: extensions::ShellExtensions> {
    /// The shell to run the command in.
    shell: ShellForCommand<'a, SE>,

    /// The execution parameters for the command.
    pub params: ExecutionParameters,

    /// The name of the command to execute.
    pub command_name: String,

    /// The arguments to the command, including the command itself.
    pub args: Vec<CommandArg>,

    /// Whether to consider shell functions when looking up the command name.
    /// If true, shell functions will be checked; if false, they will be ignored.
    pub use_functions: bool,

    /// Optional list of directories to search for external commands. If left
    /// `None`, the default search logic will be used.
    pub path_dirs: Option<Vec<PathBuf>>,

    /// The process group ID to use for externally executed commands. This may be
    /// `None`, in which case the default behavior will be used.
    pub process_group_id: Option<i32>,

    /// Optional override for the `argv[0]` value presented to an externally
    /// spawned process. When `None`, `command_name` is used.
    pub argv0: Option<String>,

    /// JBash: whether to run only a program, and no builtin of that name, as `exec` does.
    pub only_programs: bool,

    /// JBash: the environment for an external command.
    pub env: ProgramEnvironment,
}

impl<'a, SE: extensions::ShellExtensions> SimpleCommand<'a, SE> {
    /// Creates a new `SimpleCommand` instance.
    ///
    /// # Arguments
    ///
    /// * `shell` - The shell in which to execute the command.
    /// * `params` - The execution parameters for the command.
    /// * `command_name` - The name of the command to execute.
    /// * `args` - The arguments to the command, including the command itself.
    pub fn new<I>(
        shell: ShellForCommand<'a, SE>,
        params: ExecutionParameters,
        command_name: String,
        args: I,
    ) -> Self
    where
        I: IntoIterator<Item = CommandArg>,
    {
        Self {
            shell,
            params,
            command_name,
            args: args.into_iter().collect(),
            use_functions: true,
            path_dirs: None,
            process_group_id: None,
            argv0: None,
            only_programs: false,
            env: ProgramEnvironment::Command,
        }
    }

    /// Executes the simple command.
    ///
    /// The command may be a builtin, a shell function, or an externally
    /// executed command. This function's implementation is responsible for
    /// dispatching it appropriately according to the context provided.
    #[allow(
        clippy::missing_panics_doc,
        reason = "these unwrap calls should not panic"
    )]
    pub async fn execute(mut self) -> Result<ExecutionSpawnResult, error::Error> {
        // First see if it's the name of a builtin.
        let builtin = (!self.only_programs)
            .then(|| self.shell.builtins().get(&self.command_name).cloned())
            .flatten();

        // If we're in POSIX mode and found a special builtin (that's not disabled), then invoke it
        // without considering functions.
        if self.shell.options().posix_mode
            && builtin
                .as_ref()
                .is_some_and(|r| r.is_enabled() && r.is_special())
        {
            #[allow(clippy::unwrap_used, reason = "we just checked that builtin is Some")]
            let builtin = builtin.unwrap();
            return self.execute_via_builtin(builtin).await;
        }

        // Assuming we weren't requested not to do so, check if it's the name of
        // a shell function.
        if self.use_functions && !self.only_programs {
            if let Some(func_registration) =
                self.shell.funcs().get(self.command_name.as_str()).cloned()
            {
                return self.execute_via_function(func_registration).await;
            }
        }

        // If we haven't yet resolved the command name and found a builtin that's not disabled,
        // then invoke it.
        if let Some(builtin) = builtin {
            if builtin.is_enabled() {
                return self.execute_via_builtin(builtin).await;
            }
        }

        // We still haven't found a command to invoke. We'll need to look for an external command.
        // If we were given path directories to search, look through them for a match.
        // Otherwise, use our default search logic.
        let path = match &self.path_dirs {
            Some(path_dirs) if !sys::fs::contains_path_separator(&self.command_name) => {
                let found = pathsearch::resolve_command(path_dirs, self.command_name.as_str());
                // JBash: as in Bash, the next command of this name runs this one, too.
                if let Some(path) = &found
                    && self.shell.options().remember_command_locations
                    && !self.shell.env().is_for_command("PATH")
                {
                    let places = self.shell.program_location_cache_mut();
                    places.set(self.command_name.clone(), path.clone());
                }
                found
            }
            _ => self.shell.resolve_external_command(&self.command_name),
        };

        if let Some(path) = path {
            self.execute_via_external(&path)
        } else {
            // Bash updates $_ even when the command is not found, so mirror
            // that here before reporting the error.
            let last_arg = Self::take_last_arg(&self.args);
            self.shell.update_last_arg_variable(last_arg);

            Err(ErrorKind::CommandNotFound(self.command_name).into())
        }
    }

    /// Extracts the owned string representation of the last argument of a
    /// command, suitable for recording into `$_`.
    fn take_last_arg(args: &[CommandArg]) -> Option<String> {
        args.last().map(|arg| match arg {
            CommandArg::String(word) => word.clone(),
            CommandArg::Assignment(_) => arg.to_string(),
        })
    }

    async fn execute_via_builtin(
        mut self,
        mut builtin: builtins::Registration<SE>,
    ) -> Result<ExecutionSpawnResult, error::Error> {
        // JBash: `builtin exec` and `command exec` end the shell as `exec` does, which these two
        // can't tell it.
        if matches!(self.command_name.as_str(), "builtin" | "command")
            && matches!(self.args.get(1), Some(CommandArg::String(word)) if word == "exec")
            && let Some(exec) = self.shell.builtins().get("exec").filter(|b| b.is_enabled())
        {
            builtin = exec.clone();
            self.args.remove(0);
            "exec".clone_into(&mut self.command_name);
        }
        match self.shell {
            ShellForCommand::OwnedShell { target, .. } => {
                Ok(Self::execute_via_builtin_in_owned_shell(
                    *target,
                    self.params,
                    builtin,
                    self.command_name,
                    self.args,
                )
                .await)
            }
            ShellForCommand::ParentShell(..) => {
                self.execute_via_builtin_in_parent_shell(builtin).await
            }
        }
    }

    // Not an `async fn`: its future would hold `shell`, and that would grow the
    // future of every simple command, not just this rare case.
    fn execute_via_builtin_in_owned_shell(
        mut shell: Shell<SE>,
        params: ExecutionParameters,
        builtin: builtins::Registration<SE>,
        command_name: String,
        args: Vec<CommandArg>,
    ) -> impl Future<Output = ExecutionSpawnResult> + use<SE> {
        let last_arg = Self::take_last_arg(&args);
        // Builtins may block (e.g., reading input), so keep them from holding up the
        // rest of the pipeline.
        let spawner = shell.task_spawner().clone();
        let apart = shell.options().runs_last_stage();
        let stage = async move {
            // The stage runs in a shell of its own, as a subshell does, so an
            // error ends the stage alone: it's reported on the stage's
            // standard error and becomes the stage's status.
            let cmd_context = ExecutionContext::new(&mut shell, command_name, params.clone());

            let result = execute_builtin_command(&builtin, cmd_context, args).await;
            let result = shell.leave_subshell(result, &params).await;

            // Update $_ after command execution.
            shell.update_last_arg_variable(last_arg);

            Ok(result)
        };
        let task = spawner.spawn_stage(stage, apart);

        async move { ExecutionSpawnResult::StartedTask(task.await) }
    }

    async fn execute_via_builtin_in_parent_shell(
        mut self,
        builtin: builtins::Registration<SE>,
    ) -> Result<ExecutionSpawnResult, error::Error> {
        let mut shell = self.shell;
        let last_arg = Self::take_last_arg(&self.args);
        // JBash: `exec` runs the program as a child here, since the shell itself has to go on.
        // To the subshell it's the end all the same.
        // So it is with background jobs and earlier stages of a pipeline that need this process.
        // A session refuses the one that would end it.
        let refused = builtin.has_fast_handler() && !shell.is_subshell();
        let program = match exec_words(&self.command_name, &self.args) {
            Some(Exec::Program(index)) if !refused => Some(index),
            _ => None,
        };
        let exec = program.is_some();
        let as_child = exec
            && shell.owns_process()
            && (crate::background::needs_shell()
                || shell.options().runs_last_stage() && sys::tasks::others_work());
        // Without a terminal, a shell that can't run the program ends, too. The name of this
        // option is misleading: it's on when the shell goes on.
        let goes_on = shell.options().interactive || shell.options().exit_on_exec_fail;
        let ends = exec && (shell.is_subshell() || !goes_on);
        let replaces = as_child || ends;
        // Only as a child it has said so itself.
        let may_fail = program.is_some_and(|_| !as_child && shell.owns_process());
        let own_message = program
            .filter(|_| may_fail)
            .map(|index| (self.args[index].to_string(), self.params.stderr(&shell)));
        let depth = exec.then(|| {
            let real = usize::from(as_child || !shell.owns_process());
            shell.replace_depth(real)
        });
        if replaces && let Some(last) = shell.last_mut() {
            last.replaced();
        }

        if matches!(self.command_name.as_str(), "return" | "builtin") {
            shell.traps_mut().before_return = shell.last_exit_status();
        }
        self.params.errexit_off |= self.params.suppress_errexit
            && matches!(self.command_name.as_str(), "eval" | "." | "source");
        let cmd_context = ExecutionContext::new(&mut shell, self.command_name, self.params);

        let result = execute_builtin_command(&builtin, cmd_context, self.args).await;
        if let Some(depth) = depth {
            shell.replace_depth(depth);
        }

        // Update $_ after command execution.
        shell.update_last_arg_variable(last_arg);

        let mut result = match (result, own_message) {
            (Ok(result), Some((program, mut stderr))) if u8::from(result.exit_code) == 127 => {
                let line = format!("exec: {program}: not found\n");
                let _ = std::io::Write::write_all(&mut stderr, line.as_bytes());
                result
            }
            (Err(ref err), Some((program, mut stderr))) if let Some(cause) = err.as_io_error() => {
                let line = format!("exec: {program}: {cause}\n");
                let _ = std::io::Write::write_all(&mut stderr, line.as_bytes());
                ExecutionExitCode::CannotExecute.into()
            }
            // The program has not started.
            (Err(err), _) if ends => return Err(err.into_fatal()),
            (result, _) => result?,
        };
        if replaces {
            // Only a shell that is still there runs its handler. A child that could not start is an
            // error above.
            if !may_fail {
                shell.traps_mut().remove_handlers(traps::TrapSignal::Exit);
            }
            result.next_control_flow = crate::ExecutionControlFlow::ExitShell;
        }

        Ok(result.into())
    }

    async fn execute_via_function(
        self,
        func_registration: functions::Registration,
    ) -> Result<ExecutionSpawnResult, error::Error> {
        match self.shell {
            ShellForCommand::OwnedShell { target, .. } => {
                Ok(Self::execute_via_function_in_owned_shell(
                    *target,
                    self.params,
                    func_registration,
                    self.command_name,
                    self.args,
                )
                .await)
            }
            ShellForCommand::ParentShell(..) => {
                self.execute_via_function_in_parent_shell(func_registration)
                    .await
            }
        }
    }

    // As a non-last pipeline stage, a function must run as a background task
    // (mirroring `execute_via_builtin_in_owned_shell` above) rather than
    // being awaited inline in `spawn_pipeline_processes`'s own per-stage
    // loop: awaiting it inline there blocks that loop until the function's
    // body fully returns, so the *next* pipeline stage (the one that would
    // actually drain this function's stdout pipe) is never even spawned
    // until this one is done. A function that writes more to its stdout
    // pipe than the OS pipe buffer holds (~64KiB on Linux) before returning
    // then blocks on that `write()` forever, since nothing is reading the
    // other end yet -- a plain deadlock, not a slow completion. Confirmed
    // empirically with a two-line repro having nothing to do with any
    // external command or builtin: `f() { for i in $(seq 1 5000); do echo
    // line $i; done; }; f | cat` hangs indefinitely. Real bash always runs
    // every pipeline stage as its own concurrently-running process, so this
    // case never arises there.
    fn execute_via_function_in_owned_shell(
        mut shell: Shell<SE>,
        params: ExecutionParameters,
        func_registration: functions::Registration,
        command_name: String,
        args: Vec<CommandArg>,
    ) -> impl Future<Output = ExecutionSpawnResult> + use<SE> {
        let last_arg = Self::take_last_arg(&args);
        let spawner = shell.task_spawner().clone();
        let apart = shell.options().runs_last_stage();
        let stage = async move {
            // The stage runs in a shell of its own, as a subshell does, so an
            // error ends the stage alone.
            let cmd_context = ExecutionContext::new(&mut shell, command_name, params.clone());

            let spawn_result =
                invoke_shell_function(func_registration, cmd_context, &args[1..]).await;

            // Update $_ after command execution.
            shell.update_last_arg_variable(last_arg);

            let result = match spawn_result {
                Ok(ExecutionSpawnResult::Completed(result)) => Ok(result),
                Err(error) => Err(error),
                Ok(
                    ExecutionSpawnResult::StartedProcess(_) | ExecutionSpawnResult::StartedTask(_),
                ) => {
                    // invoke_shell_function() only ever returns Completed
                    // today; this guards against a silent behavior change
                    // rather than dropping already-started work.
                    return error::unimp(
                        "invoke_shell_function returned an unexpected spawn result",
                    );
                }
            };
            Ok(shell.leave_subshell(result, &params).await)
        };
        let task = spawner.spawn_stage(stage, apart);

        async move { ExecutionSpawnResult::StartedTask(task.await) }
    }

    async fn execute_via_function_in_parent_shell(
        self,
        func_registration: functions::Registration,
    ) -> Result<ExecutionSpawnResult, error::Error> {
        let mut shell = self.shell;
        let last_arg = Self::take_last_arg(&self.args);

        let cmd_context = ExecutionContext::new(&mut shell, self.command_name, self.params);

        // Strip the function name off args.
        let result = invoke_shell_function(func_registration, cmd_context, &self.args[1..]).await;

        // $_ is reset *after* the function body runs, to the last argument of
        // the invocation (or the function name itself if zero args). Any
        // mutations made inside the body are overwritten — this matches bash,
        // where the caller observes only the invocation's last argument.
        shell.update_last_arg_variable(last_arg);

        result
    }

    fn execute_via_external(self, path: &Path) -> Result<ExecutionSpawnResult, error::Error> {
        let mut shell = self.shell;
        let last_arg = Self::take_last_arg(&self.args);

        let cmd_context = ExecutionContext::new(&mut shell, self.command_name, self.params);

        let result = execute_external_command(
            cmd_context,
            path,
            self.process_group_id,
            self.argv0.as_deref(),
            self.env,
            &self.args[1..],
        );

        // Update $_ after command execution.
        shell.update_last_arg_variable(last_arg);

        result
    }
}

pub(crate) fn execute_external_command(
    context: ExecutionContext<'_, impl extensions::ShellExtensions>,
    executable_path: &Path,
    process_group_id: Option<i32>,
    argv0_override: Option<&str>,
    env: ProgramEnvironment,
    args: &[CommandArg],
) -> Result<ExecutionSpawnResult, error::Error> {
    // Filter out the args; we only want strings.
    let cmd_args = args
        .iter()
        .filter_map(|e| {
            if let CommandArg::String(s) = e {
                Some(s)
            } else {
                None
            }
        })
        .collect::<Vec<_>>();

    // Before we lose ownership of the open files, figure out if stdin will be a terminal.
    let is_terminal = |fd| context.try_fd(fd).is_some_and(|file| file.is_terminal());
    let child_stdin_is_terminal = is_terminal(openfiles::OpenFiles::STDIN_FD);
    #[cfg(target_os = "macos")]
    let child_stdout_is_terminal = is_terminal(openfiles::OpenFiles::STDOUT_FD);

    // Figure out if we should be setting up a new process group.
    let new_pg = matches!(
        context.params.process_group_policy,
        ProcessGroupPolicy::NewProcessGroup
    );

    // argv[0] defaults to context.command_name (the user-facing name of the
    // command) unless the caller specified an explicit override.
    let argv0 = argv0_override.unwrap_or(context.command_name.as_str());

    let mut request = compose_launch_request(
        &context,
        executable_path,
        argv0,
        cmd_args.as_slice(),
        env,
    );
    // JBash: a program with a name or an environment of its own is that program, not one like it.
    let plain = argv0_override.is_none() && env != ProgramEnvironment::Empty;

    #[cfg(target_os = "macos")]
    if context.params.grep_from_stdin
        && let Some(path) = request.args.pop()
    {
        // BSD grep reports the original name for binary matches on stdin.
        let index = usize::from(executable_path.file_name().is_some_and(|s| s == "jutils"));
        request.args.insert(index, format!("--label={path}"));
        request.args.push("-".to_owned());
    } else if plain
        && let Some(jutils) =
            crate::fuse::folder_search(context.shell, executable_path, &request.args)
    {
        request.program = jutils;
        request.argv0 = "jutils".to_owned();
        request.args.insert(0, "grep".to_owned());
    } else if plain
        && !child_stdout_is_terminal
        && let Some(jutils) = crate::fuse::git_state(
            context.shell,
            executable_path,
            &request.args,
            context.params.piped,
        )
    {
        request.program = jutils;
        // A variable would go on to the programs that it starts, its own name does not.
        request.argv0 = match context.params.lines {
            Some(lines) => format!("jutils:{lines}"),
            None => "jutils".to_owned(),
        };
        request.args.insert(0, "git".to_owned());
    }

    // Set up process group state.
    request.process_group = if new_pg {
        if child_stdin_is_terminal && context.shell.options().external_cmd_leads_session {
            processes::ProcessGroup::NewSession
        } else {
            processes::ProcessGroup::New {
                take_foreground: child_stdin_is_terminal,
            }
        }
    } else if let Some(pgid) = process_group_id {
        // We need to join an established process group.
        processes::ProcessGroup::Join(pgid)
    } else {
        processes::ProcessGroup::Inherit
    };

    // When tracing is enabled, report.
    tracing::debug!(
        target: trace_categories::COMMANDS,
        "Spawning: cmd='{} {}'",
        executable_path.display(),
        request.args.join(" ")
    );

    // JBash: as in Bash, programs start in a folder that is deleted. If one doesn't, that may have
    // happened only now.
    let lost = context.shell.is_lost();
    if context.shell.can_be_replaced() {
        let failed = context.shell.process_launcher().exec(request);
        if !lost && context.shell.loses_folder() {
            return execute_external_command(
                context,
                executable_path,
                process_group_id,
                argv0_override,
                env,
                args,
            );
        }
        return Err(spawn_error(context, failed));
    }

    match context.shell.process_launcher().spawn(request) {
        Ok(child) => {
            // JBash: also a job that doesn't read from the terminal gets its keys.
            if new_pg
                && !child_stdin_is_terminal
                && context.params.line.is_some()
                && context.shell.options().interactive
                && let Some(group) = child.pgid()
            {
                let _ = sys::terminal::move_to_foreground(group);
            }
            // Pipelines report this themselves, but not what `exec` and `command` start.
            context.shell.programs_started();
            Ok(ExecutionSpawnResult::StartedProcess(child))
        }
        Err(_) if !lost && context.shell.loses_folder() => execute_external_command(
            context,
            executable_path,
            process_group_id,
            argv0_override,
            env,
            args,
        ),
        Err(spawn_err) => {
            if context.shell.options().interactive {
                sys::terminal::move_self_to_foreground()?;
            }

            Err(spawn_error(context, spawn_err))
        }
    }
}

/// Translates an error from starting an external command into a shell error.
fn spawn_error(
    context: ExecutionContext<'_, impl extensions::ShellExtensions>,
    spawn_err: std::io::Error,
) -> error::Error {
    if spawn_err.kind() == std::io::ErrorKind::NotFound {
        if !context.shell.place().exists() {
            error::ErrorKind::WorkingDirMissing(context.shell.working_dir().to_owned()).into()
        } else {
            error::ErrorKind::CommandNotFound(context.command_name).into()
        }
    } else {
        error::ErrorKind::FailedToExecuteCommand(context.command_name, spawn_err).into()
    }
}

/// JBash: what the words of an `exec` ask for.
enum Exec {
    /// Only the files of the shell change.
    NoProgram,
    /// The program is the word with this index.
    Program(usize),
}

/// JBash: reads the options of `exec`. Returns `None` if this is another command, or if the builtin
/// is going to refuse an option.
fn exec_words(command: &str, args: &[CommandArg]) -> Option<Exec> {
    if command != "exec" {
        return None;
    }
    let mut index = 1;
    while let Some(CommandArg::String(word)) = args.get(index) {
        let Some(flags) = word.strip_prefix('-').filter(|flags| !flags.is_empty()) else {
            break;
        };
        index += 1;
        if flags == "-" {
            break;
        }
        let rest = flags.trim_start_matches(['c', 'l']);
        match rest.strip_prefix('a') {
            // The name is the next word.
            Some("") if index < args.len() => index += 1,
            Some("") => return None,
            Some(_) => (),
            None if rest.is_empty() => (),
            None => return None,
        }
    }
    Some(if index < args.len() {
        Exec::Program(index)
    } else {
        Exec::NoProgram
    })
}

pub(crate) async fn execute_builtin_command<SE: extensions::ShellExtensions>(
    builtin: &builtins::Registration<SE>,
    context: ExecutionContext<'_, SE>,
    args: Vec<CommandArg>,
) -> Result<ExecutionResult, error::Error> {
    // JBash: these three need the path of the present folder.
    if context.shell.working_dir() == Path::new(shell::LOST)
        && matches!(context.command_name.as_str(), "pwd" | "pushd" | "dirs")
    {
        let who = context.command_name.as_str();
        let here = context.shell.place() == Path::new(shell::LOST);
        let folder = here.then(|| shell::present_folder(who, &mut context.stderr()));
        let Some(folder) = folder.flatten() else {
            return Ok(ExecutionResult::general_error());
        };
        *context.shell.working_dir_mut() = folder;
    }

    // JBash: the builtin would forget which files are closed.
    if matches!(
        exec_words(&context.command_name, &args),
        Some(Exec::NoProgram)
    ) && (!builtin.has_fast_handler() || context.shell.is_subshell())
    {
        let mut params = context.params;
        params.give_files(context.shell);
        context.shell.settle_open_files();
        return Ok(ExecutionResult::success());
    }

    // In POSIX mode, special builtins that return errors are to be treated as fatal.
    let mark_errors_fatal = builtin.is_special() && context.shell.options().posix_mode;
    let broken_pipe = broken_pipe(context.shell);
    #[cfg(target_os = "macos")]
    let handled = context.shell.owns_process()
        && context.shell.traps().background.is_none()
        && context.shell.traps().catches_signals();

    // `export` reports this itself. As in `to_control_flow`, it ends a shell with `set -e`.
    let ends = context.command_name == "export"
        && context.shell.options().exit_on_nonzero_command_exit
        && !context.shell.options().interactive
        && args.iter().any(|arg| {
            matches!(arg, CommandArg::Assignment(assignment) if is_readonly(
                context.shell,
                assigned_name(assignment),
                env::EnvironmentLookup::Anywhere,
            ))
        });
    let count = args.len();
    let args = follow_namerefs(&context, args)?;
    let wrong = args.len() < count;
    let (mut args, refused) = refuse_readonly(&context, args)?;
    let refused = refused || wrong;
    if refused && args.len() == 1 + options(&args).count() {
        return Ok(ExecutionResult::general_error());
    }
    if args
        .iter()
        .any(|arg| matches!(arg, CommandArg::Assignment(assignment) if has_keys(assignment)))
    {
        let name = context.command_name.as_str();
        Box::pin(eval_keys(context.shell, &context.params, name, &mut args)).await?;
    }
    if context.command_name == "set" && context.shell.in_sourced_script() && sets_args(&args) {
        context.shell.note_set_args();
    }
    let result = if assigns_integer(context.shell, &context.command_name, &args) {
        Box::pin(declare_integers(builtin, context, args)).await
    } else {
        builtin.execute(context, args).await
    };
    match result {
        Ok(result) if refused && result.is_success() => Ok(ExecutionResult::general_error()),
        Ok(mut result) => {
            if ends && !result.is_success() {
                result.next_control_flow = crate::ExecutionControlFlow::ExitShell;
            }
            Ok(result)
        }
        Err(e) => {
            // Broken pipe errors should silently return the appropriate exit code
            if let Some(io_err) = e.as_io_error() {
                if io_err.kind() == std::io::ErrorKind::BrokenPipe
                    && let Some(broken_pipe) = broken_pipe
                {
                    #[cfg(target_os = "macos")]
                    if handled && !broken_pipe.is_exit() {
                        sys::unix::pending::note_broken_pipe();
                    }
                    return Ok(broken_pipe);
                }
            }

            Err(if mark_errors_fatal { e.into_fatal() } else { e })
        }
    }
}

/// JBash: returns whether `set` gets arguments for the script, not only options.
fn sets_args(args: &[CommandArg]) -> bool {
    let mut names = false;
    args.iter().skip(1).filter_map(CommandArg::as_text).any(|arg| {
        let is_option = arg.len() > 1 && arg != "--" && arg.starts_with(['-', '+']);
        let is_name = std::mem::replace(&mut names, is_option && arg.ends_with('o'));
        !is_option && !is_name
    })
}

/// JBash: returns whether the caller of the shell ignores SIGPIPE. This process always does.
pub fn caller_ignores_sigpipe() -> bool {
    #[cfg(target_os = "macos")]
    return jutils_reads::stdio::sigpipe_ignored();
    #[cfg(not(target_os = "macos"))]
    false
}

/// JBash: returns whether the script or the caller of the shell ignores SIGPIPE. Then a pipe that
/// nobody reads is an error like any other, also for the programs the shell starts.
fn ignores_sigpipe<SE: ShellExtensions>(shell: &Shell<SE>) -> bool {
    if caller_ignores_sigpipe() {
        return true;
    }
    !shell.traps().is_empty()
        && traps::TrapSignal::try_from("PIPE")
            .ok()
            .and_then(|pipe| shell.traps().get_handler(pipe))
            .is_some_and(|handler| handler.command.is_empty())
}

/// JBash: returns what a builtin ends with when nobody reads its output any more. SIGPIPE ends
/// Bash then, and with it an endless `while …; do echo …; done | head -1`. This process ignores
/// the signal, as the shell around a subshell has to go on. Without a result it's an error.
pub(crate) fn broken_pipe<SE: ShellExtensions>(shell: &Shell<SE>) -> Option<ExecutionResult> {
    if ignores_sigpipe(shell) {
        return None;
    }
    let mut result = ExecutionResult::from(ExecutionExitCode::BrokenPipe);
    // A subshell only lists the handler of its parent.
    let handled = !shell.traps().is_empty()
        && traps::TrapSignal::try_from("PIPE")
            .is_ok_and(|pipe| shell.traps().own_handler(pipe).is_some());
    if !shell.options().interactive && !handled {
        result.next_control_flow = crate::ExecutionControlFlow::ExitShell;
    }
    Some(result)
}

/// The scope a declaration builtin looks a name up in.
fn declaration_lookup(
    shell: &Shell<impl extensions::ShellExtensions>,
    name: &str,
    args: &[CommandArg],
) -> env::EnvironmentLookup {
    let creates_local = name == "local"
        || matches!(name, "declare" | "typeset")
            && shell.in_function()
            && !options(args).any(|s| s.starts_with('-') && s.contains('g'));
    if creates_local {
        env::EnvironmentLookup::OnlyInCurrent(env::EnvironmentScope::Local)
    } else {
        env::EnvironmentLookup::Anywhere
    }
}

/// JBash: refuses a new local variable with the name of a global read-only one, as Bash does.
/// Returns the arguments without it, and whether there was one.
fn refuse_readonly<SE: ShellExtensions>(
    context: &ExecutionContext<'_, SE>,
    mut args: Vec<CommandArg>,
) -> Result<(Vec<CommandArg>, bool), error::Error> {
    let shell = &*context.shell;
    let name = context.command_name.as_str();
    if !matches!(name, "local" | "declare" | "typeset")
        || !shell.in_function()
        || matches!(
            declaration_lookup(shell, name, &args),
            env::EnvironmentLookup::Anywhere
        )
        || options(&args).any(|s| s.contains(['p', 'f', 'F']))
    {
        return Ok((args, false));
    }
    let count = args.len();
    let mut index = 0;
    let first = 1 + options(&args).count();
    let mut refused = vec![];
    args.retain(|arg| {
        index += 1;
        let variable = match arg {
            CommandArg::Assignment(assignment) => assigned_name(assignment),
            CommandArg::String(word) => word,
        };
        let refuse = index > first
            && is_readonly(shell, variable, env::EnvironmentLookup::OnlyInGlobal)
            && shell
                .env()
                .get(variable)
                .is_some_and(|(scope, _)| matches!(scope, env::EnvironmentScope::Global));
        if refuse {
            refused.push(variable.clone());
        }
        !refuse
    });
    for variable in refused {
        use std::io::Write as _;
        writeln!(context.stderr(), "{name}: {variable}: readonly variable")?;
    }
    let refused = args.len() < count;
    Ok((args, refused))
}

/// JBash: refuses a name reference to what can't be a variable, and lets `export r` mean what `r`
/// stands for. Returns the arguments without the refused ones.
fn follow_namerefs<SE: ShellExtensions>(
    context: &ExecutionContext<'_, SE>,
    mut args: Vec<CommandArg>,
) -> Result<Vec<CommandArg>, error::Error> {
    use std::io::Write as _;
    let shell = &*context.shell;
    let name = context.command_name.as_str();
    let declares = matches!(name, "declare" | "typeset" | "local");
    let follows = matches!(name, "export" | "readonly") && variables::are_namerefs_used();
    if !declares && !follows {
        return Ok(args);
    }
    let of_references = declares && options(&args).any(|s| s.contains('n'));
    let first = 1 + options(&args).count();
    if of_references {
        let mut index = 0;
        let mut wrong = vec![];
        args.retain(|arg| {
            index += 1;
            let CommandArg::Assignment(ast::Assignment {
                name: ast::AssignmentName::VariableName(name),
                value: ast::AssignmentValue::Scalar(target),
                append: false,
                ..
            }) = arg
            else {
                return true;
            };
            let target = &target.value;
            let element = arithmetic::split_element(target);
            let variable = element.map_or(target.as_str(), |(name, _)| name);
            let text = if index <= first {
                return true;
            } else if !env::valid_variable_name(variable) {
                format!("`{target}': invalid variable name for name reference")
            } else if target == name && !shell.in_function() {
                format!("{name}: nameref variable self references not allowed")
            } else {
                return true;
            };
            wrong.push(text);
            false
        });
        for text in wrong {
            writeln!(context.stderr(), "{name}: {text}")?;
        }
    } else if variables::are_namerefs_used()
        && !options(&args).any(|s| s.contains(['p', 'f', 'F']))
        && let lookup @ env::EnvironmentLookup::Anywhere = declaration_lookup(shell, name, &args)
    {
        for arg in args.iter_mut().skip(first) {
            let name = match arg {
                CommandArg::String(name) => name,
                CommandArg::Assignment(ast::Assignment {
                    name:
                        ast::AssignmentName::VariableName(name)
                        | ast::AssignmentName::ArrayElementName(name, _),
                    ..
                }) => name,
            };
            *name = shell.env().name_to_add(std::mem::take(name), lookup);
        }
    }
    Ok(args)
}

/// The option words of a declaration builtin.
fn options(args: &[CommandArg]) -> impl Iterator<Item = &str> {
    args.iter().skip(1).map_while(|arg| match arg {
        CommandArg::String(s) if s.starts_with(['-', '+']) => Some(s.as_str()),
        _ => None,
    })
}

/// Whether the declaration makes its variables integers, or stops them being so.
fn integer_flag(args: &[CommandArg]) -> Option<bool> {
    options(args)
        .filter(|s| !s.starts_with("--") && s.contains('i'))
        .last()
        .map(|s| s.starts_with('-'))
}

fn has_keys(assignment: &ast::Assignment) -> bool {
    matches!(assignment.name, ast::AssignmentName::ArrayElementName(..))
        || matches!(&assignment.value, ast::AssignmentValue::Array(elements)
            if elements.iter().any(|(key, _)| key.is_some()))
}

const fn assigned_name(assignment: &ast::Assignment) -> &String {
    let (ast::AssignmentName::VariableName(name) | ast::AssignmentName::ArrayElementName(name, _)) =
        &assignment.name;
    name
}

/// JBash: evaluates the subscripts of indexed arrays that a declaration builtin assigns to.
async fn eval_keys(
    shell: &mut Shell<impl extensions::ShellExtensions>,
    params: &ExecutionParameters,
    name: &str,
    args: &mut [CommandArg],
) -> Result<(), error::Error> {
    if options(args).any(|s| s.starts_with('-') && s.contains('A')) {
        return Ok(());
    }
    let lookup = declaration_lookup(shell, name, args);
    for arg in args {
        let CommandArg::Assignment(assignment) = arg else {
            continue;
        };
        if !interp::is_indexed(shell, assigned_name(assignment), lookup) {
            continue;
        }
        if let ast::AssignmentName::ArrayElementName(_, key) = &mut assignment.name {
            interp::eval_key(shell, params, key).await?;
        }
        if let ast::AssignmentValue::Array(elements) = &mut assignment.value {
            for key in elements.iter_mut().filter_map(|(key, _)| key.as_mut()) {
                interp::eval_key(shell, params, &mut key.value).await?;
            }
        }
    }
    Ok(())
}

/// Whether a builtin assigns to an integer variable. Only the declaration builtins receive
/// assignments.
fn assigns_integer(
    shell: &Shell<impl extensions::ShellExtensions>,
    name: &str,
    args: &[CommandArg],
) -> bool {
    let mut targets = args
        .iter()
        .filter_map(|arg| match arg {
            CommandArg::Assignment(assignment) => Some(assigned_name(assignment)),
            CommandArg::String(_) => None,
        })
        .peekable();
    targets.peek().is_some()
        && integer_flag(args).unwrap_or_else(|| {
            let lookup = declaration_lookup(shell, name, args);
            targets.any(|target| is_integer(shell, target, lookup))
        })
}

fn is_integer(
    shell: &Shell<impl extensions::ShellExtensions>,
    name: &str,
    lookup: env::EnvironmentLookup,
) -> bool {
    shell
        .env()
        .get_using_policy(name, lookup)
        .is_some_and(ShellVariable::is_treated_as_integer)
}

fn is_readonly(
    shell: &Shell<impl extensions::ShellExtensions>,
    name: &str,
    lookup: env::EnvironmentLookup,
) -> bool {
    shell
        .env()
        .get_using_policy(name, lookup)
        .is_some_and(ShellVariable::is_readonly)
}

/// Runs a declaration builtin once for each variable, so that `declare -i a=2 b=a*3`
/// evaluates each value with the ones before it stored. The builtins store the values
/// they're given.
async fn declare_integers<SE: extensions::ShellExtensions>(
    builtin: &builtins::Registration<SE>,
    context: ExecutionContext<'_, SE>,
    mut args: Vec<CommandArg>,
) -> Result<ExecutionResult, error::Error> {
    let ExecutionContext {
        shell,
        command_name,
        params,
    } = context;
    let lookup = declaration_lookup(shell, &command_name, &args);
    let flag = integer_flag(&args);
    let inherits = options(&args).any(|s| s.starts_with('-') && s.contains('I'));
    let operands = args.split_off(1 + options(&args).count());
    let mut result = ExecutionResult::success();

    for mut operand in operands {
        if let CommandArg::Assignment(assignment) = &mut operand {
            let name = assigned_name(assignment);
            // The builtin refuses a readonly variable, so nothing in its value may run.
            if flag.unwrap_or_else(|| is_integer(shell, name, lookup))
                && !is_readonly(shell, name, lookup)
            {
                // A new local variable hides the outer one from its own value.
                if matches!(lookup, env::EnvironmentLookup::OnlyInCurrent(_))
                    && !inherits
                    && env::valid_variable_name(name)
                    && shell.env().get_using_policy(name, lookup).is_none()
                {
                    let value = match (&assignment.name, &assignment.value) {
                        (ast::AssignmentName::VariableName(_), ast::AssignmentValue::Scalar(_)) => {
                            ShellValue::String(String::new())
                        }
                        _ => ShellValue::Unset(ShellValueUnsetType::Untyped),
                    };
                    let mut var = ShellVariable::new(value);
                    if shell.options().export_variables_on_modification {
                        var.export();
                    }
                    shell
                        .env_mut()
                        .add(name, var, env::EnvironmentScope::Local)?;
                }
                if assignment.append
                    && let (
                        ast::AssignmentName::VariableName(name),
                        ast::AssignmentValue::Scalar(word),
                    ) = (&assignment.name, &mut assignment.value)
                {
                    let value = std::mem::take(&mut word.value);
                    word.value =
                        arithmetic::eval_appended(shell, &params, name, lookup, value).await?;
                }
                let words = match &mut assignment.value {
                    ast::AssignmentValue::Scalar(word) => vec![word],
                    ast::AssignmentValue::Array(elements) => {
                        elements.iter_mut().map(|(_, word)| word).collect()
                    }
                };
                for word in words {
                    let value = std::mem::take(&mut word.value);
                    word.value = arithmetic::eval_integer(shell, &params, value).await?;
                }
            }
        }
        let args = args.iter().cloned().chain([operand]).collect();
        let context = ExecutionContext::new(shell, command_name.clone(), params.clone());
        let this = builtin.execute(context, args).await?;
        if !this.is_success() {
            result = this;
        }
    }
    Ok(result)
}

pub(crate) async fn invoke_shell_function(
    function: functions::Registration,
    mut context: ExecutionContext<'_, impl extensions::ShellExtensions>,
    args: &[impl ToString + Sync],
) -> Result<ExecutionSpawnResult, error::Error> {
    let ast::FunctionBody(body, redirects) = &function.definition().body;
    // JBash: `f() ( … ) >file` opens its files inside of the subshell.
    let subshell = match (body, redirects) {
        (ast::CompoundCommand::Subshell(sub), Some(redirects)) => Some((&sub.list, redirects)),
        _ => None,
    };
    // JBash: a `RETURN` handler runs without the redirects of the definition.
    let without = redirects
        .is_some()
        .then(|| Box::new(context.params.clone()));

    let positional_args = args.iter().map(ToString::to_string);

    // Enter the function; it's left however its body ends, even if it's cancelled.
    let mut shell =
        context
            .shell
            .enter_function(context.command_name.as_str(), &function, positional_args)?;

    // Apply any redirects specified at function definition-time.
    // JBash: inside, as their files can be named by the arguments of the function.
    let mut failed = None;
    // JBash: as in Bash a `DEBUG` handler runs once more, in the function, with `set -T`.
    if shell.traps().handles(traps::TrapSignal::Debug) {
        let start = body.location().map(|span| span.start);
        shell.set_current_pos(start);
        let handler = shell.invoke_trap_handler(traps::TrapSignal::Debug, &context.params);
        let ended = Box::pin(handler).await?;
        failed = (!ended.is_normal_flow()).then_some(ended);
    }
    let own = redirects.iter().filter(|_| subshell.is_none());
    for redirect in own.flat_map(|redirects| &redirects.0) {
        if failed.is_some() {
            break;
        }
        let params = &mut context.params;
        let Err(err) = interp::setup_redirect(&mut shell, params, redirect).await else {
            continue;
        };
        // As in Bash the call fails, and the script goes on.
        failed = err.from_handler();
        if failed.is_none() {
            if err.ends_script() {
                return Err(leave_function(&shell, params, err));
            }
            let _ = shell.display_error(&mut params.stderr(&shell), &err);
            failed = Some(ExecutionResult::general_error());
        }
        break;
    }

    // A function executes within the current shell process and shares its caller's open files,
    // so the parameters are passed through by shared reference rather than cloned. This prevents
    // direct mutation of the caller's `ExecutionParameters` open-file table, though the function
    // may still change the shell's persistent open files via builtins (e.g. `exec`).
    let replaced = context.params.give_files(&mut shell);
    let mut lent = shell.lend_files(replaced);
    let mut result = match (failed, subshell) {
        (Some(result), _) => Ok(result),
        (None, Some((list, redirects))) => {
            let params = context.params.clone();
            Box::pin(interp::run_redirected_subshell(list, redirects, &mut shell, params)).await
        }
        (None, None) => body.execute(&mut shell, &context.params).await,
    };
    // JBash: `set -e` ends `f() ( ... )` in here, where a handler of the caller doesn't see it.
    if matches!(body, ast::CompoundCommand::Subshell(_))
        && !context.params.suppress_errexit
        && let Ok(ended) = &mut result
    {
        shell.apply_errexit_if_enabled(ended);
    }
    if shell.traps().handles(traps::TrapSignal::Return) {
        // The handler sees the status of a body without braces, too.
        if let Ok(ended) = &result
            && ended.is_normal_flow()
        {
            shell.set_last_exit_status(ended.exit_code.into());
        }
        // After a `return` the files are still those of the definition.
        let without = without.filter(|_| result.as_ref().is_ok_and(ExecutionResult::is_normal_flow));
        if without.is_some() {
            shell.give_back_files(std::mem::take(&mut lent));
        }
        let params = without.as_deref().unwrap_or(&context.params);
        result = Box::pin(shell.run_return_trap(result, params)).await;
    }

    // Leave the function: pop its frame and its local variables.
    drop(shell);

    // Get the actual execution result from the body of the function.
    let result = result.map_err(|err| leave_function(context.shell, &context.params, err));
    context.shell.give_back_files(lent);
    let result = result?;
    Ok(end_function(result)?.into())
}

/// Reports an error that ends a function, or a command with redirections, where its own output
/// goes.
pub(crate) fn leave_function(
    shell: &Shell<impl ShellExtensions>,
    params: &ExecutionParameters,
    err: error::Error,
) -> error::Error {
    let _ = shell.display_error(&mut params.stderr(shell), &err);
    err.into_unwinding()
}

/// Turns the result of a function's body into the result of its call.
pub(crate) fn end_function(mut result: ExecutionResult) -> Result<ExecutionResult, error::Error> {
    match result.next_control_flow {
        ExecutionControlFlow::ReturnFromFunctionOrScript => {
            // It's now been handled.
            result.next_control_flow = ExecutionControlFlow::Normal;
        }
        _ => {}
    }

    Ok(result)
}

// Only JBash's one-word literal writers, with no expansion, options or hooks.
pub(crate) fn literal_writer<SE: ShellExtensions>(
    shell: &Shell<SE>,
    name: &str,
    word: &str,
) -> Option<builtins::Registration<SE>> {
    if word.starts_with('-') || word.len() > 4095 || !crate::literal::literal(word.as_bytes()) {
        return None;
    }
    writer(shell, name)
}

fn writer<SE: ShellExtensions>(
    shell: &Shell<SE>,
    name: &str,
) -> Option<builtins::Registration<SE>> {
    let o = shell.options();
    if !matches!(name, "echo" | "printf")
        || o.interactive
        || o.posix_mode
        || o.expand_aliases
        || o.enable_debugger
        || o.print_commands_and_arguments
        || o.print_shell_input_lines
        || o.do_not_execute_commands
        || shell.funcs().get(name).is_some()
        || shell.aliases().contains_key(name)
        || !shell.traps().is_empty()
    {
        return None;
    }
    let builtin = shell.builtins().get(name)?;
    builtin.has_fast_handler().then(|| builtin.clone())
}

// Exactly one double-quoted word. Only ordinary scalar reads are independent
// of the subshell. Leave escapes, nested syntax and special parameters to it.
fn quoted_field(
    shell: &Shell<impl extensions::ShellExtensions>,
    word: &str,
    out: &mut String,
) -> Option<()> {
    let mut rest = word.strip_prefix('"')?.strip_suffix('"')?;
    if rest.contains(['"', '\\', '`', '\r', '\0']) {
        return None;
    }
    while let Some((prefix, after)) = rest.split_once('$') {
        let (key, tail) = crate::expansion::split_name(after)?;
        if !env::valid_variable_name(key) || crate::hot::special(key) {
            return None;
        }
        let value = crate::expansion::string_parameter(shell, key)?;
        if out.len() + prefix.len() + value.len() > 4095 {
            return None;
        }
        out.push_str(prefix);
        out.push_str(value);
        rest = tail;
    }
    if out.len() + rest.len() > 4095 {
        return None;
    }
    out.push_str(rest);
    Some(())
}

pub(crate) fn quoted_output(
    shell: &Shell<impl extensions::ShellExtensions>,
    command: &str,
) -> Option<String> {
    if !shell.options().fuse_pipelines {
        return None;
    }
    let (name, args) = command.split_once(' ')?;
    let (words, separator, newline) = match name {
        "echo" => (args, None, true),
        "printf" => {
            let (fmt, words) = args.split_once(' ')?;
            let fmt = match fmt.as_bytes().first()? {
                b'\'' => fmt.strip_prefix('\'')?.strip_suffix('\'')?,
                b'"' => fmt.strip_prefix('"')?.strip_suffix('"')?,
                _ if fmt == "%s" => fmt,
                _ => return None,
            };
            let newline = fmt.ends_with("\\n");
            let fmt = fmt.strip_suffix("\\n").unwrap_or(fmt);
            let Some(tail) = fmt.strip_prefix("%s") else {
                if !fmt.contains('d') {
                    return None;
                }
                let mut value = String::new();
                quoted_field(shell, words, &mut value)?;
                let mut output = crate::hot::decimal_output(fmt, &value)?;
                writer(shell, name)?;
                if newline {
                    output.push('\n');
                }
                return Some(output);
            };
            let separator = if tail.is_empty() {
                None
            } else {
                let sep = tail.strip_suffix("%s")?;
                if sep.len() > 4095 || !crate::literal::literal(sep.as_bytes()) {
                    return None;
                }
                Some(sep)
            };
            (words, separator, newline)
        }
        _ => return None,
    };
    let mut out = String::new();
    if let Some(sep) = separator {
        // Exactly two arguments. Missing or extra arguments change printf's
        // format reuse and padding behavior.
        let (left, right) = words.split_at(words.find("\" \"")? + 1);
        quoted_field(shell, left, &mut out)?;
        out.push_str(sep);
        quoted_field(shell, right.strip_prefix(' ')?, &mut out)?;
    } else {
        quoted_field(shell, words, &mut out)?;
    }
    if name == "echo" && (out.starts_with('-') || out.contains('\\')) {
        return None;
    }
    writer(shell, name)?;
    if newline {
        out.push('\n');
    }
    Some(out)
}

pub(crate) async fn invoke_command_in_subshell_and_get_output(
    shell: &mut Shell<impl extensions::ShellExtensions>,
    parent_params: &ExecutionParameters,
    s: String,
) -> Result<String, error::Error> {
    // An unquoted parameter can use the literal writer only if it remains one
    // plain word. In particular, let the interpreter handle echo options and globs.
    let simple = s.strip_prefix("echo $").and_then(|name| {
        if crate::hot::special(name) || !env::valid_variable_name(name) {
            return None;
        }
        let value = crate::expansion::string_parameter(shell, name)?;
        (shell.ifs() == " \t\n").then_some(("echo", value))
    });
    let literal = simple
        .or_else(|| s.split_once(' '))
        .and_then(|(name, word)| {
            literal_writer(shell, name, word)?;
            Some(if name == "echo" {
                format!("{word}\n")
            } else {
                word.to_owned()
            })
        });
    if let Some(output) = literal.or_else(|| quoted_output(shell, &s)) {
        // Keep descriptor exhaustion observable, even when no reader task is needed.
        crate::quick::check_pipe()?;
        shell.set_last_exit_status(0);
        return Ok(output);
    }

    // Instantiate a subshell to run the command in.
    shell.jobs_mut().refresh();
    let mut subshell = shell.clone();

    // Command substitutions don't inherit errexit by default. Only inherit it when
    // command_subst_inherits_errexit is enabled, otherwise disable errexit in the subshell.
    if !shell.options().command_subst_inherits_errexit {
        subshell.options_mut().exit_on_nonzero_command_exit = false;
    }

    // Get our own set of parameters we can customize and use.
    let mut params = parent_params.clone();
    params.process_group_policy = ProcessGroupPolicy::SameProcessGroup;
    // JBash: as in Bash 5.3 a condition holds here for the handlers, too.
    params.errexit_off = params.suppress_errexit;

    let parse_result = subshell.parse_string(s);
    if let Ok(program) = &parse_result
        && let Some(redir) = try_unwrap_bare_input_redir_program(program)
    {
        // $(<file) needs no output pipe. Opening or reading a FIFO can still block.
        let redir = redir.clone();
        let read = shell
            .task_spawner()
            .spawn_blocking(async move {
                interp::setup_redirect(&mut subshell, &mut params, &redir).await?;
                std::io::read_to_string(params.stdin(&subshell)).map_err(error::Error::from)
            })
            .await;
        return match read.await? {
            Ok(output) => {
                shell.set_last_exit_status(0);
                Ok(output)
            }
            Err(err)
                if matches!(
                    err.kind(),
                    ErrorKind::RedirectionFailure(..) | ErrorKind::InvalidRedirection
                ) =>
            {
                let _ = shell.display_error(&mut parent_params.stderr(shell), &err);
                shell.set_last_exit_status(1);
                Ok(String::new())
            }
            // JBash: a folder, for example. As the Bash of macOS it says nothing.
            Err(err) if matches!(err.kind(), ErrorKind::IoError(err) if err.raw_os_error().is_some()) =>
            {
                shell.set_last_exit_status(1);
                Ok(String::new())
            }
            Err(err) => Err(err),
        };
    }

    // Set up pipe so we can read the output.
    let (reader, writer) = sys::pipes::pipe()?;
    params.set_fd(OpenFiles::STDOUT_FD, writer.into());

    let mut async_reader = sys::async_pipe::AsyncPipeReader::new(reader)?;

    // The command may block writing to the pipe (e.g., a builtin writing more than the
    // pipe's buffer holds), so don't run it on a thread that drives the runtime's I/O:
    // that thread must stay free to deliver readiness to the reader below.
    #[cfg(target_os = "macos")]
    let _waiting = sys::tasks::wait_for_next();
    params.give_files(&mut subshell);
    let cmd_join_handle = shell
        .task_spawner()
        .spawn_blocking(async move {
            let parse_result = match parse_result {
                // There's one list for each line. As in `( )` an error ends all of them.
                Ok(program)
                    if program.complete_commands.len() > 1
                        || program.complete_commands.iter().any(interp::needs_process) =>
                {
                    let lines = program.complete_commands.into_iter();
                    let list = ast::CompoundList(lines.flat_map(|list| list.0).collect());
                    return interp::run_subshell(&list, subshell, params).await;
                }
                parsed => parsed,
            };
            let result = subshell
                .run_parsed_result(parse_result, &crate::SourceInfo::from("main"), &params)
                .await?;
            Ok::<_, error::Error>(subshell.leave_subshell(Ok(result), &params).await)
        })
        .await;

    let output_str = async_reader.read_to_string().await?;

    // Now observe the command's completion.
    let run_result = cmd_join_handle.await?;
    let cmd_result = run_result?;

    // Store the status.
    shell.set_last_exit_status(cmd_result.exit_code.into());

    // Note: $_ is naturally isolated from the parent because we cloned the
    // shell to run the substitution.

    Ok(output_str)
}

// Detects a subshell command that consists solely of a single input redirection
// (e.g., "< file"), returning the IoRedirect when present.
fn try_unwrap_bare_input_redir_program(program: &ast::Program) -> Option<&ast::IoRedirect> {
    // We're looking for exactly one complete command...
    let [complete] = program.complete_commands.as_slice() else {
        return None;
    };

    // ...a single list item...
    let ast::CompoundList(items) = complete;
    let [item] = items.as_slice() else {
        return None;
    };

    // ...with a single pipeline (no && or || chaining)...
    let and_or = &item.0;
    if !and_or.additional.is_empty() {
        return None;
    }

    // ...not negated...
    let pipeline = &and_or.first;
    if pipeline.bang {
        return None;
    }

    // ...with a single command in the pipeline...
    let [ast::Command::Simple(simple_cmd)] = pipeline.seq.as_slice() else {
        return None;
    };

    // ...with no program word/name and no suffix...
    if simple_cmd.word_or_name.is_some() || simple_cmd.suffix.is_some() {
        return None;
    }

    // ...and exactly one prefix containing an I/O redirect...
    let prefix = simple_cmd.prefix.as_ref()?;
    let [ast::CommandPrefixOrSuffixItem::IoRedirect(redir)] = prefix.0.as_slice() else {
        return None;
    };

    // ...that is a file input redirection to a filename or `<( )`, targeting stdin.
    match redir {
        ast::IoRedirect::File(
            fd,
            ast::IoFileRedirectKind::Read,
            ast::IoFileRedirectTarget::Filename(..)
            | ast::IoFileRedirectTarget::ProcessSubstitution(ast::ProcessSubstitutionKind::Read, _),
        ) if fd.is_none_or(|fd| fd == openfiles::OpenFiles::STDIN_FD) => Some(redir),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assignment(name: ast::AssignmentName, value: &str, append: bool) -> CommandArg {
        CommandArg::Assignment(ast::Assignment {
            name,
            value: ast::AssignmentValue::Scalar(ast::Word::new(value)),
            append,
            loc: crate::SourceSpan::default(),
        })
    }

    #[test]
    fn a_word_converts_to_itself() {
        assert_eq!(String::from(CommandArg::from("a b")), "a b");
        assert_eq!(String::from(CommandArg::from(&String::from("x"))), "x");
        assert_eq!(String::from(CommandArg::from(String::new())), "");
    }

    #[test]
    fn an_assignment_converts_to_its_text() {
        let name = || ast::AssignmentName::VariableName("x".to_owned());
        assert_eq!(String::from(assignment(name(), "1 2", false)), "x=1 2");
        assert_eq!(String::from(assignment(name(), "1", true)), "x+=1");
        assert_eq!(String::from(assignment(name(), "", false)), "x=");

        let element = ast::AssignmentName::ArrayElementName("a".to_owned(), "1".to_owned());
        assert_eq!(String::from(assignment(element, "v", false)), "a[1]=v");
    }

    #[test]
    fn conversion_matches_display() {
        let args = [
            CommandArg::from("w"),
            assignment(ast::AssignmentName::VariableName("x".to_owned()), "1", true),
        ];
        for arg in args {
            assert_eq!(arg.to_string(), String::from(arg));
        }
    }
}
