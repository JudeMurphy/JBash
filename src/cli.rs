use brush_core::namedoptions::{ShellOptionDef, ShellOptionKind, options};
use std::{env, io::IsTerminal, path::PathBuf};

pub const VERSION: &str = concat!("JBash ", env!("CARGO_PKG_VERSION"));
const USAGE: &str =
    "Usage: jbash [--noprofile] [--norc | --rcfile FILE] [--posix] [--noediting] [--fuse]
             [-ilseufnxvCB] [-o OPTION] [-O SHOPT] [-c COMMAND | SCRIPT] [ARG ...]";

#[derive(Default)]
pub struct Args {
    pub name: String,
    pub command: Option<String>,
    pub script: Option<String>,
    pub params: Vec<String>,
    pub interactive: bool,
    pub login: bool,
    pub posix: bool,
    pub no_profile: bool,
    pub no_rc: bool,
    pub no_editing: bool,
    pub fuse: bool,
    pub rc: Option<PathBuf>,
    pub flags: Vec<(&'static ShellOptionDef, bool)>,
}

pub fn parse() -> Result<Option<Args>, String> {
    let mut words = env::args_os().map(|s| {
        s.into_string()
            .map_err(|_| "arguments must be UTF-8".to_string())
    });
    let name = words.next().unwrap()?;
    let mut args = Args {
        login: name.starts_with('-'),
        name,
        ..Args::default()
    };
    let mut command = false;
    let mut stdin = false;
    while let Some(word) = words.next() {
        let word = word?;
        let mut operand = || {
            words
                .next()
                .ok_or_else(|| format!("{word} requires an argument"))?
        };
        match word.as_str() {
            "--version" | "--help" => {
                println!("{VERSION}");
                if word == "--help" {
                    println!("{USAGE}");
                }
                return Ok(None);
            }
            "--" | "-" => break,
            "--login" => args.login = true,
            "--norc" => args.no_rc = true,
            "--noprofile" => args.no_profile = true,
            "--noediting" => args.no_editing = true,
            "--fuse" => args.fuse = true,
            "--posix" => args.posix = true,
            "--rcfile" | "--init-file" => args.rc = Some(operand()?.into()),
            _ if word.len() > 1 && word.starts_with(['-', '+']) => {
                let enable = word.starts_with('-');
                for flag in word[1..].chars() {
                    use ShellOptionKind::*;
                    let (kind, name) = match flag {
                        'c' if enable => {
                            command = true;
                            continue;
                        }
                        'i' => {
                            args.interactive = enable;
                            continue;
                        }
                        'l' => {
                            args.login = enable;
                            continue;
                        }
                        's' => {
                            stdin = enable;
                            continue;
                        }
                        'o' => (SetO, operand()?),
                        'O' => (Shopt, operand()?),
                        'p' | 'c' => return Err(format!("unsupported flag: {flag}")),
                        _ => (Set, flag.to_string()),
                    };
                    let def = options(kind)
                        .get(&name)
                        .ok_or_else(|| format!("invalid option: {name}"))?;
                    args.flags.push((def, enable));
                }
            }
            _ => {
                args.params.push(word);
                break;
            }
        }
        if command {
            break;
        }
    }
    if command {
        args.command = Some(words.next().ok_or("-c requires an argument")??);
    }
    args.params.extend(words.collect::<Result<Vec<_>, _>>()?);
    if !args.params.is_empty() {
        if command {
            args.name = args.params.remove(0);
        } else if !stdin {
            args.script = Some(args.params.remove(0));
        }
    }
    args.interactive |= !command
        && args.script.is_none()
        && std::io::stdin().is_terminal()
        && std::io::stderr().is_terminal();
    Ok(Some(args))
}
