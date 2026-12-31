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
    sys::poll::{Input, Kind},
    terminal::{AutoModeGuard, Settings},
    traps::Watch,
    variables::{ArrayLiteral, ShellValueLiteral, ShellVariable},
};
use nix::{
    sys::termios::{LocalFlags, tcgetattr},
    unistd::{Whence, lseek},
};
use std::{
    io::{BufRead as _, BufReader, ErrorKind, Read as _, Write as _},
    sync::OnceLock,
    time::{Duration, Instant},
};

/// Reads a line like Bash. The general `read` drops control characters, forgets which
/// characters a backslash protects and takes more of the shell's own input than the line. At a
/// terminal it takes the keys for signals and editing as text.
/// It still reports wrong options, and reads what somebody types into an interactive shell.
pub type Read = Reader<false>;

/// `mapfile` without `-C`. The general one takes single bytes, ends at some control characters
/// and loses bytes that are no text. It still reports wrong options.
pub type MapFile = Reader<true>;

pub struct Reader<const LINES: bool>(Vec<String>);

impl<const LINES: bool> Reader<LINES> {
    pub fn wrap(builtin: &mut Registration<DefaultShellExtensions>) {
        let general = std::mem::replace(builtin, Registration::of::<Self>());
        let _ = Self::place().set(general);
        builtin.set_fast(if LINES { map_file } else { fast });
    }

    fn place() -> &'static OnceLock<Registration<DefaultShellExtensions>> {
        static GENERAL: [OnceLock<Registration<DefaultShellExtensions>>; 2] =
            [const { OnceLock::new() }; 2];
        &GENERAL[usize::from(LINES)]
    }

    fn general() -> &'static Registration<DefaultShellExtensions> {
        Self::place()
            .get()
            .expect("only a wrapped one is registered")
    }
}

impl<const LINES: bool> ParseArgs for Reader<LINES> {
    fn content(name: &str, kind: ContentType, options: &ContentOptions) -> Result<String, Error> {
        Self::general().content(name, kind, options)
    }

    fn parse(invocation: Invocation<'_>) -> Result<Self, UsageError> {
        let args = invocation.into_args().into_iter();
        Ok(Self(args.map(String::from).collect()))
    }
}

impl<const LINES: bool> Builtin<DefaultShellExtensions> for Reader<LINES> {
    type Error = Error;

    async fn execute(self, ctx: ExecutionContext<'_>) -> Result<ExecutionResult, Error> {
        if LINES {
            return self.map_file(ctx).await;
        }
        let options = Options::parse(self.0.iter().map(String::as_str));
        if let Some(time) = options.as_ref().and_then(|o| o.wrong_time) {
            writeln!(ctx.stderr(), "read: {time}: invalid timeout specification")?;
            return Ok(ExecutionResult::general_error());
        }
        let input = options.and_then(|o| Some((input(&ctx, o.fd)?, o)));
        let input = input.filter(|(input, o)| !(o.edits && input.kind == Kind::Terminal));
        let Some((mut input, mut options)) = input else {
            let args = self.args(&ctx);
            return Self::general().execute(ctx, args).await;
        };
        options.limit_time(ctx.shell, &input);
        let mut stderr = ctx.stderr();
        let mut wrong = |name: &str| {
            writeln!(stderr, "read: `{name}': not a valid identifier")?;
            Ok(ExecutionResult::general_error())
        };
        if let Some(name) = options.targets().next().filter(|name| !assignable(name)) {
            return wrong(name);
        }
        let terminal = input.kind == Kind::Terminal && options.timeout != Some(Duration::ZERO);
        // Before the prompt: who sees it may type a password at once.
        let mode = terminal.then(|| options.set_up(&input.file));
        if terminal && let Some(prompt) = options.prompt {
            let mut stderr = ctx.stderr();
            // Bash reads as well where nobody can see the prompt.
            let _ = write!(stderr, "{prompt}").and_then(|()| stderr.flush());
        }
        let mut line = Line::default();
        input.deadline = options.deadline();
        let status = loop {
            input.traps = ctx.shell.watch_traps();
            if let Some(status) = options.read(&mut input, &mut line)? {
                break status;
            }
            if let Some(ended) = ctx.shell.run_signal_handlers(&ctx.params).await? {
                return Ok(ended);
            }
        };
        drop(mode);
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

impl<const LINES: bool> Reader<LINES> {
    fn args(self, ctx: &ExecutionContext<'_>) -> Vec<CommandArg> {
        let args = std::iter::once(ctx.command_name.clone()).chain(self.0);
        args.map(CommandArg::String).collect()
    }

    async fn map_file(self, ctx: ExecutionContext<'_>) -> Result<ExecutionResult, Error> {
        let args = self.args(&ctx);
        let mut map = match Map::new(&ctx, &args) {
            None => return Self::general().execute(ctx, args).await,
            Some(Err(status)) => return Ok(ExecutionResult::new(status)),
            Some(Ok(map)) => map,
        };
        loop {
            if let Some(status) = map.read(ctx.shell.watch_traps())? {
                map.assign(ctx.shell)?;
                return Ok(ExecutionResult::new(status));
            }
            if let Some(ended) = ctx.shell.run_signal_handlers(&ctx.params).await? {
                return Ok(ended);
            }
        }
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

/// Whether a signal handler could have to run before the input is there.
fn may_stop(shell: &Shell, input: &Input) -> bool {
    input.waits() && shell.watch_traps().is_some()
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
    let mut input = input(ctx, options.fd)?;
    if input.kind == Kind::Terminal || may_stop(ctx.shell, &input) {
        return None;
    }
    options.limit_time(ctx.shell, &input);
    input.deadline = options.deadline();
    Some((|| {
        let mut line = Line::default();
        let status = options.read(&mut input, &mut line)?.unwrap_or(142);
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

/// Fills the array at once where no signal handler can come in between.
fn map_file(
    ctx: &mut ExecutionContext<'_, DefaultShellExtensions>,
    args: &[CommandArg],
) -> Option<Result<u8, Error>> {
    let mut map = match Map::new(ctx, args)? {
        Ok(map) if may_stop(ctx.shell, map.input.get_ref()) => return None,
        Ok(map) => map,
        Err(status) => return Some(Ok(status)),
    };
    Some((|| {
        let status = map.read(None)?.unwrap_or(142);
        map.assign(ctx.shell)?;
        Ok(status)
    })())
}

/// What `mapfile` does, and how far it is.
struct Map<'a> {
    name: &'a str,
    origin: Option<String>,
    end: u8,
    chop: bool,
    most: usize,
    skip: usize,
    input: BufReader<Input>,
    /// The one that has begun.
    line: Line,
    lines: Vec<(Option<String>, String)>,
}

impl<'a> Map<'a> {
    /// Returns the status if the name can't be one, and nothing if the general builtin has to do it.
    fn new(
        ctx: &ExecutionContext<'_, DefaultShellExtensions>,
        args: &'a [CommandArg],
    ) -> Option<Result<Self, u8>> {
        let mut words = words(args)?;
        let (mut end, mut chop, mut most, mut skip, mut fd) = (b'\n', false, 0, 0, 0);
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
            let _ = writeln!(ctx.stderr(), "{command}: `{name}': not a valid identifier");
            return Some(Err(if name.is_empty() { 2 } else { 1 }));
        }
        let keys = |v: &ShellVariable| v.value().is_associative_array();
        if !plain(ctx.shell, name) || ctx.shell.env_var(name).is_some_and(keys) {
            return None;
        }
        let input = input(ctx, fd).filter(|input| input.kind != Kind::Folder)?;
        // Others may read what follows the last line.
        let whole = match input.kind {
            Kind::File => true,
            Kind::Terminal => most == 0 || gives_lines(&input.file),
            _ => most == 0,
        };
        let ahead = if whole { 1 << 16 } else { 1 };
        Some(Ok(Self {
            name,
            origin,
            end,
            chop,
            most,
            skip,
            input: BufReader::with_capacity(ahead, input),
            line: Line::default(),
            lines: Vec::new(),
        }))
    }

    /// Returns the status, or nothing if a signal handler has to run before this can go on.
    fn read(&mut self, traps: Option<Watch>) -> Result<Option<u8>, Error> {
        self.input.get_mut().traps = traps;
        while self.most == 0 || self.lines.len() < self.most {
            match self.input.read_until(self.end, &mut self.line.bytes) {
                Ok(_) => {}
                Err(e) if e.kind() == Input::TRAPPED => return Ok(None),
                // A signal ends the shell.
                Err(e) if e.kind() == ErrorKind::TimedOut => return Ok(Some(142)),
                Err(e) => return Err(e.into()),
            }
            let mut line = std::mem::take(&mut self.line);
            if line.bytes.is_empty() {
                break;
            }
            if self.skip > 0 {
                self.skip -= 1;
                continue;
            }
            if self.chop && line.bytes.last() == Some(&self.end) {
                line.bytes.pop();
            }
            let nul = line.bytes.iter().position(|byte| *byte == 0);
            line.bytes.truncate(nul.unwrap_or(line.bytes.len()));
            line.finish();
            self.lines.push((None, line.text));
        }
        let input = self.input.get_ref();
        if input.kind == Kind::File && !self.input.buffer().is_empty() {
            let back = i64::try_from(self.input.buffer().len()).unwrap_or_default();
            let fd = input.file.try_borrow_as_fd()?;
            lseek(fd, -back, Whence::SeekCur).map_err(std::io::Error::from)?;
        }
        Ok(Some(0))
    }

    fn assign(mut self, shell: &mut Shell) -> Result<(), Error> {
        let env = shell.env_mut();
        if let Some(line) = self.lines.first_mut() {
            line.0.clone_from(&self.origin);
        }
        let lines = ShellValueLiteral::Array(ArrayLiteral::new(self.lines));
        if self.origin.is_some()
            && let Some((_, var)) = env.get_mut(self.name)
        {
            return var.assign(lines, true);
        }
        env.update_or_add(
            self.name,
            lines,
            |_| Ok(()),
            EnvironmentLookup::Anywhere,
            EnvironmentScope::Global,
        )
    }
}

/// Whether a terminal gives one line at a time, so that a large block takes nothing from others.
/// Only with a block does Ctrl-D after some text go on with the line, as in Bash.
fn gives_lines(terminal: &OpenFile) -> bool {
    let mode = terminal.try_borrow_as_fd().ok().map(tcgetattr);
    mode.is_some_and(|mode| mode.is_ok_and(|mode| mode.local_flags.contains(LocalFlags::ICANON)))
}

/// The input, unless it is missing. Ctrl-C would end an interactive shell, so the general `read`
/// takes it from a terminal there.
fn input(ctx: &ExecutionContext<'_, DefaultShellExtensions>, fd: i32) -> Option<Input> {
    let file = ctx.try_fd(fd)?;
    if matches!(file, OpenFile::Stream(_)) {
        return None;
    }
    let typed = |input: &Input| input.kind == Kind::Terminal && ctx.shell.options().interactive;
    Input::new(file).filter(|input| !typed(input))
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
    silent: bool,
    /// Has a line editor at a terminal. The general `read` says that there is none.
    edits: bool,
    prompt: Option<&'a str>,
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
            silent: false,
            edits: false,
            prompt: None,
            fd: 0,
            array: None,
            names: Vec::new(),
        };
        let name = each_option(&mut args, "adinNptu", |flag, value| {
            match flag {
                'r' => options.raw = true,
                's' => options.silent = true,
                'e' => options.edits = true,
                // The text to begin with, only for the editor.
                'i' => {}
                'a' => options.array = Some(value),
                'd' => options.end = *value.as_bytes().first().unwrap_or(&0),
                'n' | 'N' => {
                    options.exact |= flag == 'N';
                    options.limit = Some(value.parse().ok()?);
                }
                'p' => options.prompt = Some(value),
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
    fn limit_time(&mut self, shell: &Shell, input: &Input) {
        if self.timeout.is_none() && input.kind != Kind::File {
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

    fn by_line(&self) -> bool {
        self.limit.is_none() && self.end == b'\n'
    }

    /// Sets up a terminal that has to hide the text, or to give each key at once. It is as before
    /// when the guard is dropped, also if a signal ends the shell.
    fn set_up(&self, terminal: &OpenFile) -> Option<AutoModeGuard> {
        let settings = Settings {
            echo_input: self.silent.then_some(false),
            line_input: (!self.by_line()).then_some(false),
            ..Settings::default()
        };
        if settings.echo_input.is_none() && settings.line_input.is_none() {
            return None;
        }
        let guard = AutoModeGuard::new(terminal.clone()).ok()?;
        guard.apply_settings(&settings).ok()?;
        Some(guard)
    }

    fn deadline(&self) -> Option<Instant> {
        self.timeout.and_then(|t| Instant::now().checked_add(t))
    }

    /// Reads up to the end of the line and not a byte further. Returns the status, or nothing if a
    /// signal handler has to run before this can go on.
    fn read(&self, input: &mut Input, line: &mut Line) -> Result<Option<u8>, Error> {
        if self.timeout == Some(Duration::ZERO) {
            return Ok(Some(u8::from(!input.ready()?)));
        }
        if self.limit == Some(0) {
            return Ok(Some(0));
        }
        let seekable = input.kind == Kind::File;
        let mut block = [0; 4096];
        let mut size = match input.kind {
            Kind::File => 512,
            Kind::Terminal if self.by_line() && gives_lines(&input.file) => block.len(),
            _ => 1,
        };
        let status = 'status: loop {
            // There is always more in /dev/zero, and in a pipe that somebody keeps filling.
            if !seekable && input.deadline.is_some_and(|end| Instant::now() >= end) {
                break 142;
            }
            let count = match input.read(&mut block[..size]) {
                Ok(0) => break 1,
                Ok(count) => count,
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(e) if e.kind() == Input::TRAPPED => return Ok(None),
                Err(e) if e.kind() == ErrorKind::TimedOut => break 142,
                Err(e) => return Err(e.into()),
            };
            for (at, byte) in block[..count].iter().enumerate() {
                if self.take(line, *byte) {
                    if at + 1 < count {
                        let back = i64::try_from(count - at - 1).unwrap_or_default();
                        let fd = input.file.try_borrow_as_fd()?;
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
        Ok(Some(status))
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
