//! `umask` and `ulimit`. A subshell is a part of this process, so what it sets stays in its shell.

use brush_core::{
    Error, ExecutionContext, ExecutionExitCode, ExecutionResult, ShellExtensions,
    builtins::{Builtin, ContentOptions, ContentType, Invocation, ParseArgs, UsageError},
};
use nix::libc::{self, RLIM_INFINITY, rlimit};
use std::io::{self, Write};

const UMASK: &str = "umask [-p] [-S] [mode]";
const ULIMIT: &str = "ulimit [-SHacdfilmnpqstuvx] [limit]";

/// Takes the arguments as they are: `-5` is an option here, but `-n 5` has a value.
macro_rules! raw_args {
    ($builtin:ident, $usage:ident, $what:literal) => {
        impl ParseArgs for $builtin {
            fn content(name: &str, kind: ContentType, _: &ContentOptions) -> Result<String, Error> {
                Ok(match kind {
                    ContentType::ShortUsage => format!("{name}: {}\n", $usage),
                    _ => format!("{name} - {}\n\n    {}\n", $what, $usage),
                })
            }

            fn parse(invocation: Invocation<'_>) -> Result<Self, UsageError> {
                let args = invocation.into_args().into_iter().map(String::from);
                Ok(Self(args.collect()))
            }
        }
    };
}

/// Displays or sets the file mode mask.
pub struct Umask(Vec<String>);
raw_args!(Umask, UMASK, "Display or set the file mode mask.");

/// Displays or changes resource limits.
pub struct Ulimit(Vec<String>);
raw_args!(Ulimit, ULIMIT, "Display or change resource limits.");

fn invalid_option(
    ctx: &ExecutionContext<'_, impl ShellExtensions>,
    option: char,
    usage: &str,
) -> Result<ExecutionResult, Error> {
    let name = &ctx.command_name;
    writeln!(ctx.stderr(), "{name}: -{option}: invalid option")?;
    writeln!(ctx.stderr(), "{name}: usage: {usage}")?;
    Ok(ExecutionExitCode::InvalidUsage.into())
}

impl<SE: ShellExtensions> Builtin<SE> for Umask {
    type Error = Error;

    async fn execute(self, ctx: ExecutionContext<'_, SE>) -> Result<ExecutionResult, Error> {
        let (mut print, mut symbolic) = (false, false);
        let mut args = self.0.iter();
        let mode = loop {
            let arg = args.next();
            match arg.and_then(|arg| arg.strip_prefix('-')) {
                Some("-") => break args.next(),
                Some(options) if !options.is_empty() => {
                    for option in options.chars() {
                        match option {
                            'p' => print = true,
                            'S' => symbolic = true,
                            _ => return invalid_option(&ctx, option, UMASK),
                        }
                    }
                }
                _ => break arg,
            }
        };
        let limits = ctx.shell.limits();
        if let Some(mode) = mode {
            let mask = if mode.starts_with(|c: char| c.is_ascii_digit()) {
                u16::from_str_radix(mode, 8)
                    .ok()
                    .filter(|mask| *mask <= 0o7777)
                    .ok_or_else(|| format!("{mode}: octal number out of range"))
            } else {
                change(mode, limits.mask() as u16)
            };
            match mask {
                Ok(mask) => {
                    ctx.shell.limits_mut().set_mask(mask);
                    if !symbolic {
                        return Ok(ExecutionResult::success());
                    }
                }
                Err(message) => {
                    writeln!(ctx.stderr(), "umask: {message}")?;
                    return Ok(ExecutionResult::general_error());
                }
            }
        }
        let mask = ctx.shell.limits().mask();
        let mut out = match (print, symbolic) {
            (true, true) => "umask -S ",
            (true, false) => "umask ",
            _ => "",
        }
        .to_owned();
        if symbolic {
            for (who, shift) in [("u=", 6), (",g=", 3), (",o=", 0)] {
                out += who;
                for (letter, bit) in [('r', 4), ('w', 2), ('x', 1)] {
                    if mask >> shift & bit == 0 {
                        out.push(letter);
                    }
                }
            }
        } else {
            out += &format!("{mask:04o}");
        }
        writeln!(ctx.stdout(), "{out}")?;
        Ok(ExecutionResult::success())
    }
}

/// Applies a mode such as `g-w,o=rx` to a mask. The mode names what is allowed, so the mask has
/// the other bits. `u`, `g` and `o` on the right mean what was allowed before.
fn change(mode: &str, mask: u16) -> Result<u16, String> {
    let before = !mask & 0o777;
    let mut allowed = before;
    for clause in mode.split(',') {
        let mut chars = clause.chars().peekable();
        let mut who = 0;
        while let Some(class) = chars.next_if(|c| "ugoa".contains(*c)) {
            who |= match class {
                'u' => 0o700,
                'g' => 0o070,
                'o' => 0o007,
                _ => 0o777,
            };
        }
        if who == 0 {
            who = 0o777;
        }
        if !matches!(chars.peek(), Some('+' | '-' | '=')) {
            let found = chars.peek().map(char::to_string).unwrap_or_default();
            return Err(format!("`{found}': invalid symbolic mode operator"));
        }
        while let Some(operator) = chars.next() {
            let mut bits = 0;
            while let Some(right) = chars.next_if(|c| !"+-=".contains(*c)) {
                bits |= match right {
                    'r' => 0o444,
                    'w' => 0o222,
                    'x' => 0o111,
                    'X' if before & 0o111 != 0 => 0o111,
                    'X' | 's' | 't' => 0,
                    'u' => (before >> 6 & 7) * 0o111,
                    'g' => (before >> 3 & 7) * 0o111,
                    'o' => (before & 7) * 0o111,
                    _ => return Err(format!("`{right}': invalid symbolic mode character")),
                };
            }
            bits &= who;
            match operator {
                '+' => allowed |= bits,
                '-' => allowed &= !bits,
                _ => allowed = allowed & !who | bits,
            }
        }
    }
    Ok(!allowed & 0o777)
}

/// Letter, resource, bytes in one unit, name, unit. The size of a pipe is no limit of the system.
type Row = (char, Option<i32>, u64, &'static str, &'static str);
const ROWS: [Row; 11] = [
    (
        'c',
        Some(libc::RLIMIT_CORE),
        1024,
        "core file size",
        "blocks, ",
    ),
    (
        'd',
        Some(libc::RLIMIT_DATA),
        1024,
        "data seg size",
        "kbytes, ",
    ),
    ('f', Some(libc::RLIMIT_FSIZE), 1024, "file size", "blocks, "),
    (
        'l',
        Some(libc::RLIMIT_MEMLOCK),
        1024,
        "max locked memory",
        "kbytes, ",
    ),
    (
        'm',
        Some(libc::RLIMIT_RSS),
        1024,
        "max memory size",
        "kbytes, ",
    ),
    ('n', Some(libc::RLIMIT_NOFILE), 1, "open files", ""),
    ('p', None, 512, "pipe size", "512 bytes, "),
    (
        's',
        Some(libc::RLIMIT_STACK),
        1024,
        "stack size",
        "kbytes, ",
    ),
    ('t', Some(libc::RLIMIT_CPU), 1, "cpu time", "seconds, "),
    ('u', Some(libc::RLIMIT_NPROC), 1, "max user processes", ""),
    (
        'v',
        Some(libc::RLIMIT_AS),
        1024,
        "virtual memory",
        "kbytes, ",
    ),
];

impl<SE: ShellExtensions> Builtin<SE> for Ulimit {
    type Error = Error;

    async fn execute(self, ctx: ExecutionContext<'_, SE>) -> Result<ExecutionResult, Error> {
        let (mut soft, mut hard, mut all) = (false, false, false);
        let mut chosen = Vec::new();
        let mut args = self.0.iter().map(String::as_str).peekable();
        while let Some(arg) = args.next_if(|arg| arg.len() > 1 && arg.starts_with('-')) {
            if arg == "--" {
                break;
            }
            for (index, option) in arg.char_indices().skip(1) {
                match option {
                    'S' => soft = true,
                    'H' => hard = true,
                    'a' => all = true,
                    _ => {
                        let Some(row) = ROWS.iter().find(|row| row.0 == option) else {
                            return invalid_option(&ctx, option, ULIMIT);
                        };
                        // The value is the rest of the word, or the next word.
                        let rest = &arg[index + 1..];
                        let value = if rest.is_empty() {
                            args.next_if(|next| !next.starts_with('-'))
                        } else {
                            Some(rest)
                        };
                        chosen.push((row, value));
                        break;
                    }
                }
            }
        }
        if all {
            for row in &ROWS {
                show(&ctx, row, hard && !soft, true)?;
            }
            return Ok(ExecutionResult::success());
        }
        if chosen.is_empty() {
            chosen.push((&ROWS[2], args.next()));
        }
        let several = chosen.len() > 1;
        for (row, value) in chosen {
            let result = match value {
                None => show(&ctx, row, hard && !soft, several).map_err(|err| message(&err)),
                Some(value) => set(ctx.shell.limits_mut(), row, value, soft, hard),
            };
            if let Err(err) = result {
                writeln!(ctx.stderr(), "ulimit: {err}")?;
                return Ok(ExecutionResult::general_error());
            }
        }
        Ok(ExecutionResult::success())
    }
}

/// Returns the message of the system, without the number that Rust adds.
fn message(err: &io::Error) -> String {
    let text = err.to_string();
    match text.find(" (os error") {
        Some(end) => text[..end].to_owned(),
        None => text,
    }
}

fn show(
    ctx: &ExecutionContext<'_, impl ShellExtensions>,
    row: &Row,
    hard: bool,
    name: bool,
) -> io::Result<()> {
    let (letter, resource, factor, description, unit) = row;
    let limit = match resource {
        Some(resource) => ctx.shell.limits().get(*resource).map_err(|err| {
            io::Error::other(format!(
                "{description}: cannot get limit: {}",
                message(&err)
            ))
        })?,
        // PIPE_BUF, the same for each pipe.
        None => rlimit {
            rlim_cur: 512,
            rlim_max: 512,
        },
    };
    let value = if hard { limit.rlim_max } else { limit.rlim_cur };
    let mut out = String::new();
    if name {
        let unit = format!("({unit}-{letter})");
        out = format!("{description:<20}{unit:>16} ");
    }
    out += &if value == RLIM_INFINITY {
        "unlimited".to_owned()
    } else {
        (value / factor).to_string()
    };
    writeln!(ctx.stdout(), "{out}")
}

fn set(
    limits: &mut brush_core::sys::limits::Limits,
    row: &Row,
    value: &str,
    soft: bool,
    hard: bool,
) -> Result<(), String> {
    let (_, resource, factor, description, _) = row;
    let failed = |err: &io::Error| format!("{description}: cannot modify limit: {}", message(err));
    let Some(resource) = *resource else {
        return Err(failed(&io::Error::from_raw_os_error(libc::EINVAL)));
    };
    let mut limit = limits.get(resource).map_err(|err| failed(&err))?;
    let new = match value {
        "hard" => limit.rlim_max,
        "soft" => limit.rlim_cur,
        "unlimited" => RLIM_INFINITY,
        _ if value.bytes().all(|b| b.is_ascii_digit()) => value
            .bytes()
            .fold(0_u64, |n, b| {
                n.wrapping_mul(10).wrapping_add(u64::from(b - b'0'))
            })
            .checked_mul(*factor)
            .ok_or_else(|| format!("{value}: limit out of range"))?,
        _ => return Err(format!("{value}: invalid number")),
    };
    // Without -S and -H both change.
    if soft || !hard {
        limit.rlim_cur = new;
    }
    if hard || !soft {
        limit.rlim_max = new;
    }
    limits.set(resource, limit).map_err(|err| failed(&err))
}
