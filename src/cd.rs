//! `cd` and `pwd`. Help and wrong options are left to the original builtins.

use brush_core::{CommandArg, Error, ErrorKind, ExecutionContext, ShellExtensions};
use std::{borrow::Cow, io::Write as _, path::Path};

/// Goes to another folder. Returns `None` if the original builtin has to answer.
pub fn cd<SE: ShellExtensions>(
    ctx: &mut ExecutionContext<'_, SE>,
    args: &[CommandArg],
) -> Option<Result<u8, Error>> {
    let options = ctx.shell.options();
    let mut physical = options.do_not_resolve_symlinks_when_changing_dir;
    let mut strict = false;
    let words: Vec<_> = args.iter().skip(1).map(ToString::to_string).collect();
    let mut words = words.iter().map(String::as_str).peekable();
    while let Some(option) = words.next_if(|word| word.len() > 1 && word.starts_with('-')) {
        if option == "--" {
            break;
        }
        for letter in option.chars().skip(1) {
            match letter {
                'L' => physical = false,
                'P' => physical = true,
                'e' => strict = true,
                _ => return None,
            }
        }
    }
    let name = words.next();
    if words.next().is_some() {
        return None;
    }
    let entered = match name {
        None => enter_known(ctx, "HOME", physical),
        Some("-") => enter_known(ctx, "OLDPWD", physical),
        Some(name) => enter(ctx, name, physical),
    };
    Some(entered.map(|known| match known {
        Some(known) => u8::from(strict && physical && !known),
        None => 1,
    }))
}

/// Whether the path of the new folder is known, or `None` after a message about what is wrong.
type Entered = Result<Option<bool>, Error>;

fn enter_known(
    ctx: &mut ExecutionContext<'_, impl ShellExtensions>,
    variable: &str,
    physical: bool,
) -> Entered {
    let Some(path) = ctx.shell.env_str(variable).map(Cow::into_owned) else {
        writeln!(ctx.stderr(), "cd: {variable} not set")?;
        return Ok(None);
    };
    // As in Bash an empty one is no error.
    let target = if path.is_empty() { "." } else { path.as_str() };
    let changed = ctx.shell.change_dir(Path::new(target), physical);
    let known = report(ctx, &path, changed)?;
    if known.is_some() && variable == "OLDPWD" {
        writeln!(ctx.stdout(), "{path}")?;
    }
    Ok(known)
}

/// Looks for the folder in those of `CDPATH`, then here. As in Bash it prints where that is unless
/// the name alone tells.
fn enter(
    ctx: &mut ExecutionContext<'_, impl ShellExtensions>,
    name: &str,
    physical: bool,
) -> Entered {
    let fixed = matches!(name.split('/').next(), Some("" | "." | ".."));
    if !fixed && let Some(places) = ctx.shell.env_str("CDPATH").map(Cow::into_owned) {
        for place in places.split(':') {
            // One that was quoted still has its tilde.
            let rest = place.strip_prefix('~');
            let path = match rest.filter(|rest| rest.is_empty() || rest.starts_with('/')) {
                Some(rest) => ctx.shell.env_str("HOME").unwrap_or_default().into_owned() + rest,
                None => place.to_owned(),
            };
            let path = Path::new(&path).join(name);
            if let Ok(known) = ctx.shell.change_dir(&path, physical) {
                if !place.is_empty() {
                    let folder = if physical {
                        path.as_path()
                    } else {
                        ctx.shell.working_dir()
                    };
                    writeln!(ctx.stdout(), "{}", folder.display())?;
                }
                return Ok(Some(known));
            }
        }
    }
    let changed = ctx.shell.change_dir(Path::new(name), physical);
    if changed.is_err()
        && ctx.shell.options().cdable_vars
        && let Some(path) = ctx.shell.env_str(name).map(Cow::into_owned)
        && let Ok(known) = ctx.shell.change_dir(Path::new(&path), physical)
    {
        writeln!(ctx.stdout(), "{path}")?;
        return Ok(Some(known));
    }
    report(ctx, name, changed)
}

fn report(
    ctx: &ExecutionContext<'_, impl ShellExtensions>,
    name: &str,
    changed: Result<bool, Error>,
) -> Entered {
    let reason = match changed.as_ref().map_err(Error::kind) {
        Err(ErrorKind::IoError(error)) => error.to_string(),
        Err(ErrorKind::NotADirectory(_)) => "Not a directory".to_owned(),
        _ => return changed.map(Some),
    };
    let reason = reason.split(" (os error").next().unwrap_or_default();
    writeln!(ctx.stderr(), "cd: {name}: {reason}")?;
    Ok(None)
}

/// Prints the working directory.
pub fn pwd<SE: ShellExtensions>(
    ctx: &mut ExecutionContext<'_, SE>,
    args: &[CommandArg],
) -> Option<Result<u8, Error>> {
    let options = ctx.shell.options();
    let mut physical = options.do_not_resolve_symlinks_when_changing_dir;
    for arg in args.iter().skip(1) {
        physical = match arg {
            CommandArg::String(option) if option == "-P" => true,
            CommandArg::String(option) if option == "-L" => false,
            _ => return None,
        };
    }
    // A shell that started in a folder without a path knows none.
    let folder = if physical || ctx.shell.working_dir().is_relative() {
        ctx.shell.physical_dir()
    } else {
        Ok(ctx.shell.working_dir().to_owned())
    };
    let printed = folder.and_then(|folder| writeln!(ctx.stdout(), "{}", folder.display()));
    Some(printed.map(|()| 0).map_err(Into::into))
}
