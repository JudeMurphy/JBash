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

    /// JBash: runs the handlers of the signals that have come, outside signal context. Returns the
    /// result of one that ends more than itself, such as with `exit`.
    ///
    /// # Arguments
    ///
    /// * `params` - Execution parameters to use for the handlers.
    #[cfg(target_os = "macos")]
    pub async fn run_signal_handlers(
        &mut self,
        params: &ExecutionParameters,
    ) -> Result<Option<ExecutionResult>, error::Error> {
        if self.traps.background.is_none() {
            if !self.owns_process() {
                return Ok(None);
            }
            if self.traps.changed {
                crate::sys::unix::pending::update(&mut self.traps)?;
            }
        }
        // As in Bash 3.2 a signal that comes while its own handler runs starts it again afterwards.
        // The third one has to wait for the next command: a handler may always send itself another.
        for _ in 0..2 {
            let new = match &self.traps.background {
                Some(background) => background.take(),
                None => crate::sys::unix::pending::take(),
            };
            let mut signals = new | std::mem::take(&mut self.traps.again);
            if signals == 0 {
                break;
            }
            while let Some(number) = crate::background::first(signals) {
                signals &= signals - 1;
                let signal = TrapSignal::try_from(number)?;
                if self.call_stack().is_trap_signal_active(signal) {
                    // That of PIPE itself writes where nobody reads.
                    if number != nix::libc::SIGPIPE {
                        self.traps.again |= 1 << number;
                    }
                    continue;
                }
                let ended = self.invoke_trap_handler(signal, params).await?;
                if !ended.is_normal_flow() {
                    self.set_last_exit_status(ended.exit_code.into());
                    return Ok(Some(ended));
                }
            }
        }
        Ok(None)
    }

    /// JBash: returns whether opening the file can take for ever and a signal needs the shell
    /// meanwhile. Then [`Self::open_fifo`] has to do it.
    ///
    /// # Arguments
    ///
    /// * `path` - The path to the file.
    #[cfg(target_os = "macos")]
    pub(crate) fn has_to_wait_for(&self, path: &std::path::Path) -> bool {
        use std::os::unix::fs::FileTypeExt as _;

        let is_fifo = |meta: std::fs::Metadata| meta.file_type().is_fifo();
        // Another thread opens it, for which a deleted folder of this one is out of reach.
        let elsewhere = self.is_lost() && crate::sys::unix::folder::thread_is_apart();
        // What is in `/dev/fd` is open already.
        crate::sys::unix::pending::wake_fd() >= 0
            && !path.starts_with("/dev")
            && !(elsewhere && path.is_relative())
            && std::fs::metadata(self.absolute_path(path)).is_ok_and(is_fifo)
    }

    /// JBash: opens a FIFO and handles signals until somebody opens its other side.
    ///
    /// # Arguments
    ///
    /// * `path` - The path to the FIFO.
    /// * `access` - Whether to read or to write.
    /// * `again` - Whether to go on after a handler, as redirections do in Bash 5.3.
    /// * `params` - Execution parameters to use for the handlers.
    ///
    /// # Errors
    /// Returns [`error::ErrorKind::EndedByHandler`] if a handler ends the command, such as with `exit`.
    #[cfg(target_os = "macos")]
    pub(crate) async fn open_fifo(
        &mut self,
        path: &std::path::Path,
        access: nix::fcntl::OFlag,
        again: bool,
        params: &ExecutionParameters,
    ) -> Result<std::io::Result<crate::openfiles::OpenFile>, error::Error> {
        use crate::sys::unix::{fifo, poll::Woken};
        use nix::{fcntl::OFlag, sys::stat::Mode};

        let path = self.absolute_path(path);
        loop {
            let path = path.clone();
            let open = move || nix::fcntl::open(&path, access | OFlag::O_CLOEXEC, Mode::empty());
            match fifo::call(open, None, self.watch_traps().as_ref()) {
                Err(failed) => return Ok(Err(failed)),
                Ok(Ok(file)) => return Ok(Ok(std::fs::File::from(file).into())),
                // The handler runs after the command, which has failed then.
                Ok(Err(Woken::Trapped)) if !again => {
                    return Ok(Err(nix::errno::Errno::EINTR.into()));
                }
                Ok(Err(Woken::Trapped)) => {
                    if let Some(ended) = self.run_signal_handlers(params).await? {
                        let (flow, code) = (ended.next_control_flow, ended.exit_code);
                        let ended = error::ErrorKind::EndedByHandler(flow, code);
                        return Err(error::Error::from(ended).into_unwinding());
                    }
                }
                // Whoever waits for the signal drops this future.
                Ok(Err(_)) => std::future::pending().await,
            }
        }
    }

    /// JBash: reads a file up to its end and handles signals meanwhile. Returns the result of a
    /// handler that ends the command instead.
    ///
    /// # Arguments
    ///
    /// * `file` - The file to read.
    /// * `params` - Execution parameters to use for the handlers.
    #[cfg(target_os = "macos")]
    pub(crate) async fn read_all(
        &mut self,
        file: &crate::openfiles::OpenFile,
        params: &ExecutionParameters,
    ) -> Result<Result<Vec<u8>, ExecutionResult>, error::Error> {
        use crate::sys::unix::poll::Input;
        use std::io::{ErrorKind, Read as _};

        let mut text = Vec::new();
        let Some(mut input) = Input::new(file.clone()) else {
            return Ok(Ok(text));
        };
        loop {
            input.traps = self.watch_traps();
            match input.read_to_end(&mut text) {
                Err(e) if e.kind() == Input::TRAPPED => {
                    if let Some(ended) = self.run_signal_handlers(params).await? {
                        return Ok(Err(ended));
                    }
                }
                // Whoever waits for the signal drops this future. What has come is no whole script.
                Err(e) if e.kind() == ErrorKind::TimedOut => std::future::pending().await,
                _ => return Ok(Ok(text)),
            }
        }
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

    /// JBash: returns whether this background job is just the pipeline, a simple command.
    pub(crate) fn is_whole_job(&self, pipeline: &brush_parser::ast::Pipeline) -> bool {
        self.last.as_ref().is_some_and(|last| last.is_all(pipeline))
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
            && (self
                .last
                .as_ref()
                .is_some_and(crate::background::Last::is_only)
                || !handles(TrapSignal::Err) && !handles(TrapSignal::Debug))
            && !self.traps.has_outer()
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

    /// JBash: runs the `RETURN` handler at the end of a function or of a file that `.` reads, whose
    /// local variables and arguments are still there. An `exit` or `break` in it counts. A `return`
    /// only ends the handler, where Bash would start it again for ever.
    pub(crate) async fn run_return_trap(
        &mut self,
        result: Result<ExecutionResult, error::Error>,
        params: &ExecutionParameters,
    ) -> Result<ExecutionResult, error::Error> {
        let mut result = result?;
        if result.is_exit() {
            return Ok(result);
        }
        if result.is_return_or_exit() {
            self.set_last_exit_status(self.traps.before_return);
        }
        let handler = self.invoke_trap_handler(TrapSignal::Return, params).await?;
        if handler.is_exit() {
            return Ok(handler);
        }
        if handler.is_break() || handler.is_continue() {
            result.next_control_flow = handler.next_control_flow;
        }
        Ok(result)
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

        let Some(mut handler) = self.traps.own_handler(signal).cloned() else {
            return Ok(ExecutionResult::success());
        };

        // JBash: as in Bash 5.3 `$LINENO` is the line of the command in the handlers that run for
        // one, and counts from 1 in the others.
        let line = matches!(signal, TrapSignal::Debug | TrapSignal::Err | TrapSignal::Return)
            .then(|| self.call_stack.current_frame()?.current_line())
            .flatten();
        handler.source_info.start = line.map(|line| {
            std::sync::Arc::new(crate::SourcePosition {
                byte_offset: 0,
                line,
                column: 1,
            })
        });

        let mut params = params.clone();
        params.process_group_policy = ProcessGroupPolicy::SameProcessGroup;
        // JBash: a handler that comes during the condition of an `if` is no part of it.
        params.suppress_errexit = params.errexit_off;
        // JBash: one that cleans up after Ctrl-C runs to its end.
        #[cfg(target_os = "macos")]
        {
            params.line = params.line.and_then(|_| crate::sys::unix::pending::line());
        }

        let last = self.last.as_ref().map(crate::background::Last::state);
        // The guard leaves the handler, restoring `$?`, once this finishes -- or is cancelled.
        let result = self
            .enter_trap_handler(signal, Some(&handler))
            .run_string(&handler.command, &handler.source_info, &params)
            .await;
        // The pipelines of the handler are not those of the job.
        if let (Some(last), Some(state)) = (&mut self.last, last) {
            last.go_on(state);
        }
        let result = result?;
        if result.is_return_or_exit() {
            self.traps.before_return = self.last_exit_status;
        }
        if result.is_exit() && !matches!(signal, TrapSignal::Signal(_)) {
            self.call_stack.stay_in_trap_handler(signal);
        }
        Ok(result)
    }
}
