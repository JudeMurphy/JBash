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
    if c.prefix.is_some()
        || !matches!(test.as_str(), "[" | "test")
        || !shell.builtins().get(test)?.is_enabled()
        || shell.funcs().get(test).is_some()
        || shell.aliases().contains_key(test)
    {
        return None;
    }
    let args = c.suffix.as_ref()?.0.as_slice();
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
        let e = brush_parser::arithmetic::parse(text).ok()?;
        if !pure(&e, shell) {
            return None;
        }
        steps.push((dst, e));
    }
    if !steps.iter().any(|(dst, _)| *dst == name) {
        return None;
    }
    // Bound uninterrupted work even for nonterminating input.
    for _ in 0..(1_000_000 / steps.len()) {
        for (dst, e) in &steps {
            let n = e.eval(shell).ok()?;
            shell
                .env_mut()
                .get_mut(dst)?
                .1
                .assign(ShellValueLiteral::Scalar(n.to_string()), false)
                .ok()?;
            if *dst == name {
                current = n;
            }
        }
        if !compare(current, bound) {
            break;
        }
    }
    Some(())
}
