//! What looks into `PATH` other than for a command. The general `.` and `source` don't, so a file
//! in the present folder won over the library that a script asks for.
use brush_core::{
    CommandArg, Error, ErrorKind, ExecutionContext, ExecutionResult, builtins::Builtin,
    extensions::DefaultShellExtensions,
};
use std::{
    io::{self, Write as _},
    path::PathBuf,
};

/// Evaluate the provided script in the current shell environment.
#[derive(winnow_args::Args)]
#[arg(disable_help_short, disable_version_flag, disable_help_subcommand)]
pub struct Dot {
    /// Folders to look into instead of those in PATH.
    #[arg(short = 'p')]
    path: Option<String>,
    /// Path to the script to evaluate.
    #[arg(positional, double_dash = "automatic")]
    script_path: String,
    /// Any arguments to be passed as positional parameters to the script.
    #[arg(positional, allow_negative_numbers)]
    script_args: Vec<String>,
}

brush_winnow_args_adapter::impl_parse_args!(Dot);

impl Builtin<DefaultShellExtensions> for Dot {
    type Error = Error;

    async fn execute(self, ctx: ExecutionContext<'_>) -> Result<ExecutionResult, Error> {
        let options = ctx.shell.options();
        // Bash 5.3 stays out of the present folder then, unless PATH names it.
        let strict = self.path.is_some() || options.posix_mode;
        let searches = options.source_builtin_searches_path;
        let path = self.path.or_else(|| {
            let path = ctx.shell.env_str("PATH").filter(|_| searches)?;
            Some(path.into_owned())
        });
        let mut file = PathBuf::from(&self.script_path);
        if !self.script_path.contains('/') {
            match path.and_then(|path| ctx.shell.find_script(&self.script_path, &path)) {
                Some(found) => file = found,
                None if strict => {
                    let missing = io::Error::from(io::ErrorKind::NotFound);
                    return Err(ErrorKind::FailedSourcingFile(file, missing).into());
                }
                None => {}
            }
        }
        let args = self.script_args.iter();
        ctx.shell.source_script(file, args, &ctx.params).await
    }
}

/// `hash NAME ...` looks for the names again, and `hash -r NAME ...` forgets all others. The
/// general builtin only forgets all, finds no functions and builtins, and works after `set +h`.
pub fn hash_again(
    ctx: &mut ExecutionContext<'_, DefaultShellExtensions>,
    args: &[CommandArg],
) -> Option<Result<u8, Error>> {
    if !ctx.shell.options().remember_command_locations {
        let written = writeln!(ctx.stderr(), "hash: hashing disabled");
        return Some(written.map(|()| 1).map_err(Into::into));
    }
    let mut names: Vec<_> = args.iter().skip(1).map(ToString::to_string).collect();
    let forgets = names.first().is_some_and(|flag| flag == "-r");
    if forgets {
        names.remove(0);
    }
    if names.is_empty() || names.iter().any(|name| name.starts_with('-')) {
        return None;
    }
    if forgets {
        ctx.shell.program_location_cache_mut().reset();
    }
    let mut status = 0;
    for name in names.iter().filter(|name| !name.contains('/')) {
        let shell = &mut *ctx.shell;
        let builtin = shell.builtins().get(name).is_some_and(|b| b.is_enabled());
        if builtin || shell.funcs().get(name).is_some() {
            continue;
        }
        shell.program_location_cache_mut().unset(name);
        let found = shell.find_first_executable_in_path_using_cache(name);
        if found.is_none() {
            if let Err(err) = writeln!(ctx.stderr(), "hash: {name}: not found") {
                return Some(Err(err.into()));
            }
            status = 1;
        }
    }
    Some(Ok(status))
}
