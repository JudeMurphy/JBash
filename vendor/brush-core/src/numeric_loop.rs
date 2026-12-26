//! Batch side-effect-free arithmetic between the first iteration and the
//! next ordinary test. The normal interpreter owns all observable statuses.
use crate::{
    Shell, ShellExtensions,
    variables::{ShellValueLiteral, ShellVariableUpdateTransform},
};
use brush_parser::ast::{
    self, ArithmeticExpr as Expr, BinaryOperator as Op, CommandPrefixOrSuffixItem as Item,
};

fn simple(item: &ast::CompoundListItem) -> Option<&ast::SimpleCommand> {
    let ast::CompoundListItem(list, sep) = item;
    let p = &list.first;
    if matches!(sep, ast::SeparatorOperator::Async)
        || !list.additional.is_empty()
        || p.bang
        || p.timed.is_some()
    {
        return None;
    }
    let [ast::Command::Simple(c)] = p.seq.as_slice() else {
        return None;
    };
    Some(c)
}

fn decimal(text: &str) -> Option<i64> {
    let n = text.parse::<i64>().ok()?;
    (n.to_string() == text).then_some(n)
}

// Only ordinary scalar variables. In particular no dynamic values, array
// subscripts, shell-maintained uppercase names or recursive arithmetic.
fn number(shell: &Shell<impl ShellExtensions>, name: &str) -> Option<i64> {
    if !name.as_bytes().first()?.is_ascii_lowercase() {
        return None;
    }
    let (_, v) = shell.env().get(name)?;
    if v.is_readonly()
        || v.is_trace_enabled()
        || v.is_treated_as_integer()
        || !matches!(v.get_update_transform(), ShellVariableUpdateTransform::None)
    {
        return None;
    }
    decimal(v.ascii_string()?)
}

// Admit only operations that cannot fail, never execute expansions here.
fn pure(e: &Expr, shell: &Shell<impl ShellExtensions>) -> bool {
    match e {
        Expr::Literal(_) => true,
        Expr::Reference(ast::ArithmeticTarget::Variable(n)) => number(shell, n).is_some(),
        Expr::BinaryOp(op, l, r) => {
            (matches!(op, Op::Add | Op::Subtract | Op::Multiply)
                || matches!(op, Op::Modulo | Op::Divide) && matches!(**r,Expr::Literal(n) if n>0))
                && pure(l, shell)
                && pure(r, shell)
        }
        _ => false,
    }
}

pub(crate) fn batch(
    shell: &mut Shell<impl ShellExtensions>,
    params: &crate::ExecutionParameters,
    condition: &ast::CompoundList,
    body: &ast::CompoundList,
) -> Option<()> {
    use crate::arithmetic::Evaluatable;
    let opts = shell.options();
    if opts.interactive
        || opts.posix_mode
        || opts.print_commands_and_arguments
        || opts.enable_debugger
        || opts.expand_aliases
        || opts.do_not_execute_commands
        || opts.export_variables_on_modification
        || shell.traps().iter_handlers().next().is_some()
    {
        return None;
    }
    let [item] = condition.0.as_slice() else {
        return None;
    };
    let c = simple(item)?;
    let test = &c.word_or_name.as_ref()?.value;
    if !matches!(test.as_str(), "[" | "test" | "read")
        || !shell.builtins().get(test)?.is_enabled()
        || shell.funcs().get(test).is_some()
        || shell.aliases().contains_key(test)
    {
        return None;
    }
    let args = c.suffix.as_ref()?.0.as_slice();
    let input = if test == "read" {
        let [Item::AssignmentWord(_, ifs)] = c.prefix.as_ref()?.0.as_slice() else {
            return None;
        };
        let [Item::Word(opt), Item::Word(dst)] = args else {
            return None;
        };
        if ifs.value != "IFS="
            || shell.env_var("IFS").is_some_and(|v| {
                v.is_readonly() || v.is_treated_as_integer() || v.ascii_string().is_none()
            })
            || opt.value != "-r"
            || !crate::env::valid_variable_name(&dst.value)
            || !dst.value.as_bytes()[0].is_ascii_lowercase()
            || shell.jobs().current_job().is_some()
        {
            return None;
        }
        let v = shell.env_var(&dst.value)?;
        if v.is_readonly()
            || v.is_treated_as_integer()
            || v.is_trace_enabled()
            || v.ascii_string().is_none()
        {
            return None;
        }
        Some(dst.value.as_str())
    } else {
        if c.prefix.is_some() {
            return None;
        }
        None
    };
    let mut steps = Vec::new();
    for item in &body.0 {
        let cmd = simple(item)?;
        if cmd.word_or_name.is_some() || cmd.suffix.is_some() {
            return None;
        }
        let [Item::AssignmentWord(a, _)] = cmd.prefix.as_ref()?.0.as_slice() else {
            return None;
        };
        let (ast::AssignmentName::VariableName(dst), ast::AssignmentValue::Scalar(word)) =
            (&a.name, &a.value)
        else {
            return None;
        };
        if a.append {
            return None;
        }
        number(shell, dst)?;
        let text = word.value.strip_prefix("$((")?.strip_suffix("))")?;
        if text.len() > 256
            || !text
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"_+-*/%() \t".contains(&c))
        {
            return None;
        }
        // All reads have the same effect on the body only when no expression
        // can observe the input variable. The last read runs normally.
        if let Some(input) = input {
            if dst == input
                || text
                    .split(|ch: char| !ch.is_ascii_alphanumeric() && ch != '_')
                    .any(|name| name == input)
            {
                return None;
            }
        }
        let e = brush_parser::arithmetic::parse(text).ok()?;
        if !pure(&e, shell) {
            return None;
        }
        steps.push((dst, e));
    }
    if steps.is_empty() {
        return None;
    }
    let iterate = |shell: &mut Shell<_>| -> Option<()> {
        for (dst, e) in &steps {
            let n = e.eval(shell).ok()?;
            shell
                .env_mut()
                .get_mut(dst)?
                .1
                .assign(ShellValueLiteral::Scalar(n.to_string()), false)
                .ok()?;
        }
        Some(())
    };
    #[cfg(unix)]
    if input.is_some() {
        let n = complete_records(params.try_stdin(shell)?, 1_000_000 / steps.len())?;
        for _ in 0..n {
            iterate(shell)?;
        }
        return Some(());
    }
    let args = if test == "[" {
        let [rest @ .., Item::Word(end)] = args else {
            return None;
        };
        if end.value != "]" {
            return None;
        }
        rest
    } else {
        args
    };
    let [Item::Word(left), Item::Word(op), Item::Word(right)] = args else {
        return None;
    };
    let name = left.value.strip_prefix("\"$")?.strip_suffix('"')?;
    if !crate::env::valid_variable_name(name) {
        return None;
    }
    let bound = decimal(&right.value)?;
    let compare: fn(i64, i64) -> bool = match op.value.as_str() {
        "-lt" => |a, b| a < b,
        "-le" => |a, b| a <= b,
        "-gt" => |a, b| a > b,
        "-ge" => |a, b| a >= b,
        "-ne" => |a, b| a != b,
        _ => return None,
    };
    let mut current = number(shell, name)?;
    if !compare(current, bound) {
        return None;
    }
    if !steps.iter().any(|(dst, _)| *dst == name) {
        return None;
    }
    // Bound uninterrupted work even for nonterminating input.
    for _ in 0..(1_000_000 / steps.len()) {
        iterate(shell)?;
        current = number(shell, name)?;
        if !compare(current, bound) {
            break;
        }
    }
    Some(())
}

// Only regular, seekable redirect files. A positional read leaves the file
// position untouched on every refusal. Retain the last complete record and
// any partial tail for the builtin, including its normal EOF assignment.
#[cfg(unix)]
fn complete_records(input: crate::openfiles::OpenFile, limit: usize) -> Option<usize> {
    use std::{
        io::{Seek, SeekFrom},
        os::unix::fs::FileExt,
    };
    let crate::openfiles::OpenFile::File(file) = input else {
        return None;
    };
    if std::sync::Arc::strong_count(&file) > 3 {
        return None;
    }
    let mut f = file.as_ref();
    let info = f.metadata().ok()?;
    if !info.is_file() {
        return None;
    }
    let start = f.stream_position().ok()?;
    let len = usize::try_from(info.len().checked_sub(start)?).ok()?;
    if !(2..=8 * 1024 * 1024).contains(&len) {
        return None;
    }
    let mut data = vec![0; len];
    f.read_exact_at(&mut data, start).ok()?;
    if !data.is_ascii() || memchr::memchr3(0, 3, 4, &data).is_some() {
        return None;
    }
    let last = memchr::memrchr(b'\n', &data)?;
    let end = memchr::memrchr(b'\n', &data[..last])? + 1;
    let n = memchr::memchr_iter(b'\n', &data[..end]).count();
    if n > limit || f.stream_position().ok()? != start {
        return None;
    }
    f.seek(SeekFrom::Start(start + end as u64)).ok()?;
    Some(n)
}
