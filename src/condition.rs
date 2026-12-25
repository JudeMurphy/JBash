use brush_core::CommandArg::{self, String as Word};

// Borrow values directly for unambiguous test expressions. Leave syntax errors,
// special descriptors and compound expressions to the registered builtin.
pub fn evaluate(context: &brush_core::ExecutionContext<'_>, args: &[CommandArg]) -> Option<u8> {
    let operands = match args {
        [Word(name), rest @ ..] if name == "test" => rest,
        [Word(name), rest @ .., Word(end)] if name == "[" && end == "]" => rest,
        _ => return None,
    };
    let success = match operands {
        [Word(op), Word(s)]
            if matches!(op.as_str(), "-f" | "-d" | "-e" | "-L" | "-h")
                && !s.starts_with("/dev/") =>
        {
            let path = context.shell.absolute_path(s);
            match op.as_str() {
                "-f" => path.is_file(),
                "-d" => path.is_dir(),
                "-e" => path.exists(),
                _ => path.is_symlink(),
            }
        }
        [Word(op), Word(s)] if op == "-n" => !s.is_empty(),
        [Word(op), Word(s)] if op == "-z" => s.is_empty(),
        [Word(a), Word(op), Word(b)] => match op.as_str() {
            "=" | "==" => a == b,
            "!=" => a != b,
            "-eq" | "-ne" | "-lt" | "-le" | "-gt" | "-ge" => {
                let a = a.parse::<i64>().ok()?;
                let b = b.parse::<i64>().ok()?;
                match op.as_str() {
                    "-eq" => a == b,
                    "-ne" => a != b,
                    "-lt" => a < b,
                    "-le" => a <= b,
                    "-gt" => a > b,
                    _ => a >= b,
                }
            }
            _ => return None,
        },
        _ => return None,
    };
    Some(u8::from(!success))
}
