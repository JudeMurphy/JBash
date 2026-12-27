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
    let mut open = Open::Unknown;
    let mut joined = false;
    while let Some(line) = lines.next()? {
        text.push_str(&line);
        // To parse all of it again after every line takes minutes for a long command.
        let join = std::mem::replace(&mut joined, line.ends_with("\\\n"));
        if !join && !joined && !open.may_end(&line) {
            continue;
        }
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

/// What a command that is not complete surely still needs. A command that ends unnoticed
/// would swallow the next lines, which may be data and not commands.
enum Open {
    Unknown,
    Text(&'static str),
    Word(&'static str),
    /// One of the tags in the text, each between backquotes.
    HereDocument(String),
}

impl Open {
    fn of(shell: &Shell<impl ShellExtensions>, text: &str) -> Option<Self> {
        Some(match shell.parse_string(text) {
            Err(ParseError::Tokenizing { inner, .. }) if inner.is_incomplete() => match inner {
                TokenizerError::UnterminatedSingleQuote(_)
                | TokenizerError::UnterminatedAnsiCQuote(_) => Self::Text("'"),
                TokenizerError::UnterminatedDoubleQuote(_) => Self::Text("\""),
                TokenizerError::UnterminatedBackquote(_) => Self::Text("`"),
                TokenizerError::UnterminatedCommandSubstitution => Self::Text(")"),
                // An escape in such quotes may be any character.
                TokenizerError::UnterminatedHereDocuments(tags, _) if !tags.contains("$'") => {
                    Self::HereDocument(unquoted(&tags))
                }
                _ => Self::Unknown,
            },
            Err(ParseError::ParsingAtEndOfInput) => Self::compound(shell, text),
            // The parser drops a backslash and a newline at the end.
            Ok(_) if text.ends_with("\\\n") => {
                let error = shell.parse_string(&text[..text.len() - 1]).err()?;
                let ParseError::Tokenizing { inner, .. } = error else {
                    return None;
                };
                inner.is_incomplete().then_some(Self::Unknown)?
            }
            _ => return None,
        })
    }

    /// If one more command and the last word of a compound command complete the text, then it
    /// is at a command inside of that, and nothing but this word can lead out.
    fn compound(shell: &Shell<impl ShellExtensions>, text: &str) -> Self {
        let first = text.trim_start().split([' ', '\t', '\n', ';']).next();
        let end = match first.unwrap_or_default() {
            "if" => "fi",
            "for" | "while" | "until" => "done",
            "case" => "esac",
            _ => "}",
        };
        if text.ends_with('\n')
            && !text.ends_with("\\\n")
            && shell.parse(format!("{text}:\n{end}\n").as_bytes()).is_ok()
        {
            Self::Word(end)
        } else {
            Self::Unknown
        }
    }

    fn may_end(&self, line: &str) -> bool {
        match self {
            Self::Unknown => true,
            Self::Text(end) => line.contains(end),
            Self::Word(end) => line
                .split(|c: char| c.is_whitespace() || ";&|()<>".contains(c))
                .any(|word| word == *end),
            Self::HereDocument(tags) => {
                let line = unquoted(line.trim_start_matches('\t').trim_end_matches('\n'));
                tags.contains(&format!("`{line}`"))
            }
        }
    }
}

fn unquoted(text: &str) -> String {
    text.replace(['\'', '"', '\\', '$'], "")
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
