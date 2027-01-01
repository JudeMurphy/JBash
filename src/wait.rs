use brush_core::{
    Error, ExecutionContext, ExecutionResult,
    builtins::Builtin,
    env::{self, EnvironmentLookup, EnvironmentScope},
    jobs::{JobManager, JobState},
    traps::Watch,
};
use std::{io::Write, time::Duration};

/// Wait for jobs or process IDs.
#[derive(winnow_args::Args)]
#[arg(disable_help_short, disable_version_flag, disable_help_subcommand)]
pub struct Wait {
    /// Return the status of the next job to complete.
    #[arg(short = 'n')]
    next: bool,
    /// Wait until a job has ended, not only changed. It always does.
    #[arg(short = 'f')]
    _ended: bool,
    /// Assign the completed process ID to a shell variable.
    #[arg(short = 'p')]
    variable: Option<String>,
    /// Process IDs or job specifications.
    #[arg(positional)]
    ids: Vec<String>,
}

brush_winnow_args_adapter::impl_parse_args!(Wait);

impl Builtin<brush_core::extensions::DefaultShellExtensions> for Wait {
    type Error = Error;
    async fn execute(self, ctx: ExecutionContext<'_>) -> Result<ExecutionResult, Error> {
        let mut stderr = ctx.stderr();
        let shell = ctx.shell;
        if let Some(name) = &self.variable {
            if !env::valid_variable_name(name) {
                writeln!(stderr, "wait: {name}: invalid identifier")?;
                return Ok(ExecutionResult::general_error());
            }
            shell.env_mut().unset(name)?;
        }
        let watch = shell.watch_traps();
        let ended = tokio::select! {
            biased;
            ended = self.ended(shell.jobs_mut(), &mut stderr) => ended,
            signal = trapped(watch.as_ref()) => Ok((ExecutionResult::new(128 + signal), None)),
        };
        shell.jobs_mut().remove_ended();
        let (mut status, pid) = ended?;
        // The signal may have come just before the end of the job.
        if let Some(signal) = watch.and_then(|watch| watch.signal()) {
            status = ExecutionResult::new(128_u8.saturating_add(signal.try_into().unwrap_or(0)));
        }
        if let (Some(name), Some(pid)) = (self.variable, pid) {
            shell.env_mut().update_or_add(
                name,
                pid.to_string().into(),
                |_| Ok(()),
                EnvironmentLookup::Anywhere,
                EnvironmentScope::Global,
            )?;
        }
        Ok(status)
    }
}

/// Waits for a signal that has a handler, and returns its number.
async fn trapped(watch: Option<&Watch>) -> u8 {
    let Some(watch) = watch else {
        return std::future::pending().await;
    };
    loop {
        if let Some(signal) = watch.signal().and_then(|signal| signal.try_into().ok()) {
            return signal;
        }
        // shortcut: looks every 10 ms, only while a handler is set. A signal handler can't wake
        // a task; give it a pipe to write to if this ever shows in a profile.
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

impl Wait {
    /// Waits, and returns the status and the process ID of the job it belongs to.
    async fn ended(
        &self,
        jobs: &mut JobManager,
        stderr: &mut impl Write,
    ) -> Result<(ExecutionResult, Option<i32>), Error> {
        if !self.next && self.ids.is_empty() {
            jobs.wait_all().await?;
            return Ok((ExecutionResult::success(), None));
        }
        let mut status = ExecutionResult::new(127);
        let mut selected = vec![];
        let mut pid = None;
        for id in &self.ids {
            let number = id.parse::<i32>().ok();
            let job = match number {
                Some(n) => jobs.jobs.iter_mut().find(|j| j.pids().any(|pid| pid == n)),
                None => jobs.resolve_job_spec(id),
            }
            .filter(|j| !j.inherited);
            if let Some(job) = job {
                if self.next {
                    selected.push(job.id);
                } else {
                    pid = number.or(job.last_pid());
                    status = job.wait().await?.exit_code.into();
                }
                continue;
            }
            pid = None;
            status = ExecutionResult::new(127);
            if let Some(ended) = number.and_then(|n| jobs.ended_status(n)) {
                if !self.next {
                    pid = number;
                    status = ExecutionResult::new(ended);
                }
            } else if number.is_some() {
                writeln!(stderr, "wait: pid {id} is not a child of this shell")?;
            } else if id.starts_with('%') {
                writeln!(stderr, "wait: {id}: no such job")?;
            } else {
                writeln!(stderr, "wait: `{id}\': not a pid or valid job spec")?;
                status = ExecutionResult::general_error();
            }
        }
        if self.next {
            let pending: Vec<_> = jobs
                .jobs
                .iter_mut()
                .filter(|j| {
                    matches!(j.state, JobState::Running | JobState::Done)
                        && !j.inherited
                        && (self.ids.is_empty() || selected.contains(&j.id))
                })
                .map(|j| {
                    Box::pin(async move {
                        let pid = j.last_pid();
                        (pid, j.wait().await)
                    })
                })
                .collect();
            if !pending.is_empty() {
                let ((id, result), _, _) = futures::future::select_all(pending).await;
                pid = id;
                status = result?.exit_code.into();
            }
        }
        Ok((status, pid))
    }
}
