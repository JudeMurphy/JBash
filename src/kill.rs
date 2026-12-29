use brush_core::{
    Error, ExecutionContext, ExecutionExitCode, ExecutionResult, ShellExtensions, background,
    builtins::{Builtin, ContentOptions, ContentType, Invocation, ParseArgs, UsageError},
    sys,
    traps::{self, TrapSignal},
};
use std::io::Write;

const USAGE: &str =
    "kill [-s sigspec | -n signum | -sigspec] pid | jobspec ... or kill -l [sigspec]";

/// Signal jobs or processes.
pub struct Kill(Vec<String>);

impl ParseArgs for Kill {
    fn content(name: &str, kind: ContentType, _: &ContentOptions) -> Result<String, Error> {
        Ok(match kind {
            ContentType::ShortUsage => format!("{name}: {USAGE}\n"),
            _ => format!("{name} - Send a signal to a job.\n\n    {USAGE}\n"),
        })
    }

    fn parse(invocation: Invocation<'_>) -> Result<Self, UsageError> {
        // `-9` and `-1234` are values here, so the usual flag parser has nothing to do.
        Ok(Self(
            invocation
                .into_args()
                .into_iter()
                .map(String::from)
                .collect(),
        ))
    }
}

impl<SE: ShellExtensions> Builtin<SE> for Kill {
    type Error = Error;

    async fn execute(self, ctx: ExecutionContext<'_, SE>) -> Result<ExecutionResult, Error> {
        let mut stderr = ctx.stderr();
        let mut signal = Some(TrapSignal::try_from("TERM")?);
        let mut rest = self.0.as_slice();
        if let [option, after @ ..] = rest
            && let Some(option) = option.strip_prefix('-').filter(|o| !o.is_empty())
        {
            rest = after;
            if option != "-" {
                let name = match option {
                    "l" | "L" => return list(&ctx, rest),
                    "s" | "n" => {
                        let [name, after @ ..] = rest else {
                            writeln!(stderr, "kill: -{option}: option requires an argument")?;
                            return Ok(ExecutionResult::general_error());
                        };
                        rest = after;
                        name
                    }
                    _ => decode(option)
                        .is_none()
                        .then(|| option.strip_prefix(['s', 'n']))
                        .flatten()
                        .unwrap_or(option),
                };
                let Some(decoded) = decode(name) else {
                    writeln!(stderr, "kill: {name}: invalid signal specification")?;
                    return Ok(ExecutionResult::general_error());
                };
                signal = decoded;
                // Whatever comes after the signal is a target, `-1234` too: a process group.
                if rest.first().is_some_and(|next| next == "--") {
                    rest = &rest[1..];
                }
            }
        }
        if rest.is_empty() {
            writeln!(stderr, "kill: usage: {USAGE}")?;
            return Ok(ExecutionExitCode::InvalidUsage.into());
        }

        let mut sent = false;
        for target in rest {
            let result = if target.starts_with('%') {
                let Some(job) = ctx.shell.jobs_mut().resolve_job_spec(target) else {
                    writeln!(stderr, "kill: {target}: no such job")?;
                    continue;
                };
                match signal {
                    Some(signal) => job.kill(signal),
                    None => job.check_signalable(),
                }
            } else if let Ok(pid) = target.parse::<i32>()
                && !target.starts_with('+')
            {
                background::signal(pid, signal).unwrap_or_else(|| {
                    sys::signal::check_signalable(pid)?;
                    signal.map_or(Ok(()), |signal| sys::signal::kill_process(pid, signal))
                })
            } else {
                writeln!(stderr, "kill: `{target}\': not a pid or valid job spec")?;
                continue;
            };
            match result {
                Ok(()) => sent = true,
                Err(err) => writeln!(stderr, "kill: ({target}) - {err}")?,
            }
        }
        // As in Bash, one signal that arrived is a success.
        Ok(if sent {
            ExecutionResult::success()
        } else {
            ExecutionResult::general_error()
        })
    }
}

/// Reads a signal name or number. Signal 0 only checks that the target is there.
#[allow(
    clippy::option_option,
    reason = "no signal is a signal of its own here"
)]
fn decode(name: &str) -> Option<Option<TrapSignal>> {
    match name.parse::<TrapSignal>().ok()? {
        TrapSignal::Exit => Some(None),
        signal @ TrapSignal::Signal(_) => Some(Some(signal)),
        _ => None,
    }
}

/// Lists the signals, or gives the name for a number or exit status, and the number for a name.
fn list(
    ctx: &ExecutionContext<'_, impl ShellExtensions>,
    names: &[String],
) -> Result<ExecutionResult, Error> {
    if names.is_empty() {
        let signals = TrapSignal::iterator().filter(|s| !matches!(s, TrapSignal::Exit));
        traps::format_signals(ctx.stdout(), signals)?;
        return Ok(ExecutionResult::success());
    }
    let mut result = ExecutionResult::success();
    for name in names {
        let number = name.parse::<i32>().ok();
        let signal = match number {
            // An exit status above 128 is that of a command a signal ended.
            Some(number) if number > 128 => TrapSignal::try_from(number - 128),
            _ => name.parse(),
        };
        match signal {
            Ok(signal) if number.is_some() => {
                let name = signal.as_str();
                writeln!(ctx.stdout(), "{}", name.strip_prefix("SIG").unwrap_or(name))?;
            }
            Ok(signal) if i32::try_from(signal).is_ok() => {
                writeln!(
                    ctx.stdout(),
                    "{}",
                    i32::try_from(signal).unwrap_or_default()
                )?;
            }
            _ => {
                writeln!(ctx.stderr(), "kill: {name}: invalid signal specification")?;
                result = ExecutionResult::general_error();
            }
        }
    }
    Ok(result)
}
