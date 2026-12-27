use brush_core::{
    Error, ExecutionContext, ExecutionControlFlow, ExecutionResult, ShellExtensions,
    builtins::{Builtin, ContentOptions, ContentType, Invocation, ParseArgs, UsageError},
};
use std::io::Write;

/// Leaves a loop, or goes on with its next round.
pub struct Loops(Vec<String>);

impl ParseArgs for Loops {
    fn content(name: &str, kind: ContentType, _: &ContentOptions) -> Result<String, Error> {
        Ok(match kind {
            ContentType::ShortUsage => format!("{name}: {name} [n]\n"),
            _ => format!(
                "{name} - {} for, while, or until loops.\n\n    {name} [n]\n",
                if name == "break" { "Exit" } else { "Resume" }
            ),
        })
    }

    fn parse(invocation: Invocation<'_>) -> Result<Self, UsageError> {
        let args = invocation.into_args().into_iter().map(String::from);
        Ok(Self(args.collect()))
    }
}

impl<SE: ShellExtensions> Builtin<SE> for Loops {
    type Error = Error;

    async fn execute(self, ctx: ExecutionContext<'_, SE>) -> Result<ExecutionResult, Error> {
        let name = ctx.command_name.as_str();
        let mut stderr = ctx.stderr();
        let loops = ctx.shell.loops();
        if loops == 0 {
            writeln!(
                stderr,
                "{name}: only meaningful in a `for', `while', or `until' loop"
            )?;
            return Ok(ExecutionResult::success());
        }
        let args = match self.0.as_slice() {
            [first, rest @ ..] if first == "--" => rest,
            all => all,
        };
        let exit = |status| {
            let mut result = ExecutionResult::new(status);
            result.next_control_flow = ExecutionControlFlow::ExitShell;
            Ok(result)
        };
        let mut result = ExecutionResult::success();
        let mut leave = name == "break";
        let count = match args {
            [] => 1,
            [count] => match count.trim().parse::<i64>() {
                Ok(count) => count,
                Err(_) => {
                    writeln!(stderr, "{name}: {count}: numeric argument required")?;
                    return exit(128);
                }
            },
            _ => {
                writeln!(stderr, "{name}: too many arguments")?;
                return exit(1);
            }
        };
        let count = match usize::try_from(count) {
            Ok(count @ 1..) => count.min(loops),
            // Bash leaves all loops then, also for `continue`.
            _ => {
                writeln!(stderr, "{name}: {count}: loop count out of range")?;
                result = ExecutionResult::general_error();
                leave = true;
                loops
            }
        };
        let levels = count - 1;
        result.next_control_flow = if leave {
            ExecutionControlFlow::BreakLoop { levels }
        } else {
            ExecutionControlFlow::ContinueLoop { levels }
        };
        Ok(result)
    }
}
