//! `shift`, `return` and `exit` with something else than one number.
use brush_core::{
    CommandArg, Error, ExecutionContext, ExecutionControlFlow, ExecutionResult, Shell,
    builtins::{
        Builtin, ContentOptions, ContentType, Invocation, ParseArgs, Registration, UsageError,
    },
    extensions::DefaultShellExtensions,
};
use std::{io::Write as _, sync::OnceLock};

type General = (&'static str, Registration<DefaultShellExtensions>);

static GENERAL: OnceLock<Vec<General>> = OnceLock::new();

fn general(name: &str) -> &'static Registration<DefaultShellExtensions> {
    let mut all = GENERAL.get().into_iter().flatten();
    let found = all.find(|(known, _)| *known == name);
    &found.expect("only these three are wrapped").1
}

/// Checks the argument before the general builtin gets it. That one goes on with the script after
/// two of them, and with the function after `return x`.
pub struct Numbers(Vec<String>);

impl Numbers {
    /// Puts the checks in front of the general builtins.
    pub fn wrap(shell: &mut Shell) {
        let all = ["shift", "return", "exit"].into_iter().filter_map(|name| {
            let builtin = shell.builtins_mut().get_mut(name)?;
            let own = Registration::of::<Self>().special();
            Some((name, std::mem::replace(builtin, own)))
        });
        let _ = GENERAL.set(all.collect());
    }
}

impl ParseArgs for Numbers {
    fn content(name: &str, kind: ContentType, options: &ContentOptions) -> Result<String, Error> {
        general(name).content(name, kind, options)
    }

    fn parse(invocation: Invocation<'_>) -> Result<Self, UsageError> {
        let args = invocation.into_args().into_iter();
        Ok(Self(args.map(String::from).collect()))
    }
}

impl Builtin<DefaultShellExtensions> for Numbers {
    type Error = Error;

    async fn execute(self, ctx: ExecutionContext<'_>) -> Result<ExecutionResult, Error> {
        let name = ctx.command_name.clone();
        let mut args = self.0;
        if args.first().is_some_and(|first| first == "--") {
            args.remove(0);
        }
        if args.len() > 1 {
            writeln!(ctx.stderr(), "{name}: too many arguments")?;
            let mut result = ExecutionResult::general_error();
            result.next_control_flow = ExecutionControlFlow::ExitShell;
            return Ok(result);
        }
        if let [number] = args.as_mut_slice()
            && number != "--help"
        {
            match number.trim().parse::<i64>() {
                // Only the last byte of a status counts.
                Ok(status) if name != "shift" => *number = (status & 0xff).to_string(),
                Ok(count)
                    if usize::try_from(count)
                        .is_ok_and(|count| count > ctx.shell.current_shell_args().len()) =>
                {
                    return Ok(ExecutionResult::general_error());
                }
                Ok(count) => *number = count.to_string(),
                Err(_) => {
                    writeln!(ctx.stderr(), "{name}: {number}: numeric argument required")?;
                    // As in Bash 5.3 only `return` has an effect then.
                    if name != "return" {
                        return Ok(ExecutionResult::new(2));
                    }
                    *number = "2".to_owned();
                }
            }
        }
        let args = std::iter::once(name.clone()).chain(args);
        let args = args.map(CommandArg::String).collect();
        general(&name).execute(ctx, args).await
    }
}
