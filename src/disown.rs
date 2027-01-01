use brush_core::{
    Error, ExecutionContext, ExecutionResult, ShellExtensions, builtins::Builtin, jobs::JobState,
};
use std::io::Write as _;

/// Remove jobs from the list of the shell.
#[derive(winnow_args::Args)]
#[arg(disable_help_short, disable_version_flag, disable_help_subcommand)]
pub struct Disown {
    /// Take all jobs if none is named.
    #[arg(short = 'a')]
    all: bool,
    /// Keep the jobs in the list. JBash sends no job a HUP when it ends, so nothing else changes.
    #[arg(short = 'h')]
    keep: bool,
    /// Take only jobs that run.
    #[arg(short = 'r')]
    running: bool,
    /// The jobs, or the numbers of their processes.
    #[arg(positional)]
    jobs: Vec<String>,
}

brush_winnow_args_adapter::impl_parse_args!(Disown);

impl<SE: ShellExtensions> Builtin<SE> for Disown {
    type Error = Error;

    async fn execute(self, ctx: ExecutionContext<'_, SE>) -> Result<ExecutionResult, Error> {
        let mut stderr = ctx.stderr();
        let mut result = ExecutionResult::success();
        let jobs = ctx.shell.jobs_mut();
        let mut found = vec![];
        if self.jobs.is_empty() && (self.all || self.running) {
            let own = jobs.jobs.iter().filter(|job| !job.inherited);
            let own = own.filter(|job| !self.running || matches!(job.state, JobState::Running));
            found.extend(own.map(|job| job.id));
        } else if self.jobs.is_empty() {
            match jobs.current_job().filter(|job| !job.inherited) {
                Some(job) => found.push(job.id),
                None => {
                    writeln!(stderr, "disown: current: no such job")?;
                    result = ExecutionResult::general_error();
                }
            }
        }
        for name in &self.jobs {
            let job = if let Ok(pid) = name.parse::<i32>() {
                jobs.jobs
                    .iter()
                    .find(|job| job.pids().any(|own| own == pid))
            } else {
                let spec = name.strip_prefix('%').unwrap_or_else(|| {
                    let warning = "job specification requires leading `%'";
                    let _ = writeln!(stderr, "disown: warning: {name}: {warning}");
                    name
                });
                jobs.resolve_job_spec(&format!("%{spec}")).map(|job| &*job)
            };
            match job.filter(|job| !job.inherited).map(|job| job.id) {
                Some(id) => found.push(id),
                None if name
                    .parse()
                    .is_ok_and(|pid| jobs.ended_status(pid).is_some()) => {}
                None => {
                    writeln!(stderr, "disown: {name}: no such job")?;
                    result = ExecutionResult::general_error();
                }
            }
        }
        let named = !self.jobs.is_empty() || !self.all && !self.running;
        if !self.keep {
            for id in found {
                jobs.disown(id, named);
            }
        }
        Ok(result)
    }
}
