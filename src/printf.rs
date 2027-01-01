use brush_core::{
    CommandArg, Error, ExecutionContext, ExecutionResult,
    builtins::{
        Builtin, ContentOptions, ContentType, Invocation, ParseArgs, Registration, UsageError,
    },
    extensions::DefaultShellExtensions,
    openfiles::{OpenFile, OpenFiles, Stream},
};
use std::{
    io::{self, Read, Write},
    os::fd::{BorrowedFd, OwnedFd},
    sync::{Arc, Mutex, OnceLock},
};

static FORMATTER: OnceLock<Registration<DefaultShellExtensions>> = OnceLock::new();

/// Checks the numbers before the general printf formats them. That one prints a bad number's
/// message past every redirect and returns 0.
pub struct Printf(Vec<String>);

impl Printf {
    /// Puts the checks in front of the general printf.
    pub fn wrap(builtin: &mut Registration<DefaultShellExtensions>) {
        crate::clock::start();
        let _ = FORMATTER.set(std::mem::replace(builtin, Registration::of::<Self>()));
    }

    fn formatter() -> &'static Registration<DefaultShellExtensions> {
        FORMATTER
            .get()
            .expect("only a wrapped printf is registered")
    }
}

impl ParseArgs for Printf {
    fn content(name: &str, kind: ContentType, options: &ContentOptions) -> Result<String, Error> {
        Self::formatter().content(name, kind, options)
    }

    fn parse(invocation: Invocation<'_>) -> Result<Self, UsageError> {
        let args = invocation.into_args().into_iter();
        Ok(Self(args.map(String::from).collect()))
    }
}

impl Builtin<DefaultShellExtensions> for Printf {
    type Error = Error;

    async fn execute(mut self, mut ctx: ExecutionContext<'_>) -> Result<ExecutionResult, Error> {
        let shell = &*ctx.shell;
        let valid = check(&mut self.0, ctx.stderr(), |format, second| {
            crate::clock::format(shell, format, second)
        })?;
        let joined = Joined(Arc::new(Mutex::new(io::BufWriter::new(ctx.stdout()))));
        ctx.params
            .set_fd(OpenFiles::STDOUT_FD, OpenFile::Stream(Box::new(joined)));
        let args = std::iter::once(ctx.command_name.clone())
            .chain(self.0)
            .map(CommandArg::String)
            .collect();
        let result = Self::formatter().execute(ctx, args).await?;
        Ok(if valid || !result.is_success() {
            result
        } else {
            ExecutionResult::general_error()
        })
    }
}

/// Joins the pieces that the general printf writes one by one, up to its flush at the end.
struct Joined<W: Write>(Arc<Mutex<io::BufWriter<W>>>);

impl<W: Write> Write for Joined<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.lock().unwrap().flush()
    }
}

impl<W: Write> Read for Joined<W> {
    fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
        Err(io::Error::from_raw_os_error(nix::libc::EBADF))
    }
}

impl<W: Write + Send + 'static> Stream for Joined<W> {
    fn clone_box(&self) -> Box<dyn Stream> {
        Box::new(Self(self.0.clone()))
    }

    fn try_clone_to_owned(&self) -> Result<OwnedFd, Error> {
        Err(io::Error::from_raw_os_error(nix::libc::EBADF).into())
    }

    fn try_borrow_as_fd(&self) -> Result<BorrowedFd<'_>, Error> {
        Err(io::Error::from_raw_os_error(nix::libc::EBADF).into())
    }
}

enum Spec {
    Text,
    Escapes,
    Integer,
    Float,
    /// A time in the format between `%(` and `)T`.
    Time(String),
}

/// Reports each argument that is not the number its format asks for, and leaves the number it
/// starts with, like Bash. Times become text. Returns whether all are fine.
fn check(
    args: &mut Vec<String>,
    mut stderr: impl Write,
    time: impl Fn(&str, i64) -> String,
) -> io::Result<bool> {
    let mut at = 0;
    while let Some(option) = args.get(at).filter(|arg| arg.starts_with("-v")) {
        at += if option == "-v" { 2 } else { 1 };
    }
    at += usize::from(args.get(at).is_some_and(|arg| arg == "--"));
    let Some(format) = args.get_mut(at) else {
        return Ok(true);
    };
    let found = specs(format, &mut stderr)?;
    if format.contains('\\') {
        *format = plain_backslashes(format);
    }
    let Some((specs, mut wrong)) = found else {
        return Ok(true);
    };
    if wrong.is_some() || specs.iter().any(|spec| matches!(spec, Spec::Time(_))) {
        // The general printf sees neither the wrong conversion nor an argument that is missing.
        let first = at + 1;
        let given = args.len() - first;
        let rounds = match (&wrong, specs.len()) {
            (None, each) => given.div_ceil(each).max(1),
            _ => 1,
        };
        args.truncate(first + rounds * specs.len());
        let missing = specs.iter().cycle().take(rounds * specs.len());
        args.extend(missing.skip(given).map(|spec| {
            let value = match spec {
                Spec::Text | Spec::Escapes => "",
                Spec::Integer | Spec::Float => "0",
                Spec::Time(_) => "-1",
            };
            value.to_owned()
        }));
    }
    let mut valid = true;
    for spec in specs.iter().cycle() {
        at += 1;
        let Some(arg) = args.get_mut(at) else {
            break;
        };
        let length = match spec {
            Spec::Text => continue,
            Spec::Escapes => {
                // `\\c` ends all output.
                let last = ends_output(arg);
                if arg.contains('\\') {
                    *arg = escapes(arg);
                }
                if last {
                    args.truncate(at + 1);
                    wrong = None;
                }
                continue;
            }
            Spec::Time(format) => {
                let (second, fine) = second(arg);
                if !fine {
                    writeln!(stderr, "printf: {arg}: invalid number")?;
                    valid = false;
                }
                *arg = time(format, second);
                continue;
            }
            Spec::Integer => integer,
            Spec::Float => float,
        };
        let number = arg.trim_start_matches([' ', '\t', '\n', '\r', '\x0b', '\x0c']);
        let end = length(number.as_bytes());
        // A quote gives the number of the character after it.
        if arg.is_empty() || number.starts_with(['\'', '"']) || (end > 0 && end == number.len()) {
            continue;
        }
        writeln!(stderr, "printf: {arg}: invalid number")?;
        *arg = if end == 0 { "0" } else { &number[..end] }.to_owned();
        valid = false;
    }
    if let Some(wrong) = wrong {
        writeln!(stderr, "printf: {wrong} format character")?;
        valid = false;
    }
    Ok(valid)
}

/// Returns the number in an argument for a time, and whether it is one.
fn second(arg: &str) -> (i64, bool) {
    let number = arg.trim_start_matches([' ', '\t', '\n', '\r', '\x0b', '\x0c']);
    if let Some(quoted) = number.strip_prefix(['\'', '"']) {
        return (
            quoted
                .chars()
                .next()
                .map_or(0, |sign| i64::from(u32::from(sign))),
            true,
        );
    }
    let end = integer(number.as_bytes());
    let start = sign(number.as_bytes());
    let digits = number.get(start..end).unwrap_or_default();
    let (digits, base) = if is_hex(digits.as_bytes()) {
        (&digits[2..], 16)
    } else if digits.starts_with('0') {
        (digits, 8)
    } else {
        (digits, 10)
    };
    let value = match i64::from_str_radix(digits, base) {
        Ok(value) => value,
        Err(_) if digits.is_empty() => 0,
        Err(_) => i64::MAX,
    };
    let value = if number.starts_with('-') {
        -value
    } else {
        value
    };
    (value, end > 0 && end == number.len())
}

/// Doubles the backslashes that are text in Bash, those before `c` and `%`. The general printf ends
/// a format at `\c`, and as long as arguments are left it started again there, without an end. It
/// also printed `\'`, `\?` and `\E` as they are.
fn plain_backslashes(format: &str) -> String {
    let mut plain = String::with_capacity(format.len() + 2);
    let mut signs = format.chars().peekable();
    while let Some(sign) = signs.next() {
        plain.push(sign);
        if sign == '%' {
            // In a field a backslash is an error.
            let field = |sign: &char| "-+ #0'123456789*.hlLjzt".contains(*sign);
            plain.extend(std::iter::from_fn(|| signs.next_if(field)));
            plain.extend(signs.next());
        } else if sign == '\\' {
            match signs.next_if(|next| !matches!(next, 'c' | '%')) {
                Some(next @ ('\'' | '?')) => {
                    plain.pop();
                    plain.push(next);
                }
                Some('E') => plain.push('e'),
                next => plain.push(next.unwrap_or('\\')),
            }
        }
    }
    plain
}

/// Rewrites an argument for `%b`, where Bash keeps the backslash of `\"`. The general printf removes
/// it, which broke JSON.
fn escapes(arg: &str) -> String {
    let mut plain = String::with_capacity(arg.len() + 1);
    let mut signs = arg.chars();
    while let Some(sign) = signs.next() {
        plain.push(sign);
        if sign == '\\' {
            match signs.next() {
                Some('"') => plain.push_str(r#"\""#),
                Some('E') => plain.push('e'),
                next => plain.extend(next),
            }
        }
    }
    plain
}

/// Returns what each argument of a format is used for and what is wrong with its first wrong
/// conversion, which goes with all that follows. `%(…)T` becomes `%s`. Returns `None` for a format
/// that only the general printf can judge.
fn specs(
    format: &mut String,
    mut stderr: impl Write,
) -> io::Result<Option<(Vec<Spec>, Option<String>)>> {
    let mut specs = Vec::new();
    let mut from = 0;
    while let Some(found) = format[from..].find('%') {
        let start = from + found;
        let bytes = format.as_bytes();
        let skip = |mut at: usize, set: &[u8]| {
            while bytes.get(at).is_some_and(|byte| set.contains(byte)) {
                at += 1;
            }
            at
        };
        let width = skip(start + 1, b"-+ #0'");
        let length = skip(width, b"0123456789*.");
        let end = skip(length, b"hlLjzt");
        let stars = bytes[width..length].iter().filter(|byte| **byte == b'*');
        specs.extend(stars.map(|_| Spec::Integer));
        let Some(kind) = format[end..].chars().next() else {
            let wrong = format!("`{}': missing", &format[start..]);
            format.truncate(start);
            return Ok(Some((specs, Some(wrong))));
        };
        from = end + kind.len_utf8();
        specs.push(match kind {
            '%' => continue,
            's' | 'c' | 'q' | 'Q' => Spec::Text,
            'b' => Spec::Escapes,
            'd' | 'i' | 'o' | 'u' | 'x' | 'X' => Spec::Integer,
            'e' | 'E' | 'f' | 'F' | 'g' | 'G' | 'a' | 'A' => Spec::Float,
            '(' => {
                let inner = time_format(&format[from..]);
                let after = from + inner.map_or(format.len() - from, |inner| inner.len() + 1);
                let Some(inner) = inner.filter(|_| format[after..].starts_with('T')) else {
                    // As in Bash the sign is then text, and so is the parenthesis.
                    let next = format.get(after..).and_then(|rest| rest.chars().next());
                    let next = next.map(String::from).unwrap_or_default();
                    writeln!(
                        stderr,
                        "printf: warning: `{next}': invalid time format specification"
                    )?;
                    format.insert(start, '%');
                    from = start + 2;
                    continue;
                };
                let inner = if inner.is_empty() { "%X" } else { inner }.to_owned();
                let left = if bytes[start..width].contains(&b'-') {
                    "-"
                } else {
                    ""
                };
                let text = format!("%{left}{}s", &format[width..length]);
                format.replace_range(start..=after, &text);
                from = start + text.len();
                Spec::Time(inner)
            }
            'n' | 'C' | 'S' => return Ok(None),
            _ => {
                format.truncate(start);
                return Ok(Some((specs, Some(format!("`{kind}': invalid")))));
            }
        });
    }
    Ok(Some((specs, None)))
}

/// Returns the text up to the parenthesis that ends a time format.
fn time_format(text: &str) -> Option<&str> {
    let mut open = 1;
    let end = text.find(|sign| {
        match sign {
            '(' => open += 1,
            ')' => open -= 1,
            _ => {}
        }
        open == 0
    })?;
    Some(&text[..end])
}

fn ends_output(arg: &str) -> bool {
    let mut bytes = arg.bytes();
    while let Some(byte) = bytes.next() {
        if byte == b'\\' && bytes.next() == Some(b'c') {
            return true;
        }
    }
    false
}

fn digits(text: &[u8], digit: fn(&u8) -> bool) -> usize {
    text.iter().take_while(|b| digit(b)).count()
}

fn sign(text: &[u8]) -> usize {
    usize::from(matches!(text.first(), Some(b'+' | b'-')))
}

fn is_hex(text: &[u8]) -> bool {
    matches!(text, [b'0', b'x' | b'X', ..])
}

/// Returns the length of the integer that the text starts with, as C's `strtoimax` reads it.
fn integer(text: &[u8]) -> usize {
    let sign = sign(text);
    let number = &text[sign..];
    let length = if is_hex(number) {
        // The zero of `0x` alone is a number.
        match digits(&number[2..], u8::is_ascii_hexdigit) {
            0 => 1,
            length => 2 + length,
        }
    } else if number.starts_with(b"0") {
        digits(number, |b| matches!(b, b'0'..=b'7'))
    } else {
        digits(number, u8::is_ascii_digit)
    };
    if length == 0 { 0 } else { sign + length }
}

/// Returns the length of the number that the text starts with, as C's `strtod` reads it.
fn float(text: &[u8]) -> usize {
    let sign = sign(text);
    let number = &text[sign..];
    for name in ["infinity", "inf", "nan"] {
        if number
            .get(..name.len())
            .is_some_and(|start| start.eq_ignore_ascii_case(name.as_bytes()))
        {
            return sign + name.len();
        }
    }
    let (start, digit, exponent): (usize, fn(&u8) -> bool, u8) = if is_hex(number) {
        (2, u8::is_ascii_hexdigit, b'p')
    } else {
        (0, u8::is_ascii_digit, b'e')
    };
    let whole = digits(&number[start..], digit);
    let mut end = start + whole;
    let mut fraction = 0;
    if number.get(end) == Some(&b'.') {
        fraction = digits(&number[end + 1..], digit);
        if whole + fraction > 0 {
            end += 1 + fraction;
        }
    }
    if whole + fraction == 0 {
        return if start == 0 { 0 } else { sign + 1 };
    }
    if number
        .get(end)
        .is_some_and(|b| b.eq_ignore_ascii_case(&exponent))
    {
        let after = end + 1 + self::sign(&number[end + 1..]);
        let length = digits(&number[after..], u8::is_ascii_digit);
        if length > 0 {
            end = after + length;
        }
    }
    sign + end
}

// The unflagged, single-argument form can reuse printf's literal writer.
// Flags, escapes and additional fields still use echo's own argument parser.
pub fn echo(context: &ExecutionContext<'_>, args: &[CommandArg]) -> Option<io::Result<u8>> {
    use CommandArg::String as Word;
    let [Word(name), Word(value)] = args else {
        return None;
    };
    if name != "echo" || value.starts_with('-') || value.contains('\\') {
        return None;
    }
    emit(context.stdout(), "%s\\n", std::iter::once(value.as_str()))
}

// Arguments have already gone through expansion and builtin resolution.
// Decide before writing so unsupported formats can use the regular parser.
pub fn strings(context: &ExecutionContext<'_>, args: &[CommandArg]) -> Option<io::Result<u8>> {
    use CommandArg::String as Word;
    let [Word(name), Word(fmt), values @ ..] = args else {
        return None;
    };
    if name != "printf" || values.iter().any(|v| !matches!(v, Word(_))) {
        return None;
    }
    let words = values.iter().map(|v| match v {
        Word(s) => s.as_str(),
        _ => unreachable!(),
    });
    emit(context.stdout(), fmt, words)
}

// Called only for a standalone -c with no startup files, imported functions or options.
// Accept a bare literal, or one inert quoted format followed by exactly "$@".
// Reject concatenated quotes, substitutions and redirections before any I/O.
pub fn standalone(text: &str, args: &[String]) -> Option<io::Result<u8>> {
    #[cfg(target_os = "macos")]
    if !brush_core::ExecutionParameters::inherited_stdout_writable() {
        return None;
    }
    let (command, rest) = text.split_once(' ')?;
    let rest = rest.trim_start_matches([' ', '\t']);
    if !matches!(command, "echo" | "printf") {
        return None;
    }
    if !rest.is_empty()
        && !rest.starts_with('-')
        && rest
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-+./:".contains(&b))
    {
        let fmt = if command == "echo" { "%s\n" } else { "%s" };
        return emit(io::stdout().lock(), fmt, std::iter::once(rest));
    }
    if command != "printf" {
        return None;
    }
    let format = rest.strip_suffix(" \"$@\"")?;
    let fmt = if let Some(fmt) = format.strip_prefix('\'') {
        let fmt = fmt.strip_suffix('\'')?;
        if fmt.contains('\'') {
            return None;
        }
        fmt
    } else {
        // Only accept formats whose bytes cannot change inside double quotes.
        let fmt = format.strip_prefix('"')?.strip_suffix('"')?;
        if fmt.contains(['"', '$', '`'])
            || fmt.contains("\\\\")
            || fmt.contains("\\\n")
            || fmt.ends_with('\\')
        {
            return None;
        }
        fmt
    };
    emit(io::stdout().lock(), fmt, args.iter().map(String::as_str))
}

fn emit<'a>(
    mut out: impl Write,
    fmt: &str,
    mut values: impl ExactSizeIterator<Item = &'a str>,
) -> Option<io::Result<u8>> {
    let suffix: &[u8] = match fmt {
        "%s" => b"",
        "%s\\n" | "%s\n" => b"\n",
        "%s\\0" => b"\0",
        "%s\\t" => b"\t",
        "%s " => b" ",
        _ => return repeated(out, fmt, values),
    };
    Some((|| {
        if values.len() <= 1 {
            let value = values.next().unwrap_or_default().as_bytes();
            // One write for a short record, even with redirected stdout.
            if value.len() < 512 && !suffix.is_empty() {
                let mut line = [0; 512];
                line[..value.len()].copy_from_slice(value);
                line[value.len()] = suffix[0];
                out.write_all(&line[..=value.len()])?;
            } else {
                out.write_all(value)?;
                out.write_all(suffix)?;
            }
        } else {
            let mut buf = io::BufWriter::new(&mut out);
            for value in values {
                buf.write_all(value.as_bytes())?;
                buf.write_all(suffix)?;
            }
            buf.flush()?;
        }
        out.flush()?;
        Ok(0)
    })())
}

// Only literal fragments and %s. Validate the entire format before any output.
fn repeated<'a>(
    output: impl Write,
    fmt: &str,
    mut values: impl ExactSizeIterator<Item = &'a str>,
) -> Option<io::Result<u8>> {
    if fmt.starts_with('-') {
        return None;
    }
    let (body, end): (_, &[u8]) = if let Some(body) = fmt.strip_suffix("\\n") {
        (body, b"\n")
    } else if let Some(body) = fmt.strip_suffix("\\0") {
        (body, b"\0")
    } else {
        (fmt, b"")
    };
    let mut parts = body.split("%s");
    let first = parts.next()?;
    if first.contains(['%', '\\'])
        || parts.clone().any(|part| part.contains(['%', '\\']))
        || !body.contains("%s")
    {
        return None;
    }
    Some((|| {
        let mut out = io::BufWriter::new(output);
        loop {
            out.write_all(first.as_bytes())?;
            for literal in parts.clone() {
                if let Some(value) = values.next() {
                    out.write_all(value.as_bytes())?;
                }
                out.write_all(literal.as_bytes())?;
            }
            out.write_all(end)?;
            if values.len() == 0 {
                break;
            }
        }
        out.flush()?;
        Ok(0)
    })())
}
