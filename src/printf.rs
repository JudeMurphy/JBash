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
        _ => return None,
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
