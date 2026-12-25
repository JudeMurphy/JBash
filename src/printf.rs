use brush_core::{CommandArg, ExecutionContext};
use std::io::{self, Write};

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
// Accept a bare literal, or one single-quoted format followed by exactly "$@".
// Reject concatenated quotes, substitutions and redirections before any I/O.
pub fn standalone(text: &str, args: &[String]) -> Option<io::Result<u8>> {
    let rest = text
        .strip_prefix("printf ")?
        .trim_start_matches([' ', '\t']);
    if !rest.is_empty()
        && !rest.starts_with('-')
        && rest
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-+./:".contains(&b))
    {
        let mut out = io::stdout().lock();
        return Some(
            out.write_all(rest.as_bytes())
                .and_then(|_| out.flush())
                .map(|_| 0),
        );
    }
    let fmt = rest.strip_prefix('\'')?.strip_suffix("' \"$@\"")?;
    if fmt.contains('\'') {
        return None;
    }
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
            if let Some(value) = values.next() {
                out.write_all(value.as_bytes())?;
            }
            out.write_all(suffix)?;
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
