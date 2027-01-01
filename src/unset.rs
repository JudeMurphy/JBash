use brush_core::{
    CommandArg, Error, ErrorKind, ExecutionContext, extensions::DefaultShellExtensions,
};
use std::io::Write as _;

/// `unset -n NAME ...` removes name references, which the general builtin can't, and `unset NAME` is
/// done here at once.
pub fn unset(
    ctx: &mut ExecutionContext<'_, DefaultShellExtensions>,
    args: &[CommandArg],
) -> Option<Result<u8, Error>> {
    if let [_, CommandArg::String(name)] = args
        && !name.starts_with(|first: char| first.is_ascii_digit())
        && name.bytes().all(|b| b == b'_' || b.is_ascii_alphanumeric())
        && !name.is_empty()
    {
        let env = ctx.shell.env();
        if env.get(name).is_some_and(|(_, var)| var.is_readonly()) {
            return None;
        }
        return Some(ctx.shell.env_mut().unset(name).map(|found| {
            if found.is_none() {
                ctx.shell.undefine_func(name);
            }
            0
        }));
    }
    let words: Vec<_> = args.iter().skip(1).map(ToString::to_string).collect();
    let (option, mut names) = words.split_first()?;
    if option != "-n" {
        return None;
    }
    if names.first().is_some_and(|first| first == "--") {
        names = &names[1..];
    }
    let mut status = 0;
    for name in names {
        match ctx.shell.env_mut().unset_nameref(name) {
            Ok(()) => {}
            Err(error) if matches!(error.kind(), ErrorKind::ReadonlyVariable) => {
                let text = "cannot unset: readonly variable";
                if let Err(error) = writeln!(ctx.stderr(), "unset: {name}: {text}") {
                    return Some(Err(error.into()));
                }
                status = 1;
            }
            Err(error) => return Some(Err(error)),
        }
    }
    Some(Ok(status))
}
