//! What looks into `PATH` other than for a command. The general `.` and `source` don't, so a file
//! in the present folder won over the library that a script asks for.
use brush_core::{
    CommandArg, Error, ErrorKind, ExecutionContext, ExecutionResult, builtins::Builtin,
    extensions::DefaultShellExtensions,
};
use std::{
    io::{self, Write as _},
    path::{Path, PathBuf},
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

/// `hash NAME ...` looks for the names again, `hash -r NAME ...` forgets all others, and with
/// `-p FILE` they get that place. The general builtin only forgets all, drops a `-p` beside `-r`
/// or `-d` without a word, finds no functions and builtins, works after `set +h` and lists nothing.
pub fn hash_again(
    ctx: &mut ExecutionContext<'_, DefaultShellExtensions>,
    args: &[CommandArg],
) -> Option<Result<u8, Error>> {
    if !ctx.shell.options().remember_command_locations {
        let written = writeln!(ctx.stderr(), "hash: hashing disabled");
        return Some(written.map(|()| 1).map_err(Into::into));
    }
    let words: Vec<_> = args.iter().skip(1).map(ToString::to_string).collect();
    let mut names = words.iter().map(String::as_str).peekable();
    let (mut forgets, mut deletes, mut tells, mut place) = (false, false, false, None);
    let mut usable = false;
    while let Some(option) = names.next_if(|word| word.len() > 1 && word.starts_with('-')) {
        if option == "--" {
            break;
        }
        for (at, letter) in option.char_indices().skip(1) {
            match letter {
                'r' => forgets = true,
                'd' => deletes = true,
                't' => tells = true,
                // Bash asks for it only where it lists.
                'l' => usable = true,
                'p' => {
                    let value = &option[at + 1..];
                    place = Some(if value.is_empty() {
                        names.next()?
                    } else {
                        value
                    });
                    break;
                }
                _ => return None,
            }
        }
    }
    if names.peek().is_none() && !(forgets || deletes || tells || place.is_some()) {
        return Some(list(ctx, usable).map(|()| 0).map_err(Into::into));
    }
    if tells && !usable && names.peek().is_some() {
        return tell(ctx, &names.collect::<Vec<_>>());
    }
    if tells || names.peek().is_none() || deletes && place.is_none() {
        return None;
    }
    if forgets {
        ctx.shell.program_location_cache_mut().reset();
    }
    let place = place.map(|place| (place, ctx.shell.absolute_path(Path::new(place)).is_dir()));
    let mut status = 0;
    for name in names.filter(|name| !name.contains('/')) {
        let shell = &mut *ctx.shell;
        if let Some((place, folder)) = place {
            if !folder {
                let places = shell.program_location_cache_mut();
                places.set(name, PathBuf::from(place));
            } else if let Err(err) = writeln!(ctx.stderr(), "hash: {place}: Is a directory") {
                return Some(Err(err.into()));
            }
            status |= u8::from(folder);
            continue;
        }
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

/// Says where programs are if the shell remembers all of them, and counts that as Bash does.
fn tell(
    ctx: &mut ExecutionContext<'_, DefaultShellExtensions>,
    names: &[&str],
) -> Option<Result<u8, Error>> {
    let mut text = String::new();
    for name in names {
        let place = ctx.shell.program_location_cache().get(name)?;
        if names.len() > 1 {
            text.push_str(&format!("{name}\t"));
        }
        text.push_str(&format!("{}\n", place.display()));
    }
    for name in names {
        ctx.shell.program_location_cache_mut().count(name);
    }
    let written = ctx.stdout().write_all(text.as_bytes());
    Some(written.map(|()| 0).map_err(Into::into))
}

/// Lists the programs that the shell remembers, or the commands that set them again.
fn list(ctx: &ExecutionContext<'_, DefaultShellExtensions>, usable: bool) -> io::Result<()> {
    let all = ctx.shell.program_location_cache().listed();
    let mut text = match (all.is_empty(), usable) {
        (true, false) => "hash: hash table empty\n",
        (false, false) => "hits\tcommand\n",
        _ => "",
    }
    .to_owned();
    for (name, place, times) in all {
        let place = place.display();
        text.push_str(&if usable {
            format!("builtin hash -p {place} {name}\n")
        } else {
            format!("{times:4}\t{place}\n")
        });
    }
    ctx.stdout().write_all(text.as_bytes())
}
