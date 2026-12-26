use brush_core::{CommandArg, ExecutionContext};
use std::io::{self, Write};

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
