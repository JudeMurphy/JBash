//! JBash: run assignments, common builtins and function calls whose words are
//! plain reads without building an async command frame. Everything is resolved
//! before the first side effect, so a refused command starts over in the interpreter.
use crate::{
    ExecutionControlFlow, ExecutionParameters, ExecutionResult, Shell, ShellExtensions,
    commands::{self, CommandArg},
    env, error, expansion, functions, interp,
    literal::literal,
    results::ExecutionSpawnResult,
    shell::{Leave, ShellGuard},
    sys,
    traps::TrapSignal,
    variables::{ShellValue, ShellValueLiteral, ShellVariable, ShellVariableUpdateTransform},
};
use brush_parser::ast::{self, CommandPrefixOrSuffixItem as Item};
use std::{borrow::Cow, cell::Cell, fmt::Write as _};

/// Where a list left the shortcut: before `stage` of the and-or list at `index`, or
/// with that stage's function call prepared or under way.
pub(crate) struct Stop {
    pub index: usize,
    pub stage: usize,
    pub result: ExecutionResult,
    pub call: Option<Box<Call>>,
}

pub(crate) struct Call {
    function: functions::Registration,
    name: String,
    args: Vec<String>,
    suppress: bool,
    entered: Option<(Leave, Stop)>,
}

thread_local! {
    // The previous command's words, for their storage.
    static WORDS: Cell<Vec<CommandArg>> = const { Cell::new(Vec::new()) };
    static NAME: Cell<String> = const { Cell::new(String::new()) };
}

/// Whether no option, trap or debugger changes what a simple command does. Nothing that
/// takes the shortcut can change that.
pub(crate) fn ready(shell: &Shell<impl ShellExtensions>) -> bool {
    let o = shell.options();
    !(o.interactive
        || o.posix_mode
        || o.expand_aliases
        || o.enable_debugger
        || o.print_commands_and_arguments
        || o.do_not_execute_commands
        || o.export_variables_on_modification
        || shell.traps().changed
        || !shell.traps().is_empty())
}

/// Runs a list from its beginning, as far as the shortcut goes.
pub(crate) fn list(
    list: &ast::CompoundList,
    shell: &mut Shell<impl ShellExtensions>,
    params: &ExecutionParameters,
) -> Result<ExecutionResult, Stop> {
    from(
        list,
        (0, 0),
        ExecutionResult::success(),
        shell,
        params,
        true,
    )
}

/// Goes on from a stage of the and-or list at `index`, with `result` the one before it.
/// Without `calls`, function calls are only prepared.
pub(crate) fn from(
    list: &ast::CompoundList,
    (index, mut stage): (usize, usize),
    mut result: ExecutionResult,
    shell: &mut Shell<impl ShellExtensions>,
    params: &ExecutionParameters,
    calls: bool,
) -> Result<ExecutionResult, Stop> {
    let stop = |index, stage, result, call| {
        Err(Stop {
            index,
            stage,
            result,
            call,
        })
    };
    let Some(ast::CompoundListItem(and_or, _)) = list.0.get(index) else {
        return Ok(result);
    };
    if !ready(shell) {
        // Nothing may be left to run.
        while stage > 0 && stage <= and_or.additional.len() {
            if next_stage(and_or, stage, &result).is_some() {
                return stop(index, stage, result, None);
            }
            stage += 1;
        }
        let index = index + usize::from(stage > 0);
        if index == list.0.len() {
            return Ok(result);
        }
        return stop(index, 0, result, None);
    }
    for (index, ast::CompoundListItem(and_or, separator)) in list.0.iter().enumerate().skip(index) {
        if matches!(separator, ast::SeparatorOperator::Async) && stage == 0 {
            return stop(index, 0, result, None);
        }
        for stage in std::mem::take(&mut stage)..=and_or.additional.len() {
            let Some(pipeline) = next_stage(and_or, stage, &result) else {
                continue;
            };
            let suppress = params.suppress_errexit || stage < and_or.additional.len();
            match one(pipeline, shell, params, suppress, calls) {
                Some(Ok(done)) => result = done,
                other => return stop(index, stage, result, other.and_then(Result::err)),
            }
            if !result.is_normal_flow() {
                return Ok(result);
            }
        }
    }
    Ok(result)
}

/// The pipeline at `stage` of an and-or list, unless the result before it skips it.
pub(crate) fn next_stage<'a>(
    and_or: &'a ast::AndOrList,
    stage: usize,
    result: &ExecutionResult,
) -> Option<&'a ast::Pipeline> {
    match stage.checked_sub(1).and_then(|i| and_or.additional.get(i)) {
        None => Some(&and_or.first),
        Some(ast::AndOr::And(next)) => result.is_success().then_some(next),
        Some(ast::AndOr::Or(next)) => (!result.is_success()).then_some(next),
    }
}

fn one<SE: ShellExtensions>(
    pipeline: &ast::Pipeline,
    shell: &mut Shell<SE>,
    params: &ExecutionParameters,
    suppress: bool,
    calls: bool,
) -> Option<Result<ExecutionResult, Box<Call>>> {
    let [ast::Command::Simple(cmd)] = pipeline.seq.as_slice() else {
        return None;
    };
    if pipeline.timed.is_some() {
        return None;
    }
    match (&cmd.prefix, &cmd.word_or_name) {
        (Some(prefix), None) if cmd.suffix.is_none() => {
            let [Item::AssignmentWord(assignment, _)] = prefix.0.as_slice() else {
                return None;
            };
            assign(shell, assignment)?;
            Some(Ok(finish(
                shell,
                pipeline,
                suppress,
                ExecutionResult::success(),
            )))
        }
        (prefix, Some(name)) => {
            let position = name.loc.as_ref().map(|span| &span.start);
            let name = name.value.as_str();
            if name != "[" && !literal(name.as_bytes()) {
                return None;
            }
            let ifs = match prefix {
                Some(prefix) if name == "read" => Some(separators(shell, prefix)?),
                Some(_) => return None,
                None => None,
            };
            let function = shell.funcs().get(name).cloned();
            let mut fast = None;
            let mut flow = ExecutionControlFlow::Normal;
            if function.is_some() {
                if pipeline.bang || ifs.is_some() || shell.is_last(pipeline) {
                    return None;
                }
            } else {
                let builtin = shell.builtins().get(name).filter(|b| b.is_enabled())?;
                fast = builtin.fast();
                flow = match name {
                    "break" if shell.loops() > 0 => ExecutionControlFlow::BreakLoop { levels: 0 },
                    "continue" if shell.loops() > 0 => {
                        ExecutionControlFlow::ContinueLoop { levels: 0 }
                    }
                    "return" if shell.in_function() || shell.in_sourced_script() => {
                        ExecutionControlFlow::ReturnFromFunctionOrScript
                    }
                    _ if fast.is_some() => flow,
                    _ => return None,
                };
            }
            let mut words = WORDS.take();
            let items = cmd.suffix.as_ref().map_or(&[][..], |s| s.0.as_slice());
            let result = expand(shell, name, items, &mut words).and_then(|()| {
                let args = &words[..=items.len()];
                if let Some(function) = function {
                    shell.set_current_pos(position.cloned());
                    commands::set_command_variable(shell, |t| commands::write_command(t, cmd));
                    let call = Box::new(Call {
                        function,
                        name: name.to_owned(),
                        args: args[1..].iter().map(ToString::to_string).collect(),
                        suppress,
                        entered: None,
                    });
                    return Some(Err(call));
                }
                let result = if let Some(fast) = fast {
                    shell.set_current_pos(position.cloned());
                    let mut text = NAME.take();
                    text.clear();
                    text.push_str(name);
                    let scope = env::EnvironmentScope::Command;
                    let own = ifs.is_some();
                    if let Some(ifs) = ifs {
                        shell.env_mut().push_scope(scope);
                        shell.env_mut().add("IFS", ifs, scope).ok()?;
                    }
                    let mut context = commands::ExecutionContext::new(shell, text, params.clone());
                    let result = fast(&mut context, args);
                    let name = context.command_name;
                    if own {
                        shell.env_mut().pop_scope(scope).ok()?;
                    }
                    let result = result?;
                    match result {
                        Ok(code) => {
                            NAME.set(name);
                            ExecutionResult::new(code)
                        }
                        Err(err) => builtin_error(shell, params, err, name),
                    }
                } else {
                    let code = match (flow, args) {
                        (_, [_]) if name != "return" => 0,
                        (_, [_]) => shell.last_exit_status(),
                        (ExecutionControlFlow::ReturnFromFunctionOrScript, [_, code]) => {
                            (i32::try_from(canonical(code.as_text()?)?).ok()? & 0xff) as u8
                        }
                        _ => return None,
                    };
                    let mut result = ExecutionResult::new(code);
                    result.next_control_flow = flow;
                    shell.set_current_pos(position.cloned());
                    result
                };
                // Only now: a refused command does it again.
                commands::set_command_variable(shell, |t| commands::write_command(t, cmd));
                shell.set_last_arg(args.last().and_then(CommandArg::as_text));
                Some(Ok(finish(shell, pipeline, suppress, result)))
            });
            // Don't keep the storage of a few huge words for the rest of the session.
            words.truncate(16);
            words.retain(|word| matches!(word, CommandArg::String(s) if s.capacity() <= 4096));
            WORDS.set(words);
            match result {
                Some(Err(call)) if calls => Some(enter(shell, params, call)),
                result => result,
            }
        }
        _ => None,
    }
}

/// The `IFS` of `IFS=, read ...`, unless setting it takes more than a new variable.
fn separators(
    shell: &Shell<impl ShellExtensions>,
    prefix: &ast::CommandPrefix,
) -> Option<ShellVariable> {
    let [Item::AssignmentWord(assignment, _)] = prefix.0.as_slice() else {
        return None;
    };
    let (ast::AssignmentName::VariableName(name), ast::AssignmentValue::Scalar(word)) =
        (&assignment.name, &assignment.value)
    else {
        return None;
    };
    let plain = shell.env().get("IFS").is_none_or(|(_, var)| {
        !var.is_readonly() && !var.is_treated_as_integer() && !var.is_treated_as_nameref()
    });
    if name != "IFS" || assignment.append || !plain {
        return None;
    }
    let word = word.value.as_str();
    let value = if word.is_empty() || literal(word.as_bytes()) {
        word.to_owned()
    } else {
        expansion::borrow_word(shell, word, true)?.into_owned()
    };
    Some(ShellVariable::new(ShellValue::String(value)))
}

fn expand(
    shell: &Shell<impl ShellExtensions>,
    name: &str,
    items: &[Item],
    words: &mut Vec<CommandArg>,
) -> Option<()> {
    let mut put = |index: usize, text: &str| match words.get_mut(index) {
        Some(CommandArg::String(word)) => {
            word.clear();
            word.push_str(text);
        }
        _ => {
            words.truncate(index);
            words.push(CommandArg::String(text.to_owned()));
        }
    };
    put(0, name);
    for (index, item) in items.iter().enumerate() {
        let Item::Word(word) = item else {
            return None;
        };
        let word = word.value.as_str();
        if literal(word.as_bytes()) || matches!(word, "]" | "!" | "!=") {
            put(index + 1, word);
        } else {
            put(index + 1, &expansion::borrow_word(shell, word, false)?);
        }
    }
    Some(())
}

/// Enters a function and runs its body here as far as the shortcut goes.
fn enter<SE: ShellExtensions>(
    shell: &mut Shell<SE>,
    params: &ExecutionParameters,
    mut call: Box<Call>,
) -> Result<ExecutionResult, Box<Call>> {
    let function = call.function.clone();
    let ast::FunctionBody(ast::CompoundCommand::BraceGroup(body), None) =
        &function.definition().body
    else {
        return Err(call);
    };
    let args = std::mem::take(&mut call.args);
    let last = args.last().cloned();
    let entered = shell
        .enter_function(&call.name, &function, args)
        .map(ShellGuard::suspend);
    let mut inside = match entered {
        Ok(guard) => shell.resume(guard),
        Err(err) => return Ok(leave(shell, params, &call, last, Err(err))),
    };
    let result = from(
        &body.list,
        (0, 0),
        ExecutionResult::success(),
        &mut inside,
        &params_for(params, call.suppress),
        false,
    );
    match result {
        Ok(result) => {
            drop(inside);
            Ok(leave(shell, params, &call, last, Ok(result)))
        }
        Err(stop) => {
            call.args.extend(last);
            call.entered = Some((inside.suspend(), stop));
            Err(call)
        }
    }
}

/// Finishes a function call that left the shortcut.
pub(crate) async fn resume<SE: ShellExtensions>(
    shell: &mut Shell<SE>,
    params: &ExecutionParameters,
    call: Box<Call>,
) -> Result<ExecutionResult, error::Error> {
    let mut call = if call.entered.is_none() {
        match enter(shell, params, call) {
            Ok(result) => return Ok(result),
            Err(call) => call,
        }
    } else {
        call
    };
    let last = call.args.last().cloned();
    let function = call.function.clone();
    let inner = params_for(params, call.suppress);
    let result = match (call.entered.take(), &function.definition().body) {
        (Some((guard, stop)), ast::FunctionBody(ast::CompoundCommand::BraceGroup(body), _)) => {
            let mut inside = shell.resume(guard);
            let result = interp::finish_list(&body.list, stop, &mut inside, &inner).await;
            if inside.traps().handles(TrapSignal::Return) {
                Box::pin(inside.run_return_trap(result, &inner)).await
            } else {
                result
            }
        }
        _ => {
            let context =
                commands::ExecutionContext::new(shell, call.name.clone(), inner.into_owned());
            let args = std::mem::take(&mut call.args);
            match commands::invoke_shell_function(function, context, &args).await {
                Ok(ExecutionSpawnResult::Completed(result)) => Ok(result),
                Ok(_) => error::unimp("a function call returned before it ended"),
                Err(err) => Err(err),
            }
        }
    };
    let result = result.map_err(|err| commands::leave_function(shell, params, err))?;
    Ok(leave(shell, params, &call, last, Ok(result)))
}

fn params_for(params: &ExecutionParameters, suppress: bool) -> Cow<'_, ExecutionParameters> {
    let mut params = Cow::Borrowed(params);
    if suppress != params.suppress_errexit {
        params.to_mut().suppress_errexit = suppress;
    }
    params
}

// A function call's end, once its frame is gone.
fn leave(
    shell: &mut Shell<impl ShellExtensions>,
    params: &ExecutionParameters,
    call: &Call,
    last: Option<String>,
    result: Result<ExecutionResult, error::Error>,
) -> ExecutionResult {
    shell.set_last_arg(Some(last.as_deref().unwrap_or(&call.name)));
    let result = result
        .and_then(commands::end_function)
        .unwrap_or_else(|err| report(shell, params, err));
    settle(shell, call.suppress, result)
}

fn builtin_error(
    shell: &Shell<impl ShellExtensions>,
    params: &ExecutionParameters,
    err: error::Error,
    name: String,
) -> ExecutionResult {
    let err = error::Error::from(error::ErrorKind::BuiltinError(Box::new(err), name));
    match err.as_io_error() {
        Some(io)
            if io.kind() == std::io::ErrorKind::BrokenPipe
                && let Some(end) = commands::broken_pipe(shell) =>
        {
            end
        }
        _ => report(shell, params, err),
    }
}

fn report(
    shell: &Shell<impl ShellExtensions>,
    params: &ExecutionParameters,
    err: error::Error,
) -> ExecutionResult {
    let _ = shell.display_error(&mut params.stderr(shell), &err);
    err.into_result(shell)
}

fn finish(
    shell: &mut Shell<impl ShellExtensions>,
    pipeline: &ast::Pipeline,
    suppress: bool,
    result: ExecutionResult,
) -> ExecutionResult {
    let mut result = settle(shell, suppress || pipeline.bang, result);
    if pipeline.bang && !result.is_return_or_exit() {
        result.exit_code = u8::from(result.is_success()).into();
        shell.set_last_exit_status(result.exit_code.into());
    }
    result
}

/// Records what a pipeline of one command leaves behind.
pub(crate) fn settle(
    shell: &mut Shell<impl ShellExtensions>,
    suppress: bool,
    mut result: ExecutionResult,
) -> ExecutionResult {
    let code = result.exit_code.into();
    let statuses = shell.last_pipeline_statuses_mut();
    statuses.clear();
    statuses.push(code);
    shell.set_last_exit_status(code);
    if !suppress {
        shell.apply_errexit_if_enabled(&mut result);
    }
    result
}

/// Whether a compound command that just ran leaves nothing more than its status.
pub(crate) fn settles(shell: &Shell<impl ShellExtensions>, result: &ExecutionResult) -> bool {
    ready(shell) && !matches!(result.exit_code, crate::ExecutionExitCode::Signaled(_))
}

fn assign(shell: &mut Shell<impl ShellExtensions>, assignment: &ast::Assignment) -> Option<()> {
    let (ast::AssignmentName::VariableName(name), ast::AssignmentValue::Scalar(word)) =
        (&assignment.name, &assignment.value)
    else {
        return None;
    };
    let word = word.value.as_str();
    // Only replace an existing ordinary string. Creation and attributes have more rules.
    let (_, var) = shell.env().get(name)?;
    if !matches!(var.value(), ShellValue::String(_))
        || var.is_readonly()
        || var.is_treated_as_integer()
        || var.is_treated_as_nameref()
        || !matches!(
            var.get_update_transform(),
            ShellVariableUpdateTransform::None
        )
    {
        return None;
    }
    let number;
    let mut append = assignment.append;
    let value = if word.is_empty() || literal(word.as_bytes()) {
        Cow::Borrowed(word)
    } else if let Some(expr) = word.strip_prefix("$((").and_then(|s| s.strip_suffix("))")) {
        let mut text = Digits::default();
        write!(text, "{}", decimal(shell, expr)?).ok()?;
        number = text;
        Cow::Borrowed(number.as_str())
    } else if let Some(command) = word
        .strip_prefix("$(")
        .and_then(|s| s.strip_suffix(')'))
        .or_else(|| word.strip_prefix("\"$(")?.strip_suffix(")\""))
    {
        // A single substitution is neither split nor globbed in an assignment.
        // Keep the interpreter responsible for NUL warnings and pipe errors.
        if crate::hot::special(name) || var.is_trace_enabled() {
            return None;
        }
        let mut output = commands::quoted_output(shell, command)?;
        if output.contains('\0') {
            return None;
        }
        check_pipe().ok()?;
        output.truncate(output.trim_end_matches('\n').len());
        Cow::Owned(output)
    } else if !append && let Some(suffix) = expansion::append_suffix(shell, name, word) {
        append = true;
        Cow::Owned(suffix)
    } else if let Some(value) = element(shell, word) {
        Cow::Owned(value.to_owned())
    } else {
        Cow::Owned(expansion::borrow_word(shell, word, true)?.into_owned())
    };
    let (_, var) = shell.env_mut().get_mut(name)?;
    match value {
        // Reuse the variable's storage.
        Cow::Borrowed(text) if !append => var.plain_text()?.push_str(text),
        value => var
            .assign(ShellValueLiteral::Scalar(value.into_owned()), append)
            .ok()?,
    }
    shell.set_last_arg(None);
    Some(())
}

/// The text of one integer.
#[derive(Default)]
struct Digits {
    bytes: [u8; 20],
    len: usize,
}

impl Digits {
    fn as_str(&self) -> &str {
        std::str::from_utf8(&self.bytes[..self.len]).unwrap_or_default()
    }
}

impl std::fmt::Write for Digits {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        let end = self.len + s.len();
        self.bytes
            .get_mut(self.len..end)
            .ok_or(std::fmt::Error)?
            .copy_from_slice(s.as_bytes());
        self.len = end;
        Ok(())
    }
}

/// Reads `${name[index]}` from an indexed array.
fn element<'a>(shell: &'a Shell<impl ShellExtensions>, word: &str) -> Option<&'a str> {
    let word = word
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .unwrap_or(word);
    let (name, index) = word
        .strip_prefix("${")?
        .strip_suffix("]}")?
        .split_once('[')?;
    if !env::valid_variable_name(name) {
        return None;
    }
    let index = expansion::simple_index(shell, index)?;
    let (_, var) = shell.env().get(name)?;
    match var.value() {
        ShellValue::IndexedArray(values) if !var.is_treated_as_nameref() => {
            values.get(&(index as u64)).map(String::as_str)
        }
        _ => None,
    }
}

/// Evaluates integer arithmetic that can't fail, assign or run anything. Other
/// operators, bases, overflow and division by zero go to the full evaluator.
fn decimal(shell: &Shell<impl ShellExtensions>, text: &str) -> Option<i64> {
    let mut rest = text.as_bytes();
    let value = sum(shell, &mut rest, 0)?;
    skip_blanks(&mut rest);
    rest.is_empty().then_some(value)
}

fn skip_blanks(rest: &mut &[u8]) {
    while let [b' ' | b'\t', tail @ ..] = rest {
        *rest = tail;
    }
}

fn sum(shell: &Shell<impl ShellExtensions>, rest: &mut &[u8], depth: u8) -> Option<i64> {
    let mut left = product(shell, rest, depth)?;
    loop {
        skip_blanks(rest);
        let (op, tail) = match rest {
            [op @ (b'+' | b'-'), tail @ ..] => (*op, tail),
            _ => return Some(left),
        };
        *rest = tail;
        let right = product(shell, rest, depth)?;
        left = if op == b'+' {
            left.checked_add(right)?
        } else {
            left.checked_sub(right)?
        };
    }
}

fn product(shell: &Shell<impl ShellExtensions>, rest: &mut &[u8], depth: u8) -> Option<i64> {
    let mut left = operand(shell, rest, depth)?;
    loop {
        skip_blanks(rest);
        let (op, tail) = match rest {
            [op @ (b'*' | b'/' | b'%'), tail @ ..] => (*op, tail),
            _ => return Some(left),
        };
        *rest = tail;
        let right = operand(shell, rest, depth)?;
        left = match op {
            b'*' => left.checked_mul(right)?,
            b'/' => left.checked_div(right)?,
            _ => left.checked_rem(right)?,
        };
    }
}

fn operand(shell: &Shell<impl ShellExtensions>, rest: &mut &[u8], depth: u8) -> Option<i64> {
    skip_blanks(rest);
    if let [b'(', tail @ ..] = rest {
        if depth == 32 {
            return None;
        }
        *rest = tail;
        let value = sum(shell, rest, depth + 1)?;
        skip_blanks(rest);
        *rest = rest.strip_prefix(b")")?;
        return Some(value);
    }
    let dollar = rest.first() == Some(&b'$');
    if dollar {
        *rest = &rest[1..];
    }
    let braces = dollar && rest.first() == Some(&b'{');
    if braces {
        *rest = &rest[1..];
    }
    let end = rest
        .iter()
        .position(|b| !b.is_ascii_alphanumeric() && *b != b'_')
        .unwrap_or(rest.len());
    let token = std::str::from_utf8(&rest[..end]).ok()?;
    *rest = &rest[end..];
    if braces {
        *rest = rest.strip_prefix(b"}")?;
    }
    if !dollar && token.as_bytes().first()?.is_ascii_digit() {
        return canonical(token);
    }
    let value = canonical(expansion::string_parameter(shell, token)?)?;
    // `$x` is substituted as text, where a sign could join a neighboring operator.
    (!dollar || value >= 0).then_some(value)
}

/// A decimal integer exactly as the shell prints it, so never octal.
fn canonical(text: &str) -> Option<i64> {
    let digits = text.strip_prefix('-').unwrap_or(text);
    if digits.starts_with('0') && text != "0" || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

/// Fails as creating a pipe does when the process has no descriptors left.
pub(crate) fn check_pipe() -> Result<(), error::Error> {
    // SAFETY: both duplicates are owned here and closed once.
    #[cfg(unix)]
    unsafe {
        let first = libc::fcntl(2, libc::F_DUPFD_CLOEXEC, 0);
        let second = libc::fcntl(2, libc::F_DUPFD_CLOEXEC, 0);
        for fd in [first, second] {
            if fd >= 0 {
                libc::close(fd);
            }
        }
        if first >= 0 && second >= 0 {
            return Ok(());
        }
    }
    drop(sys::pipes::pipe()?);
    Ok(())
}
