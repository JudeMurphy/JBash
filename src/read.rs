use brush_core::{
    CommandArg, Error, ExecutionContext, ExecutionResult, Shell,
    builtins::{
        Builtin, ContentOptions, ContentType, Invocation, ParseArgs, Registration, UsageError,
    },
    env::{EnvironmentLookup, EnvironmentScope, valid_variable_name},
    expansion,
    extensions::DefaultShellExtensions,
    openfiles::OpenFile,
    sys::poll::poll_for_input,
    variables::{ArrayLiteral, ShellValueLiteral},
};
use nix::{
    sys::stat::{SFlag, fstat},
    unistd::{Whence, isatty, lseek},
};
use std::{
    io::{ErrorKind, Read as _, Write as _},
    ops::Range,
    sync::OnceLock,
    time::{Duration, Instant},
};

static GENERAL: OnceLock<Registration<DefaultShellExtensions>> = OnceLock::new();

/// Reads a line like Bash. The general `read` drops control characters, forgets which
/// characters a backslash protects and takes more of the shell's own input than the line.
/// It still reads from terminals, and reports wrong options.
pub struct Read(Vec<String>);

impl Read {
    pub fn wrap(builtin: &mut Registration<DefaultShellExtensions>) {
        let _ = GENERAL.set(std::mem::replace(builtin, Registration::of::<Self>()));
        builtin.set_fast(fast);
    }

    fn general() -> &'static Registration<DefaultShellExtensions> {
        GENERAL.get().expect("only a wrapped read is registered")
    }
}

impl ParseArgs for Read {
    fn content(name: &str, kind: ContentType, options: &ContentOptions) -> Result<String, Error> {
        Self::general().content(name, kind, options)
    }

    fn parse(invocation: Invocation<'_>) -> Result<Self, UsageError> {
        let args = invocation.into_args().into_iter();
        Ok(Self(args.map(String::from).collect()))
    }
}

impl Builtin<DefaultShellExtensions> for Read {
    type Error = Error;

    async fn execute(self, ctx: ExecutionContext<'_>) -> Result<ExecutionResult, Error> {
        let args = self.0.iter().map(String::as_str);
        let input = Options::parse(args).and_then(|o| Some((input(&ctx, &o)?, o)));
        let Some((input, options)) = input else {
            let args = std::iter::once(ctx.command_name.clone()).chain(self.0);
            let args = args.map(CommandArg::String).collect();
            return Self::general().execute(ctx, args).await;
        };
        let mut stderr = ctx.stderr();
        let mut wrong = |name: &str| {
            writeln!(stderr, "read: `{name}': not a valid identifier")?;
            Ok(ExecutionResult::general_error())
        };
        if let Some(name) = options.targets().next().filter(|name| !assignable(name)) {
            return wrong(name);
        }
        let (line, status) = options.read(input)?;
        let ifs = ctx.shell.ifs().into_owned();
        if options.array.is_some() {
            assign_array(ctx.shell, &options, &line, &ifs)?;
            return Ok(ExecutionResult::new(status));
        }
        let mut words = Words::new(&line, &ifs);
        for (at, name) in options.targets().enumerate() {
            if !assignable(name) {
                return wrong(name);
            }
            let value = options.value(&line, &mut words, at).to_owned();
            expansion::assign_to_named_parameter(ctx.shell, &ctx.params, name, value).await?;
            if ctx.shell.options().export_variables_on_modification
                && let Some((_, var)) = ctx.shell.env_mut().get_mut(name)
            {
                var.export();
            }
        }
        Ok(ExecutionResult::new(status))
    }
}

fn assignable(name: &str) -> bool {
    let name = name
        .strip_suffix(']')
        .and_then(|name| name.split_once('['))
        .map_or(name, |(name, _)| name);
    valid_variable_name(name)
}

/// Reads into variables to which assigning runs nothing. Decides before it reads.
fn fast(
    ctx: &mut ExecutionContext<'_, DefaultShellExtensions>,
    args: &[CommandArg],
) -> Option<Result<u8, Error>> {
    let mut words = args.iter().skip(1).map(|arg| match arg {
        CommandArg::String(word) => Some(word.as_str()),
        CommandArg::Assignment(_) => None,
    });
    if words.clone().any(|word| word.is_none()) {
        return None;
    }
    let options = Options::parse(words.by_ref().flatten())?;
    for name in options.targets() {
        let var = ctx.shell.env_var(name);
        if !valid_variable_name(name)
            || var.is_some_and(|v| {
                v.is_treated_as_integer() || v.is_treated_as_nameref() || v.is_readonly()
            })
        {
            return None;
        }
    }
    let input = input(ctx, &options)?;
    Some((|| {
        let (line, status) = options.read(input)?;
        let ifs = ctx.shell.ifs().into_owned();
        if options.array.is_some() {
            assign_array(ctx.shell, &options, &line, &ifs)?;
            return Ok(status);
        }
        let mut words = Words::new(&line, &ifs);
        let export = ctx.shell.options().export_variables_on_modification;
        for (at, name) in options.targets().enumerate() {
            let value = options.value(&line, &mut words, at).to_owned();
            ctx.shell.env_mut().update_or_add(
                name,
                ShellValueLiteral::Scalar(value),
                |var| {
                    if export {
                        var.export();
                    }
                    Ok(())
                },
                EnvironmentLookup::Anywhere,
                EnvironmentScope::Global,
            )?;
        }
        Ok(status)
    })())
}

fn assign_array(
    shell: &mut Shell,
    options: &Options<'_>,
    line: &Line,
    ifs: &str,
) -> Result<(), Error> {
    let mut words = Words::new(line, ifs);
    let words: Vec<_> = if options.exact {
        vec![(None, line.text.clone())]
    } else {
        std::iter::from_fn(|| words.next().map(|word| (None, word.to_owned()))).collect()
    };
    shell.env_mut().update_or_add(
        options.array.unwrap_or_default(),
        ShellValueLiteral::Array(ArrayLiteral::new(words)),
        |_| Ok(()),
        EnvironmentLookup::Anywhere,
        EnvironmentScope::Global,
    )
}

/// The input, unless it is missing or a terminal, and its kind.
fn input(
    ctx: &ExecutionContext<'_, DefaultShellExtensions>,
    options: &Options<'_>,
) -> Option<(OpenFile, SFlag)> {
    let file = ctx.try_fd(options.fd.into())?;
    if matches!(file, OpenFile::Stream(_)) {
        return None;
    }
    let fd = file.try_borrow_as_fd().ok()?;
    let kind = SFlag::from_bits_truncate(fstat(fd).ok()?.st_mode) & SFlag::S_IFMT;
    if kind == SFlag::S_IFDIR || (kind == SFlag::S_IFCHR && isatty(fd).unwrap_or(true)) {
        return None;
    }
    Some((file, kind))
}

struct Options<'a> {
    raw: bool,
    end: u8,
    /// Reads exactly `limit` characters, whatever they are.
    exact: bool,
    limit: Option<usize>,
    timeout: Option<Duration>,
    fd: i32,
    array: Option<&'a str>,
    names: Vec<&'a str>,
}

impl<'a> Options<'a> {
    fn parse(mut args: impl Iterator<Item = &'a str>) -> Option<Self> {
        let mut options = Self {
            raw: false,
            end: b'\n',
            exact: false,
            limit: None,
            timeout: None,
            fd: 0,
            array: None,
            names: Vec::new(),
        };
        while let Some(arg) = args.next() {
            let Some(mut flags) = arg.strip_prefix('-').filter(|flags| !flags.is_empty()) else {
                options.names.push(arg);
                break;
            };
            if flags == "-" {
                break;
            }
            while let Some(flag) = flags.chars().next() {
                flags = &flags[flag.len_utf8()..];
                if matches!(flag, 'r' | 's') {
                    options.raw |= flag == 'r';
                    continue;
                }
                let value = if flags.is_empty() {
                    args.next()?
                } else {
                    std::mem::take(&mut flags)
                };
                match flag {
                    'a' => options.array = Some(value),
                    'd' => options.end = *value.as_bytes().first().unwrap_or(&0),
                    'n' | 'N' => {
                        options.exact |= flag == 'N';
                        options.limit = Some(value.parse().ok()?);
                    }
                    // Only a terminal shows the prompt.
                    'p' => {}
                    't' => {
                        let seconds = value.parse().ok().filter(|s| *s >= 0.0)?;
                        options.timeout = Duration::try_from_secs_f64(seconds).ok();
                    }
                    'u' => options.fd = value.parse().ok().filter(|fd| *fd >= 0)?,
                    _ => return None,
                }
            }
        }
        options.names.extend(args);
        Some(options)
    }

    fn targets(&self) -> impl Iterator<Item = &'a str> + use<'a> {
        let default = self.array.is_none() && self.names.is_empty();
        let names = if self.array.is_some() {
            Vec::new()
        } else {
            self.names.clone()
        };
        self.array
            .into_iter()
            .chain(names)
            .chain(default.then_some("REPLY"))
    }

    /// The value of the variable at a place.
    fn value<'l>(&self, line: &'l Line, words: &mut Words<'l>, at: usize) -> &'l str {
        if self.names.is_empty() || (self.exact && at == 0) {
            &line.text
        } else if self.exact {
            ""
        } else if at + 1 < self.names.len() {
            words.next().unwrap_or_default()
        } else {
            words.rest()
        }
    }

    /// Reads up to the end of the line and not a byte further.
    fn read(&self, (mut file, kind): (OpenFile, SFlag)) -> Result<(Line, u8), Error> {
        let mut line = Line::default();
        // Files can go back to a place. They and devices never wait, and macOS can't say that
        // a device is ready.
        let seekable = kind == SFlag::S_IFREG;
        let waits = !seekable && kind != SFlag::S_IFCHR;
        let deadline = self.timeout.and_then(|t| Instant::now().checked_add(t));
        if self.timeout == Some(Duration::ZERO) {
            let ready = !waits || poll_for_input(&file, Duration::ZERO)?;
            return Ok((line, u8::from(!ready)));
        }
        if self.limit == Some(0) {
            return Ok((line, 0));
        }
        let mut block = [0; 4096];
        let mut size = if seekable { 512 } else { 1 };
        let status = 'status: loop {
            if waits
                && let Some(deadline) = deadline
                && !poll_for_input(&file, deadline.saturating_duration_since(Instant::now()))?
            {
                break 142;
            }
            let count = match file.read(&mut block[..size]) {
                Ok(0) => break 1,
                Ok(count) => count,
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                // A signal ends the shell.
                Err(e) if e.kind() == ErrorKind::TimedOut => break 142,
                Err(e) => return Err(e.into()),
            };
            for (at, byte) in block[..count].iter().enumerate() {
                if self.take(&mut line, *byte) {
                    if at + 1 < count {
                        let back = i64::try_from(count - at - 1).unwrap_or_default();
                        let fd = file.try_borrow_as_fd()?;
                        lseek(fd, -back, Whence::SeekCur).map_err(std::io::Error::from)?;
                    }
                    break 'status 0;
                }
            }
            if seekable {
                size = block.len();
            }
        };
        if line.protects && status == 142 {
            line.bytes.push(b'\\');
        }
        line.finish();
        Ok((line, status))
    }

    /// Adds a byte. Returns whether it ends the line.
    fn take(&self, line: &mut Line, byte: u8) -> bool {
        if std::mem::take(&mut line.protects) {
            if byte == b'\n' {
                return false;
            }
            line.protected.push(line.bytes.len());
        } else if byte == b'\\' && !self.raw {
            line.protects = true;
            return false;
        } else if byte == self.end && !self.exact {
            return true;
        }
        if byte == 0 {
            return false;
        }
        line.bytes.push(byte);
        let Some(limit) = self.limit else {
            return false;
        };
        match byte {
            _ if line.missing > 0 => line.missing -= 1,
            0xc2..0xe0 => line.missing = 1,
            0xe0..0xf0 => line.missing = 2,
            0xf0..0xf5 => line.missing = 3,
            _ => {}
        }
        line.characters += usize::from(line.missing == 0);
        line.characters == limit
    }
}

#[derive(Default)]
struct Line {
    bytes: Vec<u8>,
    text: String,
    /// The places that a backslash protects, in order.
    protected: Vec<usize>,
    /// The next character is one of them.
    protects: bool,
    characters: usize,
    /// What the character that began still needs.
    missing: u8,
}

impl Line {
    fn finish(&mut self) {
        self.text = match String::from_utf8(std::mem::take(&mut self.bytes)) {
            Ok(text) => text,
            Err(error) => {
                // A variable holds text only, so other bytes become the characters with
                // their numbers.
                let mut text = String::new();
                let mut protected = std::mem::take(&mut self.protected).into_iter().peekable();
                let mut at = 0;
                let mut add = |text: &mut String, c: char, length: usize| {
                    if protected.next_if_eq(&at).is_some() {
                        self.protected.push(text.len());
                    }
                    at += length;
                    text.push(c);
                };
                for chunk in error.as_bytes().utf8_chunks() {
                    chunk
                        .valid()
                        .chars()
                        .for_each(|c| add(&mut text, c, c.len_utf8()));
                    chunk
                        .invalid()
                        .iter()
                        .for_each(|b| add(&mut text, char::from(*b), 1));
                }
                text
            }
        };
    }
}

/// Splits a line at the characters of `IFS`, except at protected ones.
struct Words<'a> {
    line: &'a Line,
    ifs: &'a str,
    at: usize,
}

impl<'a> Words<'a> {
    fn new(line: &'a Line, ifs: &'a str) -> Self {
        let mut words = Self { line, ifs, at: 0 };
        words.skip_blanks();
        words
    }

    /// The character at a place that separates words, and whether it is a blank.
    fn separator(&self, at: usize) -> Option<(char, bool)> {
        let c = self.line.text[at..].chars().next()?;
        (self.ifs.contains(c) && self.line.protected.binary_search(&at).is_err())
            .then_some((c, matches!(c, ' ' | '\t' | '\n')))
    }

    fn skip_blanks(&mut self) {
        while let Some((_, true)) = self.separator(self.at) {
            self.at += 1;
        }
    }

    fn range(&mut self) -> Option<Range<usize>> {
        let text = &self.line.text;
        if self.at == text.len() {
            return None;
        }
        let start = self.at;
        let mut end = text.len();
        for (at, _) in text[start..].char_indices() {
            if let Some((c, blank)) = self.separator(start + at) {
                end = start + at;
                self.at = end + c.len_utf8();
                self.skip_blanks();
                // Blanks around another separator belong to it.
                if blank && let Some((c, false)) = self.separator(self.at) {
                    self.at += c.len_utf8();
                    self.skip_blanks();
                }
                return Some(start..end);
            }
        }
        self.at = end;
        Some(start..end)
    }

    fn next(&mut self) -> Option<&'a str> {
        self.range().map(|range| &self.line.text[range])
    }

    /// The last variable gets all that is left, without the separator after a last word.
    fn rest(&mut self) -> &'a str {
        let start = self.at;
        let Some(word) = self.range() else {
            return "";
        };
        if self.at == self.line.text.len() {
            return &self.line.text[word];
        }
        // Here a backslash protects no blank.
        let blank = |c| matches!(c, ' ' | '\t' | '\n') && self.ifs.contains(c);
        self.line.text[start..].trim_end_matches(blank)
    }
}
