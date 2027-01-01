mod cd;
mod cli;
mod clock;
mod condition;
mod core;
mod disown;
mod exec;
mod jobs;
mod kill;
mod limits;
mod loops;
mod numbers;
mod path;
mod printf;
mod read;
mod script;
mod session;
mod unset;
mod wait;

use brush_builtins::{BuiltinSet, ShellBuilderExt};
use brush_core::{ErrorKind, ProfileLoadBehavior, RcLoadBehavior, Shell};
use brush_interactive::{InteractiveShell, MinimalInputBackend, ShellRef, VtInputBackend};
use std::{
    env,
    io::{self, IsTerminal, Write as _},
    path::PathBuf,
    process::ExitCode,
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

fn main() -> ExitCode {
    // Never evaluate startup code or import functions with elevated credentials.
    if nix::unistd::getuid() != nix::unistd::geteuid()
        || nix::unistd::getgid() != nix::unistd::getegid()
    {
        eprintln!("jbash: refusing mismatched real and effective IDs");
        return ExitCode::FAILURE;
    }
    let args = match cli::parse() {
        Ok(Some(args)) => args,
        Ok(None) => return ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("jbash: {e}");
            return 2.into();
        }
    };
    match run(args) {
        Ok(code) => code.into(),
        Err(err) => {
            let failed = err.downcast_ref::<brush_core::Error>().map(|e| e.kind());
            if let Some(ErrorKind::FailedSourcingFile(path, cause)) = failed {
                let text = cause.to_string();
                let reason = text.split(" (os error").next().unwrap_or_default();
                eprintln!("jbash: {}: {reason}", path.display());
                return if cause.kind() == io::ErrorKind::NotFound {
                    127
                } else {
                    126
                }
                .into();
            }
            eprintln!("jbash: {err}");
            ExitCode::FAILURE
        }
    }
}

fn run(args: cli::Args) -> Result<u8> {
    let mut plain = !args.login && !args.interactive && !args.posix && args.flags.is_empty();
    for (key, value) in env::vars_os() {
        let key = key.to_str().ok_or("environment must be UTF-8")?;
        value.to_str().ok_or("environment must be UTF-8")?;
        if matches!(
            key,
            "BASH_ENV" | "ENV" | "SHELLOPTS" | "BASHOPTS" | "POSIXLY_CORRECT"
        ) || key.starts_with("BASH_FUNC_")
        {
            plain = false;
        }
    }
    // Only this call reads its setup file. Without the variable, nothing it starts does.
    let setup = env::var_os("JBASH_ENV");
    if setup.is_some() {
        // SAFETY: no other thread is running yet.
        unsafe { env::remove_var("JBASH_ENV") };
    }
    let setup = setup
        .filter(|path| !path.is_empty() && args.command.is_some())
        .map(PathBuf::from);
    plain &= setup.is_none();
    // Standalone commands with no observable shell state can skip interpreter setup.
    if plain && let Some(text) = args.command.as_deref() {
        match text.trim_matches([' ', '\t', '\n']) {
            "" | ":" | "true" => return Ok(0),
            "false" => return Ok(1),
            command if command.starts_with("printf ") || command.starts_with("echo ") => {
                if let Some(result) = printf::standalone(command, &args.params) {
                    return match result {
                        Err(e)
                            if e.kind() == io::ErrorKind::BrokenPipe
                                && !brush_core::commands::caller_ignores_sigpipe() =>
                        {
                            Ok(141)
                        }
                        other => Ok(other?),
                    };
                }
            }
            _ => (),
        }
    }
    brush_core::traps::unblock_sigchld();
    brush_core::background::with_shell_stack(move || interpret(args, setup))?
}

fn interpret(args: cli::Args, setup: Option<PathBuf>) -> Result<u8> {
    if !args.interactive && !args.flags.is_empty() {
        let mut opts = brush_core::options::RuntimeOptions {
            posix_mode: args.posix,
            extended_globbing: true,
            ..Default::default()
        };
        for (flag, value) in &args.flags {
            flag.set(&mut opts, *value);
        }
        if opts.do_not_execute_commands {
            let mut syntax: Shell = Shell::default();
            *syntax.options_mut() = opts;
            let parsed = if let Some(command) = &args.command {
                syntax.parse_command_string(command, &mut io::stderr())
            } else if let Some(path) = &args.script {
                let file = std::fs::File::open(path).map_err(|e| {
                    brush_core::Error::from(ErrorKind::FailedSourcingFile(path.into(), e))
                })?;
                syntax.parse(file)
            } else {
                syntax.parse(io::stdin().lock())
            };
            if let Err(error) = parsed {
                eprintln!("jbash: {error}");
                return Ok(2);
            }
            return Ok(0);
        }
    }
    let build = || {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            // Room for deep functions in subshells and pipelines.
            .thread_stack_size(256 << 20)
            .build()
    };
    let runtime = if args.session {
        build()?
    } else {
        brush_core::background::with_processes(build)?
    };
    let result = runtime.block_on(execute(args, setup));
    runtime.shutdown_background();
    result
}

async fn execute(mut args: cli::Args, setup: Option<PathBuf>) -> Result<u8> {
    if args.interactive {
        brush_core::traps::handle_ignored_signals();
    }
    let stdin = args.script.is_none() && args.command.is_none();
    let mut shell = Shell::builder()
        .shell_name(args.name.clone())
        .shell_version(env!("CARGO_PKG_VERSION").into())
        .shell_product_display_str(cli::VERSION.into())
        .command_string_mode(args.command.is_some())
        .read_commands_from_stdin(stdin)
        .interactive(args.interactive)
        .login(args.login)
        .posix(args.posix)
        .no_editing(args.no_editing)
        .profile(ProfileLoadBehavior::Skip)
        .rc(RcLoadBehavior::Skip)
        .shell_args(if args.script.is_none() {
            std::mem::take(&mut args.params)
        } else {
            vec![]
        })
        .default_builtins(BuiltinSet::BashMode)
        .builtin(
            "wait",
            brush_core::builtins::Registration::of::<wait::Wait>(),
        )
        .builtin(
            "kill",
            brush_core::builtins::Registration::of::<kill::Kill>(),
        )
        .builtin(
            "break",
            brush_core::builtins::Registration::of::<loops::Loops>(),
        )
        .builtin(
            "continue",
            brush_core::builtins::Registration::of::<loops::Loops>(),
        )
        .builtin(
            ".",
            brush_core::builtins::Registration::of::<path::Dot>().special(),
        )
        .builtin(
            "source",
            brush_core::builtins::Registration::of::<path::Dot>().special(),
        )
        .builtin(
            "disown",
            brush_core::builtins::Registration::of::<disown::Disown>(),
        )
        .builtin(
            "exec",
            brush_core::builtins::Registration::of::<exec::Exec>().special(),
        )
        .builtin(
            "jobs",
            brush_core::builtins::Registration::of::<jobs::Jobs>(),
        )
        .builtin(
            "umask",
            brush_core::builtins::Registration::of::<limits::Umask>(),
        )
        .builtin(
            "ulimit",
            brush_core::builtins::Registration::of::<limits::Ulimit>(),
        )
        .build()
        .await?;
    for name in ["test", "["] {
        if let Some(builtin) = shell.builtins_mut().get_mut(name) {
            builtin.set_fast(|context, args| condition::evaluate(context, args).map(Ok));
        }
    }
    if let Some(builtin) = shell.builtins_mut().get_mut("printf") {
        printf::Printf::wrap(builtin);
        builtin.set_fast(|ctx, args| printf::strings(ctx, args).map(|r| r.map_err(Into::into)));
    }
    if let Some(builtin) = shell.builtins_mut().get_mut("read") {
        read::Read::wrap(builtin);
    }
    if let Some(builtin) = shell.builtins_mut().get_mut("hash") {
        builtin.set_fast(path::hash_again);
    }
    for name in ["mapfile", "readarray"] {
        if let Some(builtin) = shell.builtins_mut().get_mut(name) {
            read::MapFile::wrap(builtin);
        }
    }
    if let Some(builtin) = shell.builtins_mut().get_mut("echo") {
        builtin.set_fast(|ctx, args| printf::echo(ctx, args).map(|r| r.map_err(Into::into)));
    }
    if let Some(builtin) = shell.builtins_mut().get_mut("cd") {
        builtin.set_fast(cd::cd);
    }
    if let Some(builtin) = shell.builtins_mut().get_mut("pwd") {
        builtin.set_fast(cd::pwd);
    }
    if let Some(builtin) = shell.builtins_mut().get_mut("unset") {
        builtin.set_fast(unset::unset);
    }
    if args.login
        && let Some(exit) = shell.builtins().get("exit").cloned()
        && let Some(logout) = shell.builtins_mut().get_mut("logout")
    {
        *logout = exit;
    }
    numbers::Numbers::wrap(&mut shell);
    if let Some(builtin) = shell.builtins_mut().get_mut("shift") {
        // As in Bash it fails with 1 if there are fewer arguments.
        builtin.set_fast(|context, args| {
            let count = match args {
                [_] => 1,
                [_, count] => count.to_string().parse().ok()?,
                _ => return None,
            };
            if context.shell.current_shell_args().len() < count {
                return Some(Ok(1));
            }
            context.shell.current_shell_args_mut().drain(..count);
            Some(Ok(0))
        });
    }
    for name in [":", "true", "false"] {
        if let Some(builtin) = shell.builtins_mut().get_mut(name) {
            builtin.set_fast(|context, args| {
                (args.len() == 1).then_some(Ok(u8::from(context.command_name == "false")))
            });
        }
    }
    // It would stop the process, with nobody there to let it go on.
    if let Some(builtin) = shell.builtins_mut().get_mut("suspend") {
        builtin.set_fast(|context, args| {
            (args.len() == 1 && !context.shell.options().enable_job_control)
                .then(|| refuse(context, "cannot suspend: no job control"))
        });
    }
    if !args.login
        && let Some(builtin) = shell.builtins_mut().get_mut("logout")
    {
        builtin.set_fast(|context, _| Some(refuse(context, "not login shell: use `exit'")));
    }
    for (option, value) in &args.flags {
        option.set(shell.options_mut(), *value);
    }
    if let Some(code) = startup(&mut shell, &args).await? {
        return Ok(code);
    }
    if let Some(path) = setup {
        // The command relies on this file, so one that is missing or invalid ends the call.
        let file = std::fs::File::open(&path)
            .map_err(|e| brush_core::Error::from(ErrorKind::FailedSourcingFile(path.clone(), e)))?;
        if path.is_file()
            && let Err(error) = shell.parse(file)
        {
            eprintln!("jbash: {}: {error}", path.display());
            return Ok(2);
        }
        if source(&mut shell, path, true).await? {
            return Ok(shell.last_exit_status());
        }
    }
    shell.options_mut().fuse_pipelines = args.fuse && !args.interactive;
    if args.session {
        return session::serve(shell, args).await;
    }
    if args.command.is_some() || args.script.is_some() {
        let run = async {
            match (args.command, args.script) {
                (Some(command), _) => shell.run_dash_c_command(command).await,
                (_, Some(script)) => shell.run_script(script, args.params.into_iter()).await,
                _ => unreachable!(),
            }
        };
        return Ok(match unless_ended(run).await {
            Ok(result) => {
                shell.finish_jobs().await?;
                result?.exit_code.into()
            }
            Err(signal) => {
                shell.end_by_signal(signal).await?;
                128 + u8::try_from(signal)?
            }
        });
    }
    if !args.interactive && !io::stdin().is_terminal() {
        match unless_ended(script::run(&mut shell)).await {
            Ok(result) => {
                shell.finish_jobs().await?;
                result?;
            }
            Err(signal) => shell.end_by_signal(signal).await?,
        }
        return Ok(shell.last_exit_status());
    }
    let interactive = args.interactive;
    let shell = ShellRef::new(tokio::sync::Mutex::new(shell));
    let opts = Default::default();
    if args.interactive && !args.no_editing && io::stdin().is_terminal() {
        let mut editor = VtInputBackend::default();
        InteractiveShell::new(&shell, &mut editor, &opts)?
            .run_interactively()
            .await?;
    } else {
        let run = async {
            if io::stdin().is_terminal() {
                let mut input = MinimalInputBackend;
                let mut reader = InteractiveShell::new(&shell, &mut input, &opts)?;
                reader.run_interactively().await
            } else {
                let mut input = script::Script;
                let mut reader = InteractiveShell::new(&shell, &mut input, &opts)?;
                reader.run_interactively().await
            }
        };
        if interactive {
            run.await?;
        } else {
            match unless_ended(run).await {
                Ok(result) => {
                    shell.lock().await.finish_jobs().await?;
                    result?;
                }
                Err(signal) => shell.lock().await.end_by_signal(signal).await?,
            }
        }
    }
    Ok(shell.lock().await.last_exit_status())
}

/// Says why a builtin can't do its work here.
fn refuse(
    context: &brush_core::ExecutionContext<'_, brush_core::extensions::DefaultShellExtensions>,
    why: &str,
) -> std::result::Result<u8, brush_core::Error> {
    writeln!(context.stderr(), "{}: {why}", context.command_name)?;
    Ok(1)
}

/// Runs the shell, unless a signal ends it before and it has an `EXIT` handler to run. Then
/// that signal's number is the error.
async fn unless_ended<T>(run: impl Future<Output = T>) -> std::result::Result<T, i32> {
    tokio::select! {
        biased;
        signal = brush_core::traps::ended_by_signal() => Err(signal),
        result = run => Ok(result),
    }
}

async fn startup(shell: &mut Shell, args: &cli::Args) -> Result<Option<u8>> {
    let params = shell.default_exec_params();
    let mut files = Vec::new();
    let posix = shell.options().posix_mode;
    if args.login && !args.no_profile {
        files.push(PathBuf::from("/etc/profile"));
        if let Some(home) = env::var_os("HOME").map(PathBuf::from)
            && let Some(profile) = [".bash_profile", ".bash_login", ".profile"]
                .iter()
                .map(|name| home.join(name))
                .find(|p| p.is_file())
        {
            files.push(profile);
        }
    } else if args.interactive && !args.login && !args.no_rc && !posix {
        files.extend(
            args.rc
                .clone()
                .or_else(|| env::var_os("HOME").map(|h| PathBuf::from(h).join(".bashrc"))),
        );
    }
    let env_file = match (args.interactive, posix) {
        (false, false) => Some("BASH_ENV"),
        (true, true) => Some("ENV"),
        _ => None,
    };
    for path in files {
        if source(shell, path, false).await? {
            return Ok(Some(shell.last_exit_status()));
        }
    }
    if let Some(value) = env_file
        .and_then(|name| shell.env_str(name))
        .filter(|p| !p.is_empty())
        .map(|p| p.into_owned())
    {
        let path = shell.basic_expand_string(&params, value).await?;
        if source(shell, path.into(), false).await? {
            return Ok(Some(shell.last_exit_status()));
        }
    }
    if args.interactive {
        // History location may have changed in the startup files.
        shell
            .load_config(&ProfileLoadBehavior::Skip, &RcLoadBehavior::Skip)
            .await?;
    }
    Ok(None)
}

/// Runs a file before the command. Returns whether it has ended the shell.
async fn source(shell: &mut Shell, path: PathBuf, required: bool) -> Result<bool> {
    let mut params = shell.default_exec_params();
    params.process_group_policy = brush_core::ProcessGroupPolicy::SameProcessGroup;
    params.at_start = true;
    match shell
        .source_script(path, std::iter::empty::<String>(), &params)
        .await
    {
        Ok(r) if r.is_exit() => {
            shell.on_exit().await?;
            Ok(true)
        }
        // As in Bash, the shell starts without a file that it can't read.
        Err(ref e) if !required && let ErrorKind::FailedSourcingFile(_, cause) = e.kind() => {
            if cause.kind() != io::ErrorKind::NotFound {
                let _ = shell.display_error(&mut params.stderr(shell), e);
            }
            Ok(false)
        }
        Err(e) => Err(e.into()),
        _ => Ok(false),
    }
}
