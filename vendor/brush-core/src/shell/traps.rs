//! Trap handling for the shell.

use crate::{ExecutionParameters, ExecutionResult, ProcessGroupPolicy, error, traps::TrapSignal};

impl<SE: crate::extensions::ShellExtensions> crate::Shell<SE> {
    /// JBash: returns what a builtin that waits has to look at to stop for a signal with a
    /// handler, if there can be one.
    pub fn watch_traps(&self) -> Option<crate::traps::Watch> {
        let background = self.traps.background.clone();
        (self.traps.catches_signals() && (background.is_some() || self.owns_process()))
            .then_some(crate::traps::Watch(background))
    }

    /// JBash: returns whether signals to this process are meant for this shell.
    pub(crate) const fn owns_process(&self) -> bool {
        self.depth == 0 || self.traps.own_process
    }

    /// Runs any exit steps for the shell.
    ///
    /// This currently includes invoking the `EXIT` trap handler, if any. If the handler
    /// exits the shell, its exit status becomes the shell's last exit status.
    pub async fn on_exit(&mut self) -> Result<(), error::Error> {
        self.run_exit_trap().await?;
        Ok(())
    }

    /// JBash: lets the background jobs that are shell code finish, as they end with this
    /// process. Call it when the shell has nothing else to do.
    pub async fn finish_jobs(&mut self) -> Result<(), error::Error> {
        if !crate::background::needs_shell() {
            return Ok(());
        }
        // From here on signals end the process, and who reads from this shell sees its end.
        let handlers = self.traps.iter_handlers();
        let handled = handlers.filter(|(_, handler)| !handler.command.is_empty());
        for signal in handled.map(|(signal, _)| signal).collect::<Vec<_>>() {
            self.traps.remove_handlers(signal);
        }
        #[cfg(target_os = "macos")]
        crate::sys::unix::pending::update(&mut self.traps)?;
        self.open_files = crate::openfiles::OpenFiles::new();
        crate::background::finish().await;
        Ok(())
    }

    pub(crate) const fn last_mut(&mut self) -> &mut Option<crate::background::Last> {
        &mut self.last
    }

    /// JBash: returns whether this process is there for a job that hasn't started yet, so that
    /// what is redirected now are the files of the process.
    #[cfg(target_os = "macos")]
    pub(crate) const fn prepares_job(&self) -> bool {
        self.traps.own_process && self.last.is_none()
    }

    /// JBash: notes a pipeline that starts, in the shell of a background job.
    pub(crate) fn enter_pipeline(&mut self, pipeline: &brush_parser::ast::Pipeline) {
        use brush_parser::ast::Command;
        let Some(last) = &mut self.last else {
            return;
        };
        let function = match pipeline.seq.as_slice() {
            [Command::Simple(command)] => command
                .word_or_name
                .as_ref()
                .and_then(|name| self.funcs.get(&name.value)),
            _ => None,
        };
        last.enter(pipeline, self.call_stack.function_call_depth(), function);
    }

    /// JBash: returns whether nothing follows the pipeline in this background job.
    pub(crate) fn is_last(&self, pipeline: &brush_parser::ast::Pipeline) -> bool {
        self.last
            .as_ref()
            .is_some_and(|last| last.is(pipeline, self.call_stack.function_call_depth()))
    }

    /// JBash: returns whether nothing is left to do here once the next program has started, and
    /// this process is there for nothing else. So `kill $!` finds the server of
    /// `cd dir && server &`.
    pub(crate) fn can_be_replaced(&self) -> bool {
        let handles = |signal| self.traps.own_handler(signal).is_some();
        self.last
            .as_ref()
            .is_some_and(crate::background::Last::can_be_replaced)
            && self.traps.own_process
            && !handles(TrapSignal::Exit)
            && !handles(TrapSignal::Err)
            && !self.traps.catches_signals()
            && !crate::background::needs_shell()
    }

    /// JBash: notes that the programs of a pipeline have started.
    pub(crate) fn programs_started(&self) {
        if let Some(last) = &self.last
            && (!self.traps.handles(TrapSignal::Exit) || self.traps.is_inherited(TrapSignal::Exit))
        {
            last.started();
        }
    }

    /// JBash: says how deep `exec` is to think that this shell is, and returns how deep it was.
    /// In a subshell it runs the program as a child.
    pub(crate) const fn replace_depth(&mut self, depth: usize) -> usize {
        std::mem::replace(&mut self.depth, depth)
    }

    /// JBash: runs the `EXIT` handler and ends the process with the signal, as Bash does.
    ///
    /// # Arguments
    ///
    /// * `signal` - The signal's number, from [`crate::traps::ended_by_signal`].
    pub async fn end_by_signal(&mut self, signal: i32) -> Result<(), error::Error> {
        #[cfg(target_os = "macos")]
        crate::sys::unix::pending::update(&mut self.traps)?;
        let _ = self.run_exit_trap().await;
        self.traps.remove_handlers(TrapSignal::try_from(signal)?);
        #[cfg(target_os = "macos")]
        crate::sys::unix::pending::update(&mut self.traps)?;
        #[allow(clippy::cast_possible_wrap, reason = "a process ID is an i32")]
        crate::sys::signal::kill_process(std::process::id() as i32, TrapSignal::try_from(signal)?)
    }

    /// Invokes the `EXIT` trap handler, if any. If the handler exits the shell, returns
    /// the status it exits with, having made it the shell's last exit status.
    pub(crate) async fn run_exit_trap(&mut self) -> Result<Option<u8>, error::Error> {
        if !self.traps.handles(TrapSignal::Exit) || std::mem::replace(&mut self.traps.exited, true)
        {
            return Ok(None);
        }

        let result = self
            .invoke_trap_handler(TrapSignal::Exit, &self.default_exec_params())
            .await?;

        if result.is_exit() {
            let status = result.exit_code.into();
            self.set_last_exit_status(status);
            Ok(Some(status))
        } else {
            Ok(None)
        }
    }

    /// JBash: ends a subshell with its body's result. Its own `EXIT` handler runs first, and
    /// an `exit` there gives the status.
    pub(crate) async fn leave_subshell(
        &mut self,
        result: Result<ExecutionResult, error::Error>,
        params: &ExecutionParameters,
    ) -> ExecutionResult {
        let result = self.end_subshell(result, || params.try_stderr(self));
        if !self.traps.handles(TrapSignal::Exit) || self.traps.is_inherited(TrapSignal::Exit) {
            return result;
        }
        self.set_last_exit_status(result.exit_code.into());
        let handler = Box::pin(self.invoke_trap_handler(TrapSignal::Exit, params)).await;
        match handler {
            Ok(handler) if handler.is_exit() => handler.exit_code.into(),
            Ok(_) => result,
            Err(err) => {
                let _ = self.end_subshell(Err(err), || params.try_stderr(self));
                result
            }
        }
    }

    /// Invokes the handler registered for `signal`, if any.
    ///
    /// Behavior varies by signal type:
    ///
    /// * **Per-signal recursion guard** — each trap guards against its own self-recursion, but
    ///   different traps *can* fire from within each other's handlers (matching bash semantics).
    ///
    /// * **Inheritance** — in functions and subshells, some traps are only inherited when the
    ///   corresponding shell option is enabled (e.g. `errtrace` / `set -E` for `ERR`, `functrace` /
    ///   `set -T` for `DEBUG`/`RETURN`).
    ///
    /// * **`$?` preservation** — `last_exit_status` is saved before and restored after the handler
    ///   runs so the trap does not clobber the status that triggered it.
    ///
    /// # Arguments
    ///
    /// * `signal`: Signal to run handler for.
    ///
    /// * `params`: Execution parameters to use for handler.
    pub(crate) async fn invoke_trap_handler(
        &mut self,
        signal: TrapSignal,
        params: &ExecutionParameters,
    ) -> Result<ExecutionResult, error::Error> {
        // Per-signal self-recursion guard: don't re-enter a trap that is
        // already being handled. Different traps *can* fire from each
        // other's handlers (e.g. ERR inside EXIT, EXIT inside ERR).
        if self.call_stack().is_trap_signal_active(signal) {
            return Ok(ExecutionResult::success());
        }

        // Don't fire traps that have been explicitly suppressed (e.g. DEBUG
        // during programmable completion).
        if self.call_stack().is_trap_delivery_suppressed() {
            return Ok(ExecutionResult::success());
        }

        // In functions and subshells, some traps are only inherited when the
        // corresponding option is enabled.
        if (self.in_function() || self.is_subshell())
            && !self.is_trap_inherited_in_current_scope(signal)
        {
            return Ok(ExecutionResult::success());
        }

        let Some(handler) = self.traps.get_handler(signal).cloned() else {
            return Ok(ExecutionResult::success());
        };

        let mut params = params.clone();
        params.process_group_policy = ProcessGroupPolicy::SameProcessGroup;

        // The guard leaves the handler, restoring `$?`, once this finishes -- or is cancelled.
        self.enter_trap_handler(signal, Some(&handler))
            .run_string(&handler.command, &handler.source_info, &params)
            .await
    }

    /// Returns whether the given trap signal is inherited in the current
    /// function or subshell scope.
    fn is_trap_inherited_in_current_scope(&self, signal: TrapSignal) -> bool {
        match signal {
            TrapSignal::Err => self.options().shell_functions_inherit_err_trap,
            TrapSignal::Debug | TrapSignal::Return => {
                self.options()
                    .shell_functions_inherit_debug_and_return_traps
            }
            // JBash: functions have the EXIT and system signal handlers of their shell; a
            // subshell has only the ones it set itself.
            TrapSignal::Exit | TrapSignal::Signal(_) => !self.traps.is_inherited(signal),
        }
    }
}
