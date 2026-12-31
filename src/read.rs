use brush_core::{
    CommandArg, Error, ExecutionContext, ExecutionResult, Shell,
    builtins::{
        Builtin, ContentOptions, ContentType, Invocation, ParseArgs, Registration, UsageError,
    },
    env::{EnvironmentLookup, EnvironmentScope, valid_variable_name},
    expansion,
    extensions::DefaultShellExtensions,
    fields::Words,
    openfiles::OpenFile,
    sys::poll::poll_for_input,
    variables::{ArrayLiteral, ShellValueLiteral, ShellVariable},
};
use nix::{
    sys::stat::{SFlag, fstat},
    unistd::{Whence, isatty, lseek},
};
use std::{
    io::{BufRead as _, BufReader, ErrorKind, Read as _, Write as _},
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
        let options = Options::parse(self.0.iter().map(String::as_str));
        if let Some(time) = options.as_ref().and_then(|o| o.wrong_time) {
            writeln!(ctx.stderr(), "read: {time}: invalid timeout specification")?;
            return Ok(ExecutionResult::general_error());
        }
        let input = options.and_then(|o| Some((input(&ctx, o.fd)?, o)));
        let Some((input, mut options)) = input else {
            let args = std::iter::once(ctx.command_name.clone()).chain(self.0);
            let args = args.map(CommandArg::String).collect();
            return Self::general().execute(ctx, args).await;
        };
        options.limit_time(ctx.shell, input.1);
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
        let mut words = Words::new(&line.text, &line.protected, &ifs);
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

/// The words after the name of a command, unless one is an assignment.
fn words(args: &[CommandArg]) -> Option<impl Iterator<Item = &str>> {
    let words = args.iter().skip(1).map(|arg| match arg {
        CommandArg::String(word) => Some(word.as_str()),
        CommandArg::Assignment(_) => None,
    });
    let plain = words.clone().all(|word| word.is_some());
    plain.then(|| words.flatten())
}

/// Whether assigning to a variable runs nothing.
fn plain(shell: &Shell, name: &str) -> bool {
    let special = |v: &ShellVariable| {
        v.is_treated_as_integer() || v.is_treated_as_nameref() || v.is_readonly()
    };
    valid_variable_name(name) && !shell.env_var(name).is_some_and(special)
}

/// Reads into variables to which assigning runs nothing. Decides before it reads.
fn fast(
    ctx: &mut ExecutionContext<'_, DefaultShellExtensions>,
    args: &[CommandArg],
) -> Option<Result<u8, Error>> {
    let mut options = Options::parse(words(args)?)?;
    if options.wrong_time.is_some() || !options.targets().all(|name| plain(ctx.shell, name)) {
        return None;
    }
    let input = input(ctx, options.fd)?;
    options.limit_time(ctx.shell, input.1);
    Some((|| {
        let (line, status) = options.read(input)?;
        let ifs = ctx.shell.ifs().into_owned();
        if options.array.is_some() {
            assign_array(ctx.shell, &options, &line, &ifs)?;
            return Ok(status);
        }
        let mut words = Words::new(&line.text, &line.protected, &ifs);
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
    let mut words = Words::new(&line.text, &line.protected, ifs);
    let words: Vec<_> = if options.exact {
        vec![(None, line.text.clone())]
    } else {
        std::iter::from_fn(|| words.next_word().map(|word| (None, word.to_owned()))).collect()
    };
    shell.env_mut().update_or_add(
        options.array.unwrap_or_default(),
        ShellValueLiteral::Array(ArrayLiteral::new(words)),
        |_| Ok(()),
        EnvironmentLookup::Anywhere,
        EnvironmentScope::Global,
    )
}

/// `mapfile` without `-C`. The general one takes single bytes, ends at some control characters
/// and loses bytes that are no text. It still reports wrong options.
pub fn map_file(
    ctx: &mut ExecutionContext<'_, DefaultShellExtensions>,
    args: &[CommandArg],
) -> Option<Result<u8, Error>> {
    let mut words = words(args)?;
    let (mut end, mut chop, mut most, mut skip, mut fd) = (b'\n', false, 0, 0_usize, 0);
    let mut origin = None;
    let name = each_option(&mut words, "dnOsuCc", |flag, value| {
        match flag {
            'd' => end = *value.as_bytes().first().unwrap_or(&0),
            't' => chop = true,
            'n' => most = value.parse().ok()?,
            's' => skip = value.parse().ok()?,
            'u' => fd = value.parse().ok().filter(|fd| *fd >= 0)?,
            'O' => origin = Some(value.parse::<u32>().ok()?.to_string()),
            _ => return None,
        }
        Some(())
    })?;
    let name = name.or_else(|| words.next()).unwrap_or("MAPFILE");
    if !valid_variable_name(name) {
        let command = &ctx.command_name;
        let said = writeln!(ctx.stderr(), "{command}: `{name}': not a valid identifier");
        return Some(
            said.map(|()| if name.is_empty() { 2 } else { 1 })
                .map_err(Into::into),
        );
    }
    let keys = |v: &ShellVariable| v.value().is_associative_array();
    if !plain(ctx.shell, name) || ctx.shell.env_var(name).is_some_and(keys) {
        return None;
    }
    let (file, kind) = input(ctx, fd).filter(|(_, kind)| *kind != SFlag::S_IFDIR)?;
    Some((|| {
        let seekable = kind == SFlag::S_IFREG;
        // Others may read what follows the last line.
        let ahead = if most == 0 || seekable { 1 << 16 } else { 1 };
        let waits = !seekable && kind != SFlag::S_IFCHR;
        let mut input = BufReader::with_capacity(ahead, Input { file, waits });
        let mut lines = Vec::new();
        let mut status = 0;
        while most == 0 || lines.len() < most {
            let mut line = Line::default();
            match input.read_until(end, &mut line.bytes) {
                Ok(0) => break,
                Ok(_) if skip > 0 => skip -= 1,
                Ok(_) => {
                    if chop && line.bytes.last() == Some(&end) {
                        line.bytes.pop();
                    }
                    let nul = line.bytes.iter().position(|byte| *byte == 0);
                    line.bytes.truncate(nul.unwrap_or(line.bytes.len()));
                    line.finish();
                    lines.push((None, line.text));
                }
                // A signal ends the shell.
                Err(e) if e.kind() == ErrorKind::TimedOut => {
                    status = 142;
                    break;
                }
                Err(e) => return Err(e.into()),
            }
        }
        if seekable && !input.buffer().is_empty() {
            let back = i64::try_from(input.buffer().len()).unwrap_or_default();
            let fd = input.get_ref().file.try_borrow_as_fd()?;
            lseek(fd, -back, Whence::SeekCur).map_err(std::io::Error::from)?;
        }
        let env = ctx.shell.env_mut();
        if let Some(line) = lines.first_mut() {
            line.0.clone_from(&origin);
        }
        let lines = ShellValueLiteral::Array(ArrayLiteral::new(lines));
        if origin.is_some()
            && let Some((_, var)) = env.get_mut(name)
        {
            var.assign(lines, true)?;
            return Ok(status);
        }
        env.update_or_add(
            name,
            lines,
            |_| Ok(()),
            EnvironmentLookup::Anywhere,
            EnvironmentScope::Global,
        )?;
        Ok(status)
    })())
}

struct Input {
    file: OpenFile,
    /// It may have nothing yet, and a signal must end the wait.
    waits: bool,
}

impl std::io::Read for Input {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.waits && !brush_core::sys::poll::wait_for_read(&self.file, None)? {
            return Err(ErrorKind::TimedOut.into());
        }
        self.file.read(buf)
    }
}

/// The input, unless it is missing or a terminal, and its kind.
fn input(ctx: &ExecutionContext<'_, DefaultShellExtensions>, fd: i32) -> Option<(OpenFile, SFlag)> {
    let file = ctx.try_fd(fd)?;
    if matches!(file, OpenFile::Stream(_)) {
        return None;
    }
    let fd = file.try_borrow_as_fd().ok()?;
    let kind = SFlag::from_bits_truncate(fstat(fd).ok()?.st_mode) & SFlag::S_IFMT;
    if kind == SFlag::S_IFCHR && isatty(fd).unwrap_or(true) {
        return None;
    }
    Some((file, kind))
}

/// Goes through the options, each with its value if `valued` names it. Returns the first word
/// that is none, unless `--` ended them.
fn each_option<'a>(
    args: &mut impl Iterator<Item = &'a str>,
    valued: &str,
    mut take: impl FnMut(char, &'a str) -> Option<()>,
) -> Option<Option<&'a str>> {
    while let Some(arg) = args.next() {
        let Some(mut flags) = arg.strip_prefix('-').filter(|flags| !flags.is_empty()) else {
            return Some(Some(arg));
        };
        if flags == "-" {
            break;
        }
        while let Some(flag) = flags.chars().next() {
            flags = &flags[flag.len_utf8()..];
            let value = if !valued.contains(flag) {
                ""
            } else if flags.is_empty() {
                args.next()?
            } else {
                std::mem::take(&mut flags)
            };
            take(flag, value)?;
        }
    }
    Some(None)
}

struct Options<'a> {
    raw: bool,
    end: u8,
    /// Reads exactly `limit` characters, whatever they are.
    exact: bool,
    limit: Option<usize>,
    timeout: Option<Duration>,
    wrong_time: Option<&'a str>,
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
            wrong_time: None,
            fd: 0,
            array: None,
            names: Vec::new(),
        };
        let name = each_option(&mut args, "adnNptu", |flag, value| {
            match flag {
                'r' => options.raw = true,
                's' => {}
                'a' => options.array = Some(value),
                'd' => options.end = *value.as_bytes().first().unwrap_or(&0),
                'n' | 'N' => {
                    options.exact |= flag == 'N';
                    options.limit = Some(value.parse().ok()?);
                }
                // Only a terminal shows the prompt.
                'p' => {}
                't' => match seconds(value) {
                    Some(seconds) => {
                        options.timeout = Duration::try_from_secs_f64(seconds).ok();
                    }
                    None => options.wrong_time = options.wrong_time.or(Some(value)),
                },
                'u' => options.fd = value.parse().ok().filter(|fd| *fd >= 0)?,
                _ => return None,
            }
            Some(())
        })?;
        options.names.extend(name.into_iter().chain(args));
        Some(options)
    }

    /// `TMOUT` counts where no option says how long to wait. Files never wait.
    fn limit_time(&mut self, shell: &Shell, kind: SFlag) {
        if self.timeout.is_none() && kind != SFlag::S_IFREG {
            let seconds = shell.env_str("TMOUT").and_then(|value| seconds(&value));
            self.timeout = seconds
                .filter(|seconds| *seconds > 0.0)
                .and_then(|seconds| Duration::try_from_secs_f64(seconds).ok());
        }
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
            words.next_word().unwrap_or_default()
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
        let waits = !seekable && kind != SFlag::S_IFCHR && kind != SFlag::S_IFDIR;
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
            // There is always more in /dev/zero, and in a pipe that somebody keeps filling.
            let late = !seekable && deadline.is_some_and(|end| Instant::now() >= end);
            if late || waits && !brush_core::sys::poll::wait_for_read(&file, deadline)? {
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

/// A time as Bash takes it: digits with at most one dot. Rust's numbers can also have an
/// exponent, or be `inf`.
fn seconds(value: &str) -> Option<f64> {
    let plain = |b: u8| b.is_ascii_digit() || matches!(b, b'.' | b'+' | b'-');
    let seconds: f64 = value.parse().ok().filter(|_| value.bytes().all(plain))?;
    (seconds >= 0.0).then_some(seconds)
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
