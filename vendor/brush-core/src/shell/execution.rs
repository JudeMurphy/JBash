//! Execution support for shell.

use std::{io::Write as _, path::Path};

use crate::{
    ExecutionControlFlow, ExecutionParameters, ExecutionResult, ProcessGroupPolicy, SourceInfo,
    arithmetic::Evaluatable as _, callstack, error, interp::Execute as _,
};

impl<SE: crate::extensions::ShellExtensions> crate::Shell<SE> {
    /// Returns the default execution parameters for this shell.
    pub fn default_exec_params(&self) -> ExecutionParameters {
        let mut params = ExecutionParameters::default();

        params.process_group_policy = if self.options.enable_job_control {
            ProcessGroupPolicy::NewProcessGroup
        } else {
            ProcessGroupPolicy::SameProcessGroup
        };

        params
    }

    pub(super) async fn source_if_exists(
        &mut self,
        path: impl AsRef<Path>,
        params: &ExecutionParameters,
    ) -> Result<bool, error::Error> {
        let path = path.as_ref();
        if path.exists() {
            // TODO(startup): an `exit` in a startup file should end the shell, but
            // `load_config` has no way to tell its caller to stop; until it does, the
            // file's result is dropped. Tracked by the compat case "exit in an rc file
            // ends the shell".
            let _ = self
                .source_script(path, std::iter::empty::<String>(), params)
                .await?;
            Ok(true)
        } else {
            tracing::debug!("skipping non-existent file: {}", path.display());
            Ok(false)
        }
    }

    /// Source the given file as a shell script, returning the execution result.
    ///
    /// # Arguments
    ///
    /// * `path` - The path to the file to source.
    /// * `args` - The arguments to pass to the script as positional parameters.
    /// * `params` - Execution parameters.
    pub async fn source_script<S: Into<String>, P: AsRef<Path>, I: Iterator<Item = S>>(
        &mut self,
        path: P,
        args: I,
        params: &ExecutionParameters,
    ) -> Result<ExecutionResult, error::Error> {
        self.parse_and_execute_script_file(
            path.as_ref(),
            args,
            params,
            callstack::ScriptCallType::Source,
        )
        .await
    }

    /// Source an already parsed program, as [`Self::source_script`] sources a file: in a
    /// script's call frame, with `args` as its positional parameters. A library sourced by
    /// many scripts then needs parsing only once.
    ///
    /// Parsing is the caller's job. A parse error never reaches this function, so it is not
    /// reported as fatal the way [`Self::source_script`] reports one. The program also keeps
    /// the [`Self::parser_options`] it was parsed with (e.g., extended globbing), so a cache
    /// of parsed programs should be keyed on them.
    ///
    /// # Arguments
    ///
    /// * `program` - The parsed program to run.
    /// * `source_info` - Where the program came from, for its call frame and errors.
    /// * `args` - The arguments to pass to the script as positional parameters.
    /// * `params` - Execution parameters.
    pub async fn source_program<S: Into<String>, I: Iterator<Item = S>>(
        &mut self,
        program: &brush_parser::ast::Program,
        source_info: &crate::SourceInfo,
        args: I,
        params: &ExecutionParameters,
    ) -> Result<ExecutionResult, error::Error> {
        self.run_in_script_frame(
            callstack::ScriptCallType::Source,
            source_info,
            args,
            (Ok(program), None),
            params,
        )
        .await
    }

    /// Parse and execute the given file as a shell script, returning the execution result.
    ///
    /// # Arguments
    ///
    /// * `path` - The path to the file to source.
    /// * `args` - The arguments to pass to the script as positional parameters.
    /// * `params` - Execution parameters.
    /// * `call_type` - The type of script call being made.
    async fn parse_and_execute_script_file<
        S: Into<String>,
        P: AsRef<Path>,
        I: Iterator<Item = S>,
    >(
        &mut self,
        path: P,
        args: I,
        params: &ExecutionParameters,
        call_type: callstack::ScriptCallType,
    ) -> Result<ExecutionResult, error::Error> {
        let path = path.as_ref();
        tracing::debug!("sourcing: {}", path.display());

        let mut options = std::fs::File::options();
        options.read(true);

        #[cfg(target_os = "macos")]
        let fifo = if self.has_to_wait_for(path) {
            let access = nix::fcntl::OFlag::O_RDONLY;
            match Box::pin(self.open_fifo(path, access, false, params)).await {
                Ok(opened) => Some(opened),
                Err(err) => return err.from_handler().ok_or(err),
            }
        } else {
            None
        };
        #[cfg(not(target_os = "macos"))]
        let fifo = None;
        let mut opened_file = fifo
            .unwrap_or_else(|| self.open_file(&options, path, params))
            .map_err(|e| error::ErrorKind::FailedSourcingFile(path.to_owned(), e))?;

        if opened_file.is_dir() {
            return Err(error::ErrorKind::FailedSourcingFile(
                path.to_owned(),
                std::io::Error::from(std::io::ErrorKind::IsADirectory),
            )
            .into());
        }

        let source_info = crate::SourceInfo::from(path.to_owned());
        let mut text = Vec::new();
        #[cfg(target_os = "macos")]
        if !opened_file.is_file() {
            match Box::pin(self.read_all(&opened_file, params)).await? {
                Ok(all) => text = all,
                Err(ended) => return Ok(ended),
            }
        }
        let _ = std::io::Read::read_to_end(&mut opened_file, &mut text);
        if matches!(call_type, callstack::ScriptCallType::Run)
            && opened_file.is_file()
            && is_binary(&text)
        {
            return Err(error::ErrorKind::FailedSourcingFile(
                path.to_owned(),
                std::io::Error::other("cannot execute binary file"),
            )
            .into());
        }
        // As in Bash, the others are left out.
        text.retain(|byte| *byte != 0);
        let (parse_result, before) = self.parse_file(&text, opened_file);

        self.run_in_script_frame(
            call_type,
            &source_info,
            args,
            (parse_result, before),
            params,
        )
        .await
    }

    /// Runs a script's program in a new call frame for the script, as every way of running
    /// a script file or a parsed program as a script does: enters the frame, runs the
    /// program (or reports why it failed to parse), reports any error, and ends the
    /// script's `return` at the script's boundary.
    ///
    /// # Arguments
    ///
    /// * `call_type` - The type of script call being made.
    /// * `source_info` - Where the script came from, for its call frame and errors.
    /// * `args` - The arguments to pass to the script as positional parameters.
    /// * `parsed` - The script's parsed program, or the error parsing it failed with and the
    ///   lines before that.
    /// * `params` - Execution parameters.
    async fn run_in_script_frame<
        S: Into<String>,
        I: Iterator<Item = S>,
        P: std::borrow::Borrow<brush_parser::ast::Program>,
    >(
        &mut self,
        call_type: callstack::ScriptCallType,
        source_info: &crate::SourceInfo,
        args: I,
        (parsed, before): (
            Result<P, brush_parser::ParseError>,
            Option<brush_parser::ast::Program>,
        ),
        params: &ExecutionParameters,
    ) -> Result<ExecutionResult, error::Error> {
        let mut shell = self.enter_script(call_type, source_info, args.map(Into::into));
        let ended = shell.run_before_error(before, source_info, params).await?;
        let mut result = match (ended, parsed) {
            (Some(result), _) => result,
            (None, Err(err)) if matches!(call_type, callstack::ScriptCallType::Source) => {
                shell.failed_to_parse(err, source_info, params)
            }
            (None, parsed) => shell.run_parsed_result(parsed, source_info, params).await?,
        };
        let at_start = params.at_start && shell.call_stack.depth() == 1;
        let has_handler = matches!(call_type, callstack::ScriptCallType::Source)
            && !at_start
            && shell.traps.handles(crate::traps::TrapSignal::Return);
        let file = shell.call_stack.iter_mut().next();
        let mut own = file.and_then(|file| match &file.frame_type {
            callstack::FrameType::Script(call) => {
                Some((std::mem::take(&mut file.args), call.sets_args?))
            }
            _ => None,
        });
        drop(shell);
        // JBash: as in Bash the file is off the call stack when the handler runs, but its arguments
        // still count. Those that it got from `set` stay, unless a function reads it.
        if let Some((args, _)) = &mut own {
            std::mem::swap(self.current_shell_args_mut(), args);
        }
        let handled = if has_handler {
            Box::pin(self.run_return_trap(Ok(result), params)).await
        } else {
            Ok(result)
        };
        if let Some((args, sets)) = own
            && (!sets || self.in_function())
        {
            *self.current_shell_args_mut() = args;
        }
        result = handled?;

        // A `return` that ended the script has been used up at the script's boundary. All
        // other control flow is preserved.
        if matches!(
            result.next_control_flow,
            ExecutionControlFlow::ReturnFromFunctionOrScript
        ) {
            result.next_control_flow = ExecutionControlFlow::Normal;
        }

        Ok(result)
    }

    /// Executes the given string as a shell program, returning the resulting exit status.
    ///
    /// # Arguments
    ///
    /// * `command` - The command to execute.
    /// * `source_info` - Information about the source of the command text.
    /// * `params` - Execution parameters.
    pub async fn run_string<S: Into<String>>(
        &mut self,
        command: S,
        source_info: &crate::SourceInfo,
        params: &ExecutionParameters,
    ) -> Result<ExecutionResult, error::Error> {
        let command = command.into();
        #[cfg(target_os = "macos")]
        if self.starts_line() {
            return Box::pin(self.run_line(command, source_info, params)).await;
        }
        let parsed = self.parse_string(command.as_str());
        let before = parsed
            .is_err()
            .then(|| self.parse_before_error(command.as_bytes()));
        if let Some(result) = self.run_before_error(before, source_info, params).await? {
            return Ok(result);
        }
        match parsed {
            Err(err) if !self.options().posix_mode => {
                Ok(self.failed_to_parse(err, source_info, params))
            }
            parsed => self.run_parsed_result(parsed, source_info, params).await,
        }
    }

    /// JBash: returns whether what runs now is a line of an interactive shell, not a part of one.
    #[cfg(target_os = "macos")]
    fn starts_line(&self) -> bool {
        let session = |frame: &callstack::Frame| frame.frame_type.is_interactive_session();
        self.options().interactive
            && self.owns_process()
            && self.call_stack.current_frame().is_some_and(session)
            && !crate::sys::unix::pending::in_line()
    }

    /// JBash: runs a line of an interactive shell. As in Bash 5.3, Ctrl-C ends all of it and not
    /// the shell.
    #[cfg(target_os = "macos")]
    async fn run_line(
        &mut self,
        command: String,
        source_info: &crate::SourceInfo,
        params: &ExecutionParameters,
    ) -> Result<ExecutionResult, error::Error> {
        use crate::{ExecutionExitCode, sys::unix::pending};

        let mut params = params.clone();
        params.line = Some(pending::start_line(&mut self.traps)?);
        let result = {
            let mut run = std::pin::pin!(self.run_string(command, source_info, &params));
            loop {
                tokio::select! {
                    biased;
                    result = &mut run => break Some(result),
                    () = pending::interrupted() => {}
                }
                // A subshell that has not seen it yet can clean up. Then the rest ends by itself.
                if let std::task::Poll::Ready(result) = futures::poll!(&mut run) {
                    break Some(result);
                }
                if pending::ending() {
                    break None;
                }
            }
        };
        // What runs on other threads sees it, too.
        let over = result.is_none();
        let interrupted = over || params.line.is_some_and(pending::is_over);
        pending::end_line(over);
        if let Some(result) = result
            && !interrupted
        {
            return result;
        }
        *self.loops_mut() = 0;
        self.give_back_all_files();
        crate::sys::terminal::move_self_to_foreground()?;
        if over {
            // The next prompt isn't to stand behind the `^C`.
            let _ = writeln!(self.stderr());
        }
        let mut result = ExecutionResult::from(ExecutionExitCode::Interrupted);
        let status = result.exit_code.into();
        self.set_last_exit_status(status);
        *self.last_pipeline_statuses_mut() = vec![status];
        if self.options().exit_on_nonzero_command_exit {
            result.next_control_flow = ExecutionControlFlow::ExitShell;
        }
        Ok(result)
    }

    /// JBash: runs the lines before one that can't be parsed. Returns the result if they ended
    /// the script, so that nobody gets to the wrong line.
    async fn run_before_error(
        &mut self,
        before: Option<brush_parser::ast::Program>,
        source_info: &crate::SourceInfo,
        params: &ExecutionParameters,
    ) -> Result<Option<ExecutionResult>, error::Error> {
        let Some(before) = before.filter(|before| !before.complete_commands.is_empty()) else {
            return Ok(None);
        };
        let result = self
            .run_parsed_result(Ok(before), source_info, params)
            .await?;
        Ok(Some(result).filter(|result| !result.is_normal_flow()))
    }

    /// JBash: reports a parse error in `eval`, a trap or a sourced file. As in Bash it's an
    /// error of that command, and the script goes on.
    fn failed_to_parse(
        &mut self,
        err: brush_parser::ParseError,
        source_info: &crate::SourceInfo,
        params: &ExecutionParameters,
    ) -> ExecutionResult {
        let err = error::Error::from(error::ErrorKind::ParseError(err, source_info.clone()));
        let _ = self.display_error(&mut params.stderr(self), &err);
        let result = err.into_result(self);
        self.set_last_exit_status(result.exit_code.into());
        result
    }

    /// Executes the given command, provided to a shell executable on the command
    /// line (i.e., via `-c`).
    ///
    /// It is expected that the shell will not be used for any further execution
    /// after this command; this function will perform any necessary shell exit
    /// handling.
    ///
    /// # Arguments
    ///
    /// * `command` - The command to execute.
    pub async fn run_dash_c_command<S: Into<String>>(
        &mut self,
        command: S,
    ) -> Result<ExecutionResult, error::Error> {
        self.start_command_string_mode();

        // Execute the command string.
        let params = self.default_exec_params();
        let source_info = SourceInfo::from("-c");
        // A top-level -c program runs once. Avoid cloning its AST into the parser cache.
        let command = command.into();
        let parsed = self.parse_command_string(&command, &mut params.stderr(self));
        self.unread_statuses = parsed.as_ref().is_ok_and(|program| self.asks_no_statuses(program));
        let before = parsed
            .is_err()
            .then(|| self.parse_before_error(command.as_bytes()));
        let mut result = match self.run_before_error(before, &source_info, &params).await? {
            Some(result) => result,
            None => {
                self.run_parsed_result(parsed, &source_info, &params)
                    .await?
            }
        };

        self.end_command_string_mode()?;
        self.unread_statuses = false;

        // Give the shell a chance to run on-exit tasks. An `exit` there sets the shell's
        // status; a failure there doesn't change the command's outcome.
        if let Ok(Some(status)) = self.run_exit_trap().await {
            result.exit_code = status.into();
        }

        Ok(result)
    }

    /// JBash: whether it makes no difference how the commands before the last one of a pipeline end.
    pub(crate) const fn statuses_unread(&self) -> bool {
        self.unread_statuses && !self.options.return_last_failure_from_pipeline
    }

    /// JBash: whether neither the script nor what a startup file left behind asks for the statuses
    /// of a pipeline.
    fn asks_no_statuses(&self, program: &brush_parser::ast::Program) -> bool {
        let names = crate::unread::Names {
            builtin: &|name| self.builtins().get(name).is_some(),
            integer: &|name| {
                let known = self.env().get(name);
                known.is_some_and(|(_, variable)| variable.is_treated_as_integer())
            },
        };
        self.funcs().iter().next().is_none()
            && !self.env().has_namerefs()
            && names.unread(program)
    }

    /// Executes the given script file, returning the resulting exit status.
    ///
    /// It is expected that the shell will not be used for any further execution
    /// after this command; this function will perform any necessary shell exit
    /// handling.
    ///
    /// # Arguments
    ///
    /// * `script_path` - The path to the script file to execute.
    /// * `args` - The arguments to pass to the script as positional parameters.
    pub async fn run_script<S: Into<String>, P: AsRef<Path>, I: Iterator<Item = S>>(
        &mut self,
        script_path: P,
        args: I,
    ) -> Result<ExecutionResult, error::Error> {
        let params = self.default_exec_params();
        let mut result = self
            .parse_and_execute_script_file(
                script_path.as_ref(),
                args,
                &params,
                callstack::ScriptCallType::Run,
            )
            .await?;

        // Give the shell a chance to run on-exit tasks. An `exit` there sets the shell's
        // status; a failure there doesn't change the script's outcome.
        if let Ok(Some(status)) = self.run_exit_trap().await {
            result.exit_code = status.into();
        }

        Ok(result)
    }

    /// Runs what was parsed, and reports a parse error.
    pub async fn run_parsed_result<P: std::borrow::Borrow<brush_parser::ast::Program>>(
        &mut self,
        parse_result: Result<P, brush_parser::ParseError>,
        source_info: &crate::SourceInfo,
        params: &ExecutionParameters,
    ) -> Result<ExecutionResult, error::Error> {
        // If parsing succeeded, run the program. If there's a parse error, it's fatal (per spec).
        let result = match parse_result {
            Ok(prog) => prog.borrow().execute(self, params).await,
            Err(parse_err) => Err(error::Error::from(error::ErrorKind::ParseError(
                parse_err,
                source_info.clone(),
            ))
            .into_fatal()),
        };

        // Report any errors.
        match result {
            Ok(result) => Ok(result),
            Err(err) => {
                let _ = self.display_error(&mut params.stderr(self), &err);

                let result = err.into_result(self);
                self.set_last_exit_status(result.exit_code.into());

                Ok(result)
            }
        }
    }

    /// Executes the given parsed shell program, returning the resulting exit status.
    ///
    /// # Arguments
    ///
    /// * `program` - The program to execute.
    /// * `params` - Execution parameters.
    pub async fn run_program(
        &mut self,
        program: brush_parser::ast::Program,
        params: &ExecutionParameters,
    ) -> Result<ExecutionResult, error::Error> {
        program.execute(self, params).await
    }

    /// Evaluate the given arithmetic expression, returning the result.
    pub fn eval_arithmetic(
        &mut self,
        expr: &brush_parser::ast::ArithmeticExpr,
    ) -> Result<i64, error::Error> {
        Ok(expr.eval(self)?)
    }
}

/// JBash: checks, as Bash 5.3 does, if a file is no script: it has the start of a program, or a
/// NUL among its first 80 bytes in the first line (after `#!` also in the second).
fn is_binary(text: &[u8]) -> bool {
    let start = &text[..text.len().min(80)];
    let lines = if start.starts_with(b"#!") { 2 } else { 1 };
    start.starts_with(b"\x7fELF")
        || start
            .split(|byte| *byte == b'\n')
            .take(lines)
            .any(|line| line.contains(&0))
}
