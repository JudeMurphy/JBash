//! Arithmetic evaluation

use std::borrow::Cow;

use crate::{ExecutionParameters, Shell, env, expansion, extensions, variables};
use brush_parser::ast;

/// Maximum recursion depth for arithmetic variable dereference chains
/// (e.g., a=b, b=c, c=a would cycle through variable dereferences).
const MAX_VARIABLE_DEREF_DEPTH: u32 = 1024;

/// Represents an error that occurs during evaluation of an arithmetic expression.
#[derive(Debug, thiserror::Error)]
pub enum EvalError {
    /// Division by zero.
    #[error("division by zero")]
    DivideByZero,

    /// Negative exponent.
    #[error("exponent less than 0")]
    NegativeExponent,

    /// Failed to tokenize an arithmetic expression.
    #[error("failed to tokenize expression")]
    FailedToTokenizeExpression,

    /// Failed to expand an arithmetic expression.
    #[error("{0}")]
    FailedToExpandExpression(#[source] Box<crate::Error>),

    /// Failed to access an element of an array.
    #[error("failed to access array")]
    FailedToAccessArray,

    /// Failed to update the shell environment in an assignment operator.
    #[error("failed to update environment")]
    FailedToUpdateEnvironment,

    /// Failed to parse an arithmetic expression.
    #[error("failed to parse expression: {0}")]
    ParseError(String),

    /// Error expanding an unset variable.
    #[error("expanding unset variable: {0}")]
    ExpandingUnsetVariable(String),

    /// Expression recursion level exceeded.
    #[error("expression recursion level exceeded")]
    RecursionLimitExceeded,
}

/// Trait implemented by arithmetic expressions that can be evaluated.
pub(crate) trait ExpandAndEvaluate {
    /// Evaluate the given expression, returning the resulting numeric value.
    ///
    /// # Arguments
    ///
    /// * `shell` - The shell to use for evaluation.
    /// * `trace_if_needed` - Whether to trace the evaluation.
    async fn eval(
        &self,
        shell: &mut Shell<impl extensions::ShellExtensions>,
        params: &ExecutionParameters,
        trace_if_needed: bool,
    ) -> Result<i64, EvalError>;
}

impl ExpandAndEvaluate for ast::UnexpandedArithmeticExpr {
    async fn eval(
        &self,
        shell: &mut Shell<impl extensions::ShellExtensions>,
        params: &ExecutionParameters,
        trace_if_needed: bool,
    ) -> Result<i64, EvalError> {
        expand_and_eval(shell, params, self.value.as_str(), trace_if_needed).await
    }
}

/// Parses an expression. As in bash, `--` and `++` are two signs unless they touch a variable,
/// so `$((-$n))` works for a negative `n`.
fn parse(text: &str) -> Result<ast::ArithmeticExpr, brush_parser::WordParseError> {
    brush_parser::arithmetic::parse(text).or_else(|err| {
        if !text.contains("--") && !text.contains("++") {
            return Err(err);
        }
        let is_name = |c: char| c.is_ascii_alphanumeric() || c == '_';
        let mut signs = String::with_capacity(text.len() + 8);
        let mut rest = text;
        while let Some(at) = rest.find("--").into_iter().chain(rest.find("++")).min() {
            let (before, after) = (&rest[..at], &rest[at + 2..]);
            signs.push_str(before);
            // Bash does not accept two signs before `~` and `!`.
            if after
                .trim_start_matches([' ', '\t', '\n', '-', '+'])
                .starts_with(['~', '!'])
            {
                return Err(err);
            }
            let word = signs.trim_end();
            let word = word.rsplit(|c| !is_name(c)).next().unwrap_or_default();
            let touches_variable = signs.trim_end().ends_with(']')
                || word.starts_with(|c: char| !c.is_ascii_digit())
                || after
                    .trim_start()
                    .starts_with(|c: char| is_name(c) && !c.is_ascii_digit());
            if touches_variable {
                signs.push_str(&rest[at..at + 2]);
                rest = after;
            } else {
                signs.push_str(&rest[at..=at]);
                signs.push(' ');
                rest = &rest[at + 1..];
            }
        }
        signs.push_str(rest);
        brush_parser::arithmetic::parse(&signs).map_err(|_| err)
    })
}

/// Evaluate the given arithmetic expression, returning the resulting numeric value.
///
/// # Arguments
///
/// * `shell` - The shell to use for evaluation.
/// * `expr` - The unexpanded arithmetic expression to evaluate.
/// * `trace_if_needed` - Whether to trace the evaluation.
pub(crate) async fn expand_and_eval(
    shell: &mut Shell<impl extensions::ShellExtensions>,
    params: &ExecutionParameters,
    expr: &str,
    trace_if_needed: bool,
) -> Result<i64, EvalError> {
    // Per documentation, first shell-expand it.
    let options = expansion::ExpanderOptions {
        kind: expansion::WordKind::ArithmeticExpression,
        ..Default::default()
    };
    let expanded_self = expansion::basic_expand_word_with_options(shell, params, expr, &options)
        .await
        .map_err(|err| EvalError::FailedToExpandExpression(Box::new(err)))?;

    // Now parse.
    let expr = parse(&expanded_self).map_err(|_e| EvalError::ParseError(expanded_self))?;

    // Trace if applicable.
    if trace_if_needed && shell.options().print_commands_and_arguments {
        shell
            .trace_command(params, std::format!("(( {expr} ))"))
            .await;
    }

    // Now evaluate.
    expr.eval(shell)
}

/// Evaluates an expression of `((`, `for ((` or `[[`. A wrong one fails only that command, so
/// it is reported here and `None` returned. An expansion that fails in it is an error as ever.
pub(crate) async fn eval_command(
    shell: &mut Shell<impl extensions::ShellExtensions>,
    params: &ExecutionParameters,
    expr: &ast::UnexpandedArithmeticExpr,
) -> Result<Option<i64>, crate::Error> {
    let result = expand_and_eval(shell, params, &expr.value, true).await;
    fail_alone(shell, params, result)
}

/// Evaluates an operand of a comparison of numbers in `[[`.
pub(crate) async fn eval_operand(
    shell: &mut Shell<impl extensions::ShellExtensions>,
    params: &ExecutionParameters,
    operand: &str,
) -> Result<i64, crate::Error> {
    let result = expand_and_eval(shell, params, operand, false).await;
    fail_alone(shell, params, result)?.ok_or_else(|| crate::ErrorKind::FailedTest.into())
}

fn fail_alone(
    shell: &Shell<impl extensions::ShellExtensions>,
    params: &ExecutionParameters,
    result: Result<i64, EvalError>,
) -> Result<Option<i64>, crate::Error> {
    let err = match result {
        Ok(value) => return Ok(Some(value)),
        Err(err) => err,
    };
    let expansion = matches!(
        err,
        EvalError::FailedToExpandExpression(_) | EvalError::ExpandingUnsetVariable(_)
    );
    let err = crate::Error::from(err);
    if expansion || err.is_readonly() && shell.options().exit_on_nonzero_command_exit {
        return Err(err);
    }
    let _ = shell.display_error(&mut params.stderr(shell), &err);
    Ok(None)
}

/// Evaluates an already expanded value for the variable `name` if that variable has the
/// integer attribute, as every assignment does. Returns any other value unchanged.
pub(crate) async fn integer_value(
    shell: &mut Shell<impl extensions::ShellExtensions>,
    params: &ExecutionParameters,
    name: &str,
    lookup: env::EnvironmentLookup,
    value: String,
) -> Result<String, crate::Error> {
    if shell
        .env()
        .find(name, lookup)
        .is_some_and(|var| var.is_treated_as_integer() && !var.is_readonly())
    {
        eval_integer(shell, params, value).await
    } else {
        Ok(value)
    }
}

/// Evaluates a subscript. An invalid one ends a whole `-c` string, but only the current command
/// elsewhere.
pub(crate) async fn eval_subscript(
    shell: &mut Shell<impl extensions::ShellExtensions>,
    params: &ExecutionParameters,
    subscript: &str,
) -> Result<i64, crate::Error> {
    let result = expand_and_eval(shell, params, subscript, false).await;
    result.map_err(|err| {
        let err = crate::Error::from(err);
        if shell.options().command_string_mode {
            err.into_fatal()
        } else {
            err
        }
    })
}

/// Evaluates an already expanded value assigned with the integer attribute. As in bash, an
/// invalid expression ends a whole `-c` string, but only the current command elsewhere.
pub(crate) async fn eval_integer(
    shell: &mut Shell<impl extensions::ShellExtensions>,
    params: &ExecutionParameters,
    mut value: String,
) -> Result<String, crate::Error> {
    if value.trim().is_empty() {
        return Ok("0".into());
    }
    if value.contains(['$', '`'])
        && let Some(expanded) = Box::pin(expand_subscripts(shell, params, &value)).await?
    {
        value = expanded;
    }
    let result = parse(&value)
        .map_err(|_e| EvalError::ParseError(value))
        .and_then(|expr| expr.eval(shell));
    match result {
        Ok(n) => Ok(n.to_string()),
        Err(e) if shell.options().command_string_mode => Err(crate::Error::from(e).into_fatal()),
        Err(e) => Err(e.into()),
    }
}

/// Evaluates what `+=` adds to the integer variable `name`. Its old text may still be an
/// expression, from before it was an integer; the variable counts such text as 0.
pub(crate) async fn eval_appended(
    shell: &mut Shell<impl extensions::ShellExtensions>,
    params: &ExecutionParameters,
    name: &str,
    lookup: env::EnvironmentLookup,
    value: String,
) -> Result<String, crate::Error> {
    let old = match shell
        .env()
        .find(name, lookup)
        .map(|var| var.value())
    {
        Some(variables::ShellValue::String(old)) => old.clone(),
        _ => String::new(),
    };
    let counted = old.parse::<i64>().unwrap_or(0);
    if old.is_empty() || old == counted.to_string() {
        return eval_integer(shell, params, value).await;
    }
    let old = eval_integer(shell, params, old).await?;
    let new = eval_integer(shell, params, value).await?;
    let number = |text: String| text.parse::<i64>().unwrap_or(0);
    Ok(number(old)
        .wrapping_add(number(new))
        .wrapping_sub(counted)
        .to_string())
}

/// Expands the subscripts of an already expanded expression, as bash does when it reads an
/// element: `x='a[$(cmd)]'` runs `cmd`. Returns `None` to leave the text to the parser.
async fn expand_subscripts(
    shell: &mut Shell<impl extensions::ShellExtensions>,
    params: &ExecutionParameters,
    text: &str,
) -> Result<Option<String>, crate::Error> {
    let mut pieces = vec![];
    let mut rest = text;
    while let Some((before, after)) = rest.split_once('[') {
        let mut depth = 1;
        let Some(end) = after.find(|c| {
            depth += i32::from(c == '[') - i32::from(c == ']');
            depth == 0
        }) else {
            return Ok(None);
        };
        pieces.push((before, &after[..end]));
        rest = &after[end + 1..];
    }
    // shortcut: all subscripts are expanded before anything is evaluated, so an expression
    // that may skip one or change a variable first stays an error. Expand while evaluating
    // when that is needed.
    let is_plain =
        |s: &str| !s.contains(['&', '|', '?', '=']) && !s.contains("++") && !s.contains("--");
    if !is_plain(rest)
        || pieces.iter().any(|(before, subscript)| {
            !is_plain(before) || !subscript.contains(['$', '`']) && !is_plain(subscript)
        })
    {
        return Ok(None);
    }
    let options = expansion::ExpanderOptions {
        kind: expansion::WordKind::ArithmeticExpression,
        ..Default::default()
    };
    let mut expanded = String::new();
    for (before, subscript) in pieces {
        expanded.push_str(before);
        expanded.push('[');
        let index =
            expansion::basic_expand_word_with_options(shell, params, subscript, &options).await?;
        // An empty expression is 0.
        expanded.push_str(if index.trim().is_empty() { "0" } else { &index });
        expanded.push(']');
    }
    expanded.push_str(rest);
    Ok(Some(expanded))
}

/// Trait implemented by evaluatable arithmetic expressions.
pub trait Evaluatable {
    /// Evaluate the given arithmetic expression, returning the resulting numeric value.
    ///
    /// # Arguments
    ///
    /// * `shell` - The shell to use for evaluation.
    fn eval(&self, shell: &mut Shell<impl extensions::ShellExtensions>) -> Result<i64, EvalError>;
}

impl Evaluatable for ast::ArithmeticExpr {
    fn eval(&self, shell: &mut Shell<impl extensions::ShellExtensions>) -> Result<i64, EvalError> {
        eval_expr_impl(self, shell, 0)
    }
}

fn eval_expr_impl(
    expr: &ast::ArithmeticExpr,
    shell: &mut Shell<impl extensions::ShellExtensions>,
    depth: u32,
) -> Result<i64, EvalError> {
    let value = match expr {
        ast::ArithmeticExpr::Literal(l) => *l,
        ast::ArithmeticExpr::Reference(lvalue) => deref_lvalue(shell, lvalue, depth)?,
        ast::ArithmeticExpr::UnaryOp(op, operand) => apply_unary_op(shell, *op, operand, depth)?,
        ast::ArithmeticExpr::BinaryOp(op, left, right) => {
            apply_binary_op(shell, *op, left, right, depth)?
        }
        ast::ArithmeticExpr::Conditional(condition, then_expr, else_expr) => {
            let conditional_eval = eval_expr_impl(condition, shell, depth)?;

            // Ensure we only evaluate the branch indicated by the condition.
            if conditional_eval != 0 {
                eval_expr_impl(then_expr, shell, depth)?
            } else {
                eval_expr_impl(else_expr, shell, depth)?
            }
        }
        ast::ArithmeticExpr::Assignment(lvalue, rhs) => {
            let expr_eval = eval_expr_impl(rhs, shell, depth)?;
            assign(shell, lvalue, expr_eval, depth)?
        }
        ast::ArithmeticExpr::UnaryAssignment(op, lvalue) => {
            apply_unary_assignment_op(shell, lvalue, *op, depth)?
        }
        ast::ArithmeticExpr::BinaryAssignment(op, lvalue, operand) => {
            let value = apply_binary_op(
                shell,
                *op,
                &ast::ArithmeticExpr::Reference(lvalue.clone()),
                operand,
                depth,
            )?;
            assign(shell, lvalue, value, depth)?
        }
    };

    Ok(value)
}

fn get_var_value<'a>(
    shell: &'a Shell<impl extensions::ShellExtensions>,
    name: &str,
) -> Result<Cow<'a, str>, EvalError> {
    let value = shell.env_var(name).map(|var| var.resolve_value(shell));

    if let Some(value) = value
        && value.is_set()
    {
        return Ok(value.to_cow_str(shell).to_string().into());
    }

    if shell.options().treat_unset_variables_as_error {
        return Err(EvalError::ExpandingUnsetVariable(name.into()));
    }

    Ok("".into())
}

fn deref_lvalue(
    shell: &mut Shell<impl extensions::ShellExtensions>,
    lvalue: &ast::ArithmeticTarget,
    depth: u32,
) -> Result<i64, EvalError> {
    // A canonical unsigned decimal has no nested references. Keep leading
    // zeroes (octal), overflow and non-scalar values on the full parser.
    if let ast::ArithmeticTarget::Variable(name) = lvalue
        && let Some(text) = shell.env_var(name).and_then(|v| v.ascii_string())
        && (text == "0" || matches!(text.as_bytes().first(), Some(b'1'..=b'9')))
        && let Ok(n) = text.parse::<i64>()
    {
        return Ok(n);
    }

    let value_str: Cow<'_, str> = match lvalue {
        ast::ArithmeticTarget::Variable(name) => get_var_value(shell, name.as_str())?,
        ast::ArithmeticTarget::ArrayElement(name, index) => {
            let index_str = subscript(shell, name, index, depth)?;

            shell
                .env()
                .get(name)
                .map_or_else(
                    || Ok(None),
                    |(_, v)| v.value().get_at(index_str.as_str(), shell),
                )
                .map_err(|_err| EvalError::FailedToAccessArray)?
                .unwrap_or(Cow::Borrowed(""))
        }
    };

    let parsed_value =
        parse(value_str.as_ref()).map_err(|_err| EvalError::ParseError(value_str.to_string()))?;

    // Literals don't need depth tracking — they can't cause recursion.
    // Only increment depth when the parsed value requires further evaluation
    // (i.e., it references other variables), matching bash's behavior.
    if matches!(parsed_value, ast::ArithmeticExpr::Literal(_)) {
        return eval_expr_impl(&parsed_value, shell, depth);
    }

    let new_depth = depth + 1;
    if new_depth > MAX_VARIABLE_DEREF_DEPTH {
        return Err(EvalError::RecursionLimitExceeded);
    }

    eval_expr_impl(&parsed_value, shell, new_depth)
}

/// The key of an array's element: the text itself for an associative array.
fn subscript(
    shell: &mut Shell<impl extensions::ShellExtensions>,
    name: &str,
    text: &str,
    depth: u32,
) -> Result<String, EvalError> {
    let is_key = shell.env().get(name).is_some_and(|(_, var)| {
        matches!(
            var.value(),
            variables::ShellValue::AssociativeArray(_)
                | variables::ShellValue::Unset(variables::ShellValueUnsetType::AssociativeArray)
        )
    });
    if is_key {
        return Ok(text.to_owned());
    }
    let index = parse(text).map_err(|_err| EvalError::ParseError(text.to_owned()))?;
    Ok(eval_expr_impl(&index, shell, depth)?.to_string())
}

fn apply_unary_op(
    shell: &mut Shell<impl extensions::ShellExtensions>,
    op: ast::UnaryOperator,
    operand: &ast::ArithmeticExpr,
    depth: u32,
) -> Result<i64, EvalError> {
    let operand_eval = eval_expr_impl(operand, shell, depth)?;

    match op {
        ast::UnaryOperator::UnaryPlus => Ok(operand_eval),
        ast::UnaryOperator::UnaryMinus => Ok(operand_eval.wrapping_neg()),
        ast::UnaryOperator::BitwiseNot => Ok(!operand_eval),
        ast::UnaryOperator::LogicalNot => Ok(bool_to_i64(operand_eval == 0)),
    }
}

fn apply_binary_op(
    shell: &mut Shell<impl extensions::ShellExtensions>,
    op: ast::BinaryOperator,
    left: &ast::ArithmeticExpr,
    right: &ast::ArithmeticExpr,
    depth: u32,
) -> Result<i64, EvalError> {
    // First, special-case short-circuiting operators. For those, we need
    // to ensure we don't eagerly evaluate both operands. After we
    // get these out of the way, we can easily just evaluate operands
    // for the other operators.
    match op {
        ast::BinaryOperator::LogicalAnd => {
            let left = eval_expr_impl(left, shell, depth)?;
            if left == 0 {
                return Ok(bool_to_i64(false));
            }

            let right = eval_expr_impl(right, shell, depth)?;
            return Ok(bool_to_i64(right != 0));
        }
        ast::BinaryOperator::LogicalOr => {
            let left = eval_expr_impl(left, shell, depth)?;
            if left != 0 {
                return Ok(bool_to_i64(true));
            }

            let right = eval_expr_impl(right, shell, depth)?;
            return Ok(bool_to_i64(right != 0));
        }
        _ => (),
    }

    // The remaining operators unconditionally operate both operands.
    let left = eval_expr_impl(left, shell, depth)?;
    let right = eval_expr_impl(right, shell, depth)?;

    #[expect(clippy::cast_possible_truncation)]
    #[expect(clippy::cast_sign_loss)]
    match op {
        ast::BinaryOperator::Power => {
            if right >= 0 {
                Ok(wrapping_pow_u64(left, right as u64))
            } else {
                Err(EvalError::NegativeExponent)
            }
        }
        ast::BinaryOperator::Multiply => Ok(left.wrapping_mul(right)),
        ast::BinaryOperator::Divide => {
            if right == 0 {
                Err(EvalError::DivideByZero)
            } else {
                Ok(left.wrapping_div(right))
            }
        }
        ast::BinaryOperator::Modulo => {
            if right == 0 {
                Err(EvalError::DivideByZero)
            } else {
                Ok(left.wrapping_rem(right))
            }
        }
        ast::BinaryOperator::Comma => Ok(right),
        ast::BinaryOperator::Add => Ok(left.wrapping_add(right)),
        ast::BinaryOperator::Subtract => Ok(left.wrapping_sub(right)),
        ast::BinaryOperator::ShiftLeft => Ok(left.wrapping_shl(right as u32)),
        ast::BinaryOperator::ShiftRight => Ok(left.wrapping_shr(right as u32)),
        ast::BinaryOperator::LessThan => Ok(bool_to_i64(left < right)),
        ast::BinaryOperator::LessThanOrEqualTo => Ok(bool_to_i64(left <= right)),
        ast::BinaryOperator::GreaterThan => Ok(bool_to_i64(left > right)),
        ast::BinaryOperator::GreaterThanOrEqualTo => Ok(bool_to_i64(left >= right)),
        ast::BinaryOperator::Equals => Ok(bool_to_i64(left == right)),
        ast::BinaryOperator::NotEquals => Ok(bool_to_i64(left != right)),
        ast::BinaryOperator::BitwiseAnd => Ok(left & right),
        ast::BinaryOperator::BitwiseXor => Ok(left ^ right),
        ast::BinaryOperator::BitwiseOr => Ok(left | right),
        ast::BinaryOperator::LogicalAnd => unreachable!("LogicalAnd covered above"),
        ast::BinaryOperator::LogicalOr => unreachable!("LogicalOr covered above"),
    }
}

fn apply_unary_assignment_op(
    shell: &mut Shell<impl extensions::ShellExtensions>,
    lvalue: &ast::ArithmeticTarget,
    op: ast::UnaryAssignmentOperator,
    depth: u32,
) -> Result<i64, EvalError> {
    let value = deref_lvalue(shell, lvalue, depth)?;

    match op {
        ast::UnaryAssignmentOperator::PrefixIncrement => {
            let new_value = value.wrapping_add(1);
            assign(shell, lvalue, new_value, depth)?;
            Ok(new_value)
        }
        ast::UnaryAssignmentOperator::PrefixDecrement => {
            let new_value = value.wrapping_sub(1);
            assign(shell, lvalue, new_value, depth)?;
            Ok(new_value)
        }
        ast::UnaryAssignmentOperator::PostfixIncrement => {
            let new_value = value.wrapping_add(1);
            assign(shell, lvalue, new_value, depth)?;
            Ok(value)
        }
        ast::UnaryAssignmentOperator::PostfixDecrement => {
            let new_value = value.wrapping_sub(1);
            assign(shell, lvalue, new_value, depth)?;
            Ok(value)
        }
    }
}

/// JBash: splits `name[1]`.
pub(crate) fn split_element(text: &str) -> Option<(&str, &str)> {
    text.strip_suffix(']')?.split_once('[')
}

fn assign(
    shell: &mut Shell<impl extensions::ShellExtensions>,
    lvalue: &ast::ArithmeticTarget,
    value: i64,
    depth: u32,
) -> Result<i64, EvalError> {
    match lvalue {
        ast::ArithmeticTarget::Variable(name) => {
            if let Some((array, index)) = shell.env().nameref_element(name).and_then(split_element) {
                let (array, index) = (array.to_owned(), index.to_owned());
                let element = ast::ArithmeticTarget::ArrayElement(array, index);
                return assign(shell, &element, value, depth);
            }
            shell
                .env_mut()
                .update_or_add(
                    name.as_str(),
                    variables::ShellValueLiteral::Scalar(value.to_string()),
                    |_| Ok(()),
                    env::EnvironmentLookup::Anywhere,
                    env::EnvironmentScope::Global,
                )
                .map_err(|_err| EvalError::FailedToUpdateEnvironment)?;
        }
        ast::ArithmeticTarget::ArrayElement(name, index) => {
            let index_str = subscript(shell, name, index, depth)?;

            shell
                .env_mut()
                .update_or_add_array_element(
                    name.as_str(),
                    index_str,
                    value.to_string(),
                    |_| Ok(()),
                    env::EnvironmentLookup::Anywhere,
                    env::EnvironmentScope::Global,
                )
                .map_err(|_err| EvalError::FailedToUpdateEnvironment)?;
        }
    }

    Ok(value)
}

const fn bool_to_i64(value: bool) -> i64 {
    if value { 1 } else { 0 }
}

// N.B. We implement our own version of wrapping_pow that takes a 64-bit exponent.
// This seems to be the best way to guarantee that we handle overflow cases
// with exponents correctly.
const fn wrapping_pow_u64(mut base: i64, mut exponent: u64) -> i64 {
    let mut result: i64 = 1;

    while exponent > 0 {
        if exponent % 2 == 1 {
            result = result.wrapping_mul(base);
        }

        base = base.wrapping_mul(base);
        exponent /= 2;
    }

    result
}
