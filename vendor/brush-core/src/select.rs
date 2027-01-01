//! JBash: the `select` command.

use std::io::Write as _;

use brush_parser::ast;
use unicode_width::UnicodeWidthStr as _;

use crate::{
    ExecutionParameters, ExecutionResult, Shell,
    commands::{self, CommandArg, ExecutionContext},
    error, extensions, interp,
};

/// Asks for one of the values until the input ends or the body leaves the loop.
pub(crate) async fn execute(
    each: &ast::ForClauseCommand,
    shell: &mut Shell<impl extensions::ShellExtensions>,
    params: &ExecutionParameters,
) -> Result<ExecutionResult, error::Error> {
    let mut head = String::new();
    let _ = each.write_head("select", &mut head);
    if let Some(failed) = interp::check_loop_name(&each.variable_name, shell, params) {
        return Ok(failed);
    }
    if shell.options().print_commands_and_arguments {
        shell.trace_command(params, head.clone()).await;
    }
    let values = interp::loop_values(each, shell, params).await?;
    if values.is_empty() {
        shell.set_last_exit_status(0);
        return Ok(ExecutionResult::success());
    }
    let mut show = true;
    let result = loop {
        if interp::traces(shell) {
            shell.set_current_cmd(each);
            let head = head.clone();
            if let Some(ended) = Box::pin(commands::before_part(shell, params, head)).await
                && !(ended.is_break() || ended.is_continue())
            {
                break ended;
            }
        }
        let choice = match ask(&values, show, shell, params).await? {
            Ok(choice) => choice.to_owned(),
            Err(ended) => break ended,
        };
        if let Some(failed) =
            interp::set_loop_variable(&each.variable_name, choice, shell, params).await?
        {
            break failed;
        }
        let mut result = interp::run_list(&each.body.list, shell, params).await?;
        let is_break = result.is_break();
        if !result.is_return_or_exit() {
            result.next_control_flow = result.next_control_flow.try_decrement_loop_levels();
        }
        if is_break || !result.is_normal_flow() {
            break result;
        }
        // As in Bash the list comes back only after an empty answer.
        show = shell
            .env_str("REPLY")
            .is_some_and(|answer| answer.is_empty());
    };
    shell.set_last_exit_status(result.exit_code.into());
    Ok(result)
}

/// Prints the list if it is to `show`, and reads an answer, again after an empty one. Returns what
/// was chosen, which is nothing for an answer that is no number of the list, or the result at the
/// end of the input.
async fn ask<'a>(
    values: &'a [String],
    mut show: bool,
    shell: &mut Shell<impl extensions::ShellExtensions>,
    params: &ExecutionParameters,
) -> Result<Result<&'a str, ExecutionResult>, error::Error> {
    let prompt = shell
        .env_str("PS3")
        .map_or_else(|| "#? ".to_owned(), |prompt| prompt.into_owned());
    loop {
        let list = show.then(|| menu(values, columns(shell)));
        let list = list.unwrap_or_default();
        let _ = write!(params.stderr(shell), "{list}{prompt}");
        let Some(read) = shell.builtins().get("read").cloned() else {
            return Ok(Err(ExecutionResult::general_error()));
        };
        let context = ExecutionContext::new(shell, "read".to_owned(), params.clone());
        let args = vec![CommandArg::String("read".to_owned())];
        let result = Box::pin(commands::execute_builtin_command(&read, context, args)).await?;
        if !result.is_normal_flow() {
            return Ok(Err(result));
        }
        if !result.is_success() {
            let _ = writeln!(params.stdout(shell));
            return Ok(Err(ExecutionResult::general_error()));
        }
        let answer = shell.env_str("REPLY").unwrap_or_default();
        if answer.is_empty() {
            show = true;
            continue;
        }
        let number = answer.trim().parse::<usize>().ok();
        let chosen = number.and_then(|number| values.get(number.checked_sub(1)?));
        return Ok(Ok(chosen.map_or("", String::as_str)));
    }
}

/// How wide the list can be: `COLUMNS`, the terminal, or 80 as in Bash 5.3.
fn columns(shell: &Shell<impl extensions::ShellExtensions>) -> usize {
    let set = shell.env_str("COLUMNS");
    let set = set.and_then(|text| text.trim().parse().ok());
    set.filter(|columns| *columns > 0)
        .or_else(|| Some(terminal_size::terminal_size()?.0.0.into()))
        .unwrap_or(80)
}

/// Returns the numbered values in the columns of Bash.
fn menu(values: &[String], width: usize) -> String {
    const TAB: usize = 8;
    let digits = |number: usize| number.to_string().len();
    let last = digits(values.len());
    let widest = values.iter().map(|value| value.width()).max();
    let column = widest.unwrap_or_default() + last + ") ".len() + 2;
    let mut rows = values.len().div_ceil((width / column).max(1));
    if rows == 1 {
        rows = values.len();
    }
    let mut text = String::new();
    for row in 0..rows {
        let mut start = 0;
        for index in (row..values.len()).step_by(rows) {
            let digits = if start == 0 { digits(rows) } else { last };
            let value = &values[index];
            text.push_str(&format!("{:digits$}) {value}", index + 1));
            if index + rows >= values.len() {
                break;
            }
            let mut at = start + digits + ") ".len() + value.width();
            start += column;
            while at < start {
                if start / TAB > at / TAB {
                    text.push('\t');
                    at += TAB - at % TAB;
                } else {
                    text.push(' ');
                    at += 1;
                }
            }
        }
        text.push('\n');
    }
    text
}
