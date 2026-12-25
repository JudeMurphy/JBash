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
    let suffix: &[u8] = match fmt.as_str() {
        "%s" => b"",
        "%s\\n" | "%s\n" => b"\n",
        "%s\\0" => b"\0",
        "%s\\t" => b"\t",
        "%s " => b" ",
        _ => return repeated(context, fmt, values),
    };
    let mut out = context.stdout();
    Some((|| {
        if values.len() <= 1 {
            if let Some(Word(value)) = values.first() {
                out.write_all(value.as_bytes())?;
            }
            out.write_all(suffix)?;
        } else {
            let mut buf = io::BufWriter::new(&mut out);
            for value in values {
                if let Word(s) = value {
                    buf.write_all(s.as_bytes())?;
                    buf.write_all(suffix)?;
                }
            }
            buf.flush()?;
        }
        out.flush()?;
        Ok(0)
    })())
}

// Only literal fragments and %s. Validate the entire format before any output.
fn repeated(
    context: &ExecutionContext<'_>,
    fmt: &str,
    values: &[CommandArg],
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
    let mut values = values.iter();
    Some((|| {
        let mut out = io::BufWriter::new(context.stdout());
        loop {
            out.write_all(first.as_bytes())?;
            for literal in parts.clone() {
                if let Some(CommandArg::String(value)) = values.next() {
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
