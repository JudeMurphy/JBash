use brush_core::{
    Error, ErrorKind, ExecutionContext, ExecutionExitCode, ExecutionResult, ShellExtensions,
    builtins::Builtin,
    commands::{self, ProgramEnvironment, ShellForCommand, SimpleCommand},
    extensions::ProcessLauncher as _,
};
use std::io;

/// Put a program in the place of the shell.
#[derive(winnow_args::Args)]
#[arg(disable_help_short, disable_version_flag, disable_help_subcommand)]
pub struct Exec {
    /// Start it without any variables.
    #[arg(short = 'c')]
    empty: bool,
    /// Put a dash in front of its name, as `login` does.
    #[arg(short = 'l')]
    login: bool,
    /// The name it gets as its argument zero.
    #[arg(short = 'a', value_name = "NAME", allow_hyphen_values)]
    name: Option<String>,
    /// The program and its arguments.
    #[arg(positional, double_dash = "automatic")]
    args: Vec<String>,
}

brush_winnow_args_adapter::impl_parse_args!(Exec);

impl<SE: ShellExtensions> Builtin<SE> for Exec {
    type Error = Error;

    async fn execute(self, ctx: ExecutionContext<'_, SE>) -> Result<ExecutionResult, Error> {
        // Brush core handles `exec` without a program itself, since only it knows closed files.
        let Some(program) = self.args.first() else {
            return Ok(ExecutionResult::success());
        };
        let name = self.name.as_ref().unwrap_or(program);
        let name = if self.login {
            format!("-{name}")
        } else {
            name.clone()
        };
        let env = if self.empty {
            ProgramEnvironment::Empty
        } else {
            ProgramEnvironment::Exported
        };

        // A subshell shares this process with its parent, so its program is a child. Brush core
        // ends the subshell afterwards.
        if ctx.shell.is_subshell() {
            let mut command = SimpleCommand::new(
                ShellForCommand::ParentShell(ctx.shell),
                ctx.params,
                program.clone(),
                self.args.iter().map(Into::into),
            );
            command.only_programs = true;
            command.argv0 = (self.login || self.name.is_some()).then_some(name);
            command.env = env;
            return Ok(command.execute().await?.wait().await?.into());
        }

        let Some(path) = ctx.shell.resolve_external_command(program) else {
            return Ok(ExecutionExitCode::NotFound.into());
        };
        let request = commands::compose_launch_request(&ctx, &path, &name, &self.args[1..], env);
        let failed = ctx.shell.process_launcher().exec(request);
        if failed.kind() == io::ErrorKind::NotFound {
            Ok(ExecutionExitCode::NotFound.into())
        } else {
            Err(ErrorKind::from(failed).into())
        }
    }
}
