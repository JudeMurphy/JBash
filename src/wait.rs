use brush_core::{
    Error, ExecutionContext, ExecutionResult,
    builtins::Builtin,
    env::{self, EnvironmentLookup, EnvironmentScope},
    jobs::JobState,
};
use std::io::Write;

/// Wait for jobs or process IDs.
#[derive(winnow_args::Args)]
#[arg(disable_help_short, disable_version_flag, disable_help_subcommand)]
pub struct Wait {
    /// Return the status of the next job to complete.
    #[arg(short = 'n')]
    next: bool,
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
        if !self.next && self.ids.is_empty() {
            shell.jobs_mut().wait_all().await?;
            return Ok(ExecutionResult::success());
        }
        let jobs = shell.jobs_mut();
        let mut status = ExecutionResult::new(127);
        let mut selected = vec![];
        let mut pid = None;
        for id in &self.ids {
            let job = if id.starts_with('%') {
                jobs.resolve_job_spec(id)
            } else if let Ok(n) = id.parse::<i32>() {
                jobs.jobs
                    .iter_mut()
                    .find(|j| j.representative_pid() == Some(n))
            } else {
                None
            };
            if let Some(job) = job {
                if self.next {
                    selected.push(job.id);
                } else {
                    pid = job.representative_pid();
                    status = job.wait().await?.exit_code.into();
                }
            } else {
                writeln!(stderr, "wait: {id}: no such child")?;
                status = ExecutionResult::new(127);
                pid = None;
            }
        }
        if self.next {
            let pending: Vec<_> = jobs
                .jobs
                .iter_mut()
                .filter(|j| {
                    matches!(j.state, JobState::Running)
                        && (self.ids.is_empty() || selected.contains(&j.id))
                })
                .map(|j| {
                    Box::pin(async move {
                        let pid = j.representative_pid();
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
        jobs.jobs.retain(|j| !matches!(j.state, JobState::Done));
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
