use brush_core::{
    Error, ExecutionContext, ExecutionResult, ShellExtensions,
    builtins::Builtin,
    error,
    jobs::{Job, JobState},
};
use std::io::Write as _;

/// List the jobs of the shell.
#[derive(winnow_args::Args)]
#[arg(disable_help_short, disable_version_flag, disable_help_subcommand)]
pub struct Jobs {
    /// Also show the numbers of the processes.
    #[arg(short = 'l')]
    long: bool,
    /// Show only jobs that have changed since the last message about them.
    #[arg(short = 'n')]
    changed: bool,
    /// Show only the numbers of the processes.
    #[arg(short = 'p')]
    pids: bool,
    /// Show only jobs that run.
    #[arg(short = 'r')]
    running: bool,
    /// Show only jobs that are stopped.
    #[arg(short = 's')]
    stopped: bool,
    /// The jobs to show, all of them by default.
    #[arg(positional)]
    jobs: Vec<String>,
}

brush_winnow_args_adapter::impl_parse_args!(Jobs);

impl<SE: ShellExtensions> Builtin<SE> for Jobs {
    type Error = Error;

    async fn execute(self, ctx: ExecutionContext<'_, SE>) -> Result<ExecutionResult, Error> {
        if self.changed {
            return error::unimp("jobs -n");
        }
        let (mut stdout, mut stderr) = (ctx.stdout(), ctx.stderr());
        if self.jobs.is_empty() {
            for job in &ctx.shell.jobs().jobs {
                if (!self.running || matches!(job.state, JobState::Running))
                    && (!self.stopped || matches!(job.state, JobState::Stopped))
                {
                    self.show(job, &mut stdout)?;
                }
            }
            return Ok(ExecutionResult::success());
        }
        let mut result = ExecutionResult::success();
        for name in &self.jobs {
            // As in Bash a job that is named is shown in any state. Its number can go without the sign.
            let spec = format!("%{}", name.strip_prefix('%').unwrap_or(name));
            if let Some(job) = ctx.shell.jobs_mut().resolve_job_spec(&spec) {
                self.show(job, &mut stdout)?;
            } else {
                writeln!(stderr, "jobs: {name}: no such job")?;
                result = ExecutionResult::general_error();
            }
        }
        Ok(result)
    }
}

impl Jobs {
    fn show(&self, job: &Job, out: &mut impl std::io::Write) -> Result<(), Error> {
        let pid = job.representative_pid();
        match (pid, job.to_string().split_once(' ')) {
            (Some(pid), _) if self.pids => writeln!(out, "{pid}")?,
            (None, _) if self.pids => (),
            // `[1]+  Running` has two spaces. The number goes between them.
            (Some(pid), Some((id, rest))) if self.long => writeln!(out, "{id} {pid}{rest}")?,
            _ => writeln!(out, "{job}")?,
        }
        Ok(())
    }
}
