use brush_core::{
    Shell, ShellExtensions,
    parser::{ParseError, TokenizerError},
};
use brush_interactive::{InputBackend, InteractivePrompt, ReadResult, ShellError, ShellRef};
use nix::{
    errno::Errno,
    sys::stat::{SFlag, fstat},
    unistd::{Whence, lseek, read},
};
use std::io;

/// Reads the script on standard input a command at a time, and not a byte further: the
/// commands may read what follows.
pub struct Script;

impl InputBackend for Script {
    #[allow(clippy::unused_async_trait_impl, reason = "it reads synchronously")]
    async fn read_line(
        &mut self,
        shell: &ShellRef<impl ShellExtensions>,
        _: InteractivePrompt,
    ) -> Result<ReadResult, ShellError> {
        next_command(shell).map_err(ShellError::InputError)
    }
}

fn next_command(shell: &ShellRef<impl ShellExtensions>) -> io::Result<ReadResult> {
    let mut lines = Lines::new()?;
    let mut text = String::new();
    let mut open = Open::Any;
    let mut parsed = 0;
    while let Some(line) = lines.next()? {
        text.push_str(&line);
        // To parse all of it again after every line takes minutes for a long command.
        if !open.may_end(&line) && text.len() < 2 * parsed {
            continue;
        }
        parsed = text.len();
        // Nobody else has the shell between two commands.
        let Some(next) = shell.try_lock().ok().and_then(|s| Open::of(&s, &text)) else {
            break;
        };
        open = next;
    }
    lines.give_back()?;
    Ok(if text.is_empty() {
        ReadResult::Eof
    } else {
        ReadResult::Input(text)
    })
}

/// What a line must have so that a command that is not complete can end with it.
enum Open {
    Any,
    One(&'static [&'static str]),
    /// One of the tags in the text, each between backquotes.
    HereDocument(String),
}

impl Open {
    fn of(shell: &Shell<impl ShellExtensions>, text: &str) -> Option<Self> {
        Some(match shell.parse_string(text) {
            Err(ParseError::Tokenizing { inner, .. }) if inner.is_incomplete() => match inner {
                TokenizerError::UnterminatedSingleQuote(_)
                | TokenizerError::UnterminatedAnsiCQuote(_) => Self::One(&["'"]),
                TokenizerError::UnterminatedDoubleQuote(_) => Self::One(&["\""]),
                TokenizerError::UnterminatedBackquote(_) => Self::One(&["`"]),
                TokenizerError::UnterminatedVariable => Self::One(&["}"]),
                TokenizerError::UnterminatedCommandSubstitution
                | TokenizerError::UnterminatedExtendedGlob(_) => Self::One(&[")"]),
                TokenizerError::UnterminatedHereDocuments(tags, _) => {
                    Self::HereDocument(unquoted(&tags))
                }
                _ => Self::Any,
            },
            Err(ParseError::ParsingAtEndOfInput) => {
                let last = text
                    .lines()
                    .map(str::trim)
                    .rfind(|line| !line.is_empty() && !line.starts_with('#'));
                if last.is_some_and(|line| line.ends_with(['|', '&']) || line.contains('#')) {
                    Self::Any
                } else if opens_group(text) {
                    Self::One(&["}"])
                } else {
                    Self::One(&["}", ")", "fi", "done", "esac", "]]"])
                }
            }
            // The parser drops a backslash and a newline at the end.
            Ok(_) if text.ends_with("\\\n") => {
                let error = shell.parse_string(&text[..text.len() - 1]).err()?;
                let ParseError::Tokenizing { inner, .. } = error else {
                    return None;
                };
                inner.is_incomplete().then_some(Self::Any)?
            }
            _ => return None,
        })
    }

    fn may_end(&self, line: &str) -> bool {
        match self {
            Self::Any => true,
            Self::One(ends) => ends.iter().any(|end| line.contains(end)),
            Self::HereDocument(tags) => {
                let line = unquoted(line.trim_start_matches('\t').trim_end_matches('\n'));
                // A backslash joins the next line.
                line.is_empty() || tags.contains(&format!("`{line}`"))
            }
        }
    }
}

/// Whether the text begins with `{` or `name() {`.
fn opens_group(text: &str) -> bool {
    let first = text.lines().next().unwrap_or_default().trim();
    first.strip_suffix('{').is_some_and(|start| {
        let start = start.trim_end();
        start.is_empty()
            || start
                .strip_suffix("()")
                .is_some_and(|name| !name.trim_end().contains([' ', '\t', '(', ';', '&', '|']))
    })
}

fn unquoted(text: &str) -> String {
    text.replace(['\'', '"', '\\'], "")
}

/// The lines of standard input. What was read too far from a file goes back.
struct Lines {
    file: bool,
    block: Vec<u8>,
    at: usize,
}

impl Lines {
    fn new() -> io::Result<Self> {
        let kind = SFlag::from_bits_truncate(fstat(io::stdin())?.st_mode) & SFlag::S_IFMT;
        Ok(Self {
            file: kind == SFlag::S_IFREG,
            block: Vec::new(),
            at: 0,
        })
    }

    fn next(&mut self) -> io::Result<Option<String>> {
        let start = self.at;
        let mut searched = start;
        let end = loop {
            if let Some(at) = self.block[searched..].iter().position(|b| *b == b'\n') {
                break searched + at + 1;
            }
            searched = self.block.len();
            let mut more = [0; 4096];
            let size = if self.file { more.len() } else { 1 };
            match read(io::stdin(), &mut more[..size]) {
                Ok(0) => break searched,
                Ok(count) => self.block.extend_from_slice(&more[..count]),
                Err(Errno::EINTR) => {}
                Err(error) => return Err(error.into()),
            }
        };
        self.at = end;
        if start == end {
            return Ok(None);
        }
        let line = std::str::from_utf8(&self.block[start..end]);
        line.map(|line| Some(line.to_owned()))
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
    }

    fn give_back(self) -> io::Result<()> {
        let rest = i64::try_from(self.block.len() - self.at).unwrap_or_default();
        if rest > 0 {
            lseek(io::stdin(), -rest, Whence::SeekCur)?;
        }
        Ok(())
    }
}
