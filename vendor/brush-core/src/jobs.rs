//! Job management

use std::borrow::Cow;
use std::collections::VecDeque;
use std::fmt::Display;

use futures::FutureExt;

use crate::ExecutionResult;
use crate::error;
use crate::processes;
use crate::sys;
use crate::tasks;
use crate::trace_categories;
use crate::traps;

pub(crate) type JobResult = (Job, Result<ExecutionResult, error::Error>);

/// Manages the jobs that are currently managed by the shell.
#[derive(Default)]
pub struct JobManager {
    /// The jobs that are currently managed by the shell.
    pub jobs: Vec<Job>,
    // JBash: $! outlives wait and changes only on a background launch.
    pub(crate) last_background_pid: Option<i32>,
    // JBash: what ended jobs returned, for a `wait` that names them later.
    ended: Vec<(sys::process::ProcessId, u8)>,
}

/// Represents a task that is part of a job.
pub enum JobTask {
    /// An external process.
    External(processes::ChildProcess),
    /// An internal asynchronous task.
    Internal(tasks::TaskHandle<Result<ExecutionResult, error::Error>>),
}

/// Represents the result of waiting on a job task.
pub enum JobTaskWaitResult {
    /// The task has completed.
    Completed(ExecutionResult),
    /// The task was stopped.
    Stopped,
}

impl JobTask {
    /// Returns whether the task is an external process.
    pub const fn is_external(&self) -> bool {
        matches!(self, Self::External(_))
    }

    /// JBash: returns a task that has ended.
    pub(crate) fn ended(result: Result<ExecutionResult, error::Error>) -> Self {
        Self::Internal(tasks::TaskHandle::from_future(std::future::ready(Ok(
            result,
        ))))
    }

    fn pid(&self) -> Option<sys::process::ProcessId> {
        match self {
            Self::External(process) => process.pid(),
            Self::Internal(_) => None,
        }
    }

    /// Waits for the task to complete. Returns the result of the wait.
    pub async fn wait(&mut self) -> Result<JobTaskWaitResult, error::Error> {
        match self {
            Self::External(process) => {
                let wait_result = process.wait().await?;
                match wait_result {
                    processes::ProcessWaitResult::Completed(result) => {
                        Ok(JobTaskWaitResult::Completed(result))
                    }
                    processes::ProcessWaitResult::Stopped => Ok(JobTaskWaitResult::Stopped),
                }
            }
            Self::Internal(handle) => Ok(JobTaskWaitResult::Completed(handle.await??)),
        }
    }

    /// Polls the task for completion. Returns `Some(result)` if the task has completed,
    /// or `None` if it is still running. The result is the execution result of the task.
    /// Behaves in a best-effort manner; if an internal error occurs during polling,
    /// it will return `None`.
    fn poll(&mut self) -> Option<Result<ExecutionResult, error::Error>> {
        match self {
            Self::External(process) => process.poll(),
            Self::Internal(handle) => {
                let checkable_handle = handle;
                checkable_handle.now_or_never().and_then(|r| r.ok())
            }
        }
    }
}

impl JobManager {
    /// Returns a new job manager.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a job to the job manager and marks it as the current job;
    /// returns an immutable reference to the job.
    ///
    /// # Arguments
    ///
    /// * `job` - The job to add.
    #[allow(
        clippy::missing_panics_doc,
        reason = "push() guarantees the vector length is >= 1"
    )]
    pub fn add_as_current(&mut self, mut job: Job) -> &Job {
        self.jobs.retain(|job| !job.inherited);
        for j in &mut self.jobs {
            j.annotation = match j.annotation {
                JobAnnotation::Current => JobAnnotation::Previous,
                _ => JobAnnotation::None,
            };
        }

        let id = self.jobs.last().map_or(1, |j| j.id + 1);
        job.id = id;
        job.annotation = JobAnnotation::Current;
        self.jobs.push(job);

        #[allow(clippy::unwrap_used, reason = "we just pushed an element")]
        self.jobs.last().unwrap()
    }

    /// JBash: returns the jobs a subshell starts with.
    pub(crate) fn for_subshell(&self) -> Self {
        // Like Bash 3.2, only what still runs: `while [ -n "$(jobs)" ]` must end.
        let running = |job: &&Job| !matches!(job.state, JobState::Done);
        let jobs = self.jobs.iter().filter(running).map(|job| Job {
            tasks: VecDeque::new(),
            annotation: job.annotation.clone(),
            id: job.id,
            command_line: job.command_line.clone(),
            state: job.state.clone(),
            pid: job.pid,
            parts: job.parts.clone(),
            pipefail: false,
            status: 0,
            reported: false,
            inherited: true,
        });
        Self {
            jobs: jobs.collect(),
            last_background_pid: self.last_background_pid,
            ended: vec![],
        }
    }

    /// JBash: forgets the jobs that a `wait` has reported, but not what they returned.
    pub fn remove_ended(&mut self) {
        let ended = &mut self.ended;
        self.jobs.retain(|job| {
            let done = matches!(job.state, JobState::Done) && job.reported;
            if done {
                ended.extend(job.pids().map(|pid| (pid, job.status)));
            }
            !done
        });
    }

    /// JBash: forgets a job, which goes on without the shell. As in Bash a `wait` for `$!` is over
    /// at once if it's named, with status 0 while it runs.
    ///
    /// # Arguments
    ///
    /// * `id` - The number of the job.
    /// * `named` - Whether it was named, and not one of all.
    pub fn disown(&mut self, id: usize, named: bool) {
        let Some(at) = self.jobs.iter().position(|job| job.id == id) else {
            return;
        };
        let mut job = self.jobs.remove(at);
        let done = job.poll_done().is_ok() && matches!(job.state, JobState::Done);
        let status = if done { job.status } else { 0 };
        let last = self.last_background_pid;
        let known = job
            .pids()
            .filter(|pid| done || named && Some(*pid) == last);
        self.ended.extend(known.map(|pid| (pid, status)));
        if job.is_current() {
            let next = self.jobs.iter().position(Job::is_prev);
            if let Some(next) = next.or_else(|| self.jobs.len().checked_sub(1)) {
                self.jobs[next].annotation = JobAnnotation::Current;
            }
        }
        if !self.jobs.iter().any(Job::is_prev)
            && let Some(next) = self.jobs.iter_mut().rfind(|job| !job.is_current())
        {
            next.annotation = JobAnnotation::Previous;
        }
    }

    /// JBash: returns the exit status of a job that has ended.
    ///
    /// # Arguments
    ///
    /// * `pid` - The job's process ID.
    pub fn ended_status(&self, pid: sys::process::ProcessId) -> Option<u8> {
        self.ended
            .iter()
            .rev()
            .find(|(other, _)| *other == pid)
            .map(|(_, status)| *status)
    }

    /// Returns the current job, if there is one.
    pub fn current_job(&self) -> Option<&Job> {
        self.jobs
            .iter()
            .find(|j| matches!(j.annotation, JobAnnotation::Current))
    }

    /// Returns a mutable reference to the current job, if there is one.
    pub fn current_job_mut(&mut self) -> Option<&mut Job> {
        self.jobs
            .iter_mut()
            .find(|j| matches!(j.annotation, JobAnnotation::Current))
    }

    /// Returns the previous job, if there is one.
    pub fn prev_job(&self) -> Option<&Job> {
        self.jobs
            .iter()
            .find(|j| matches!(j.annotation, JobAnnotation::Previous))
    }

    /// Returns a mutable reference to the previous job, if there is one.
    pub fn prev_job_mut(&mut self) -> Option<&mut Job> {
        self.jobs
            .iter_mut()
            .find(|j| matches!(j.annotation, JobAnnotation::Previous))
    }

    /// Tries to resolve the given job specification to a job.
    ///
    /// # Arguments
    ///
    /// * `job_spec` - The job specification to resolve.
    pub fn resolve_job_spec(&mut self, job_spec: &str) -> Option<&mut Job> {
        let remainder = job_spec.strip_prefix('%')?;

        match remainder {
            "" | "%" | "+" => self.current_job_mut(),
            "-" => self.prev_job_mut(),
            s if s.chars().all(char::is_numeric) => {
                let id = s.parse::<usize>().ok()?;
                self.jobs.iter_mut().find(|j| j.id == id)
            }
            // JBash: the start of a command, or with `?` a part of it. Two jobs may not fit.
            text => {
                let fits = |job: &Job| match text.strip_prefix('?') {
                    Some(part) => job.command_line.contains(part),
                    None => job.command_line.starts_with(text),
                };
                let mut found = self.jobs.iter_mut().filter(|job| fits(job));
                let job = found.next()?;
                found.next().is_none().then_some(job)
            }
        }
    }

    /// Waits for all managed jobs to complete.
    pub async fn wait_all(&mut self) -> Result<Vec<Job>, error::Error> {
        self.jobs.retain(|job| !job.inherited);
        for job in &mut self.jobs {
            // The caller wants the jobs, not their statuses: `wait` with no operands returns 0
            // whatever they were.
            let _ = job.wait().await?;
        }

        self.ended.clear();
        Ok(self.sweep_completed_jobs())
    }

    /// JBash: notes which jobs have ended. They stay in the list for `wait -n`.
    pub(crate) fn refresh(&mut self) {
        for job in self.jobs.iter_mut().filter(|job| !job.inherited) {
            let _ = job.poll_done();
        }
    }

    /// Polls all managed jobs for completion.
    pub fn poll(&mut self) -> Result<Vec<JobResult>, error::Error> {
        self.jobs.retain(|job| !job.inherited);
        let mut results = Vec::with_capacity(self.jobs.len());

        let mut i = 0;
        while i != self.jobs.len() {
            if let Some(result) = self.jobs[i].poll_done()? {
                let job = self.jobs.remove(i);
                self.ended.extend(job.pids().map(|pid| (pid, job.status)));
                results.push((job, result));
            } else if matches!(self.jobs[i].state, JobState::Done) {
                // TODO(jobs): This is a workaround to remove jobs that are done but for which we
                // don't know what happened.
                let job = self.jobs.remove(i);
                self.ended.extend(job.pids().map(|pid| (pid, job.status)));
                let result = ExecutionResult::new(job.status);
                results.push((job, Ok(result)));
            } else {
                i += 1;
            }
        }

        Ok(results)
    }

    fn sweep_completed_jobs(&mut self) -> Vec<Job> {
        let mut completed_jobs = vec![];

        let mut i = 0;
        while i != self.jobs.len() {
            if self.jobs[i].tasks.is_empty() {
                completed_jobs.push(self.jobs.remove(i));
            } else {
                i += 1;
            }
        }

        completed_jobs
    }
}

/// Represents the current execution state of a job.
#[derive(Clone)]
pub enum JobState {
    /// Unknown state.
    Unknown,
    /// The job is running.
    Running,
    /// The job is stopped.
    Stopped,
    /// The job has completed.
    Done,
}

impl Display for JobState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unknown => write!(f, "Unknown"),
            Self::Running => write!(f, "Running"),
            Self::Stopped => write!(f, "Stopped"),
            Self::Done => write!(f, "Done"),
        }
    }
}

/// Represents an annotation for a job.
#[derive(Clone)]
pub enum JobAnnotation {
    /// No annotation.
    None,
    /// The job is the current job.
    Current,
    /// The job is the previous job.
    Previous,
}

impl Display for JobAnnotation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::None => write!(f, ""),
            Self::Current => write!(f, "+"),
            Self::Previous => write!(f, "-"),
        }
    }
}

/// Encapsulates a set of processes managed by the shell as a single unit.
pub struct Job {
    /// The tasks that make up the job.
    tasks: VecDeque<JobTask>,

    /// The annotation of the job (e.g., current, previous).
    annotation: JobAnnotation,

    /// The shell-internal ID of the job.
    pub id: usize,

    /// The command line of the job.
    pub command_line: String,

    /// The current operational state of the job.
    pub state: JobState,

    // JBash: the number `$!` gives, also after the job has ended, and what it returned.
    pid: Option<sys::process::ProcessId>,
    /// JBash: the numbers of all parts of a pipeline that are processes.
    parts: Vec<sys::process::ProcessId>,
    /// JBash: whether the status is that of the last part that failed.
    pipefail: bool,
    status: u8,
    reported: bool,
    /// JBash: a job of the shell this one is a subshell of. It is listed, as in `$(jobs -p)`,
    /// but only its own shell can wait for it.
    pub inherited: bool,
}

impl Display for Job {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let state = match self.state {
            JobState::Done if self.status != 0 => format!("Exit {}", self.status),
            _ => self.state.to_string(),
        };
        let end = match self.state {
            JobState::Running => " &",
            _ => "",
        };
        write!(
            f,
            "[{}]{:1}  {state:<27}{}{end}",
            self.id,
            self.annotation.to_string(),
            self.command_line
        )
    }
}

impl Job {
    /// Returns a new job object.
    ///
    /// # Arguments
    ///
    /// * `children` - The job's known child processes.
    /// * `command_line` - The command line of the job.
    /// * `state` - The current operational state of the job.
    pub(crate) fn new<I>(tasks: I, command_line: String, state: JobState) -> Self
    where
        I: IntoIterator<Item = JobTask>,
    {
        let mut job = Self {
            id: 0,
            tasks: tasks.into_iter().collect(),
            annotation: JobAnnotation::None,
            command_line,
            state,
            pid: None,
            parts: Vec::new(),
            pipefail: false,
            status: 0,
            reported: false,
            inherited: false,
        };
        job.pid = job.tasks.back().and_then(JobTask::pid);
        job.parts = job.tasks.iter().filter_map(JobTask::pid).collect();
        job
    }

    /// JBash: as in Bash, `pipefail` counts as it is when the job starts.
    pub(crate) const fn with_pipefail(mut self, pipefail: bool) -> Self {
        self.pipefail = pipefail;
        self
    }

    /// JBash: gives a job without a process of its own the number `$!` gives.
    pub(crate) fn or_pid(mut self, pid: impl FnOnce() -> sys::process::ProcessId) -> Self {
        self.pid = self.pid.or_else(|| Some(pid()));
        self
    }

    /// Returns a pid-style string for the job.
    pub fn to_pid_style_string(&self) -> String {
        let display_pid = self
            .last_pid()
            .map_or(Cow::Borrowed("<pid unknown>"), |pid| {
                Cow::Owned(pid.to_string())
            });
        std::format!("[{}]{}\t{}", self.id, self.annotation, display_pid)
    }

    /// Returns the annotation of the job.
    pub fn annotation(&self) -> JobAnnotation {
        self.annotation.clone()
    }

    /// Returns the command name of the job.
    pub fn command_name(&self) -> &str {
        self.command_line
            .split_ascii_whitespace()
            .next()
            .unwrap_or_default()
    }

    /// Returns whether the job is the current job.
    pub const fn is_current(&self) -> bool {
        matches!(self.annotation, JobAnnotation::Current)
    }

    /// Returns whether the job is the previous job.
    pub const fn is_prev(&self) -> bool {
        matches!(self.annotation, JobAnnotation::Previous)
    }

    /// Polls whether the job has completed.
    pub fn poll_done(
        &mut self,
    ) -> Result<Option<Result<ExecutionResult, error::Error>>, error::Error> {
        let mut result: Option<Result<ExecutionResult, error::Error>> = None;

        tracing::debug!(target: trace_categories::JOBS, "Polling job {} for completion...", self.id);

        while !self.tasks.is_empty() {
            let task = &mut self.tasks[0];
            match task.poll() {
                Some(r) => {
                    self.tasks.remove(0);
                    self.count(match &r {
                        Ok(result) => result.exit_code.into(),
                        Err(error) => crate::ExecutionExitCode::from(error).into(),
                    });
                    result = Some(r);
                }
                None => {
                    return Ok(None);
                }
            }
        }

        tracing::debug!(target: trace_categories::JOBS, "Job {} has completed.", self.id);

        self.state = JobState::Done;

        Ok(result)
    }

    /// JBash: takes the status of the next part of a pipeline. That of the last one counts.
    const fn count(&mut self, status: u8) {
        if status != 0 || !self.pipefail {
            self.status = status;
        }
    }

    /// Waits for the job to complete.
    pub async fn wait(&mut self) -> Result<ExecutionResult, error::Error> {
        while let Some(task) = self.tasks.front_mut() {
            match task.wait().await? {
                JobTaskWaitResult::Completed(result) => {
                    self.tasks.pop_front();
                    self.count(result.exit_code.into());
                }
                JobTaskWaitResult::Stopped => {
                    self.state = JobState::Stopped;
                    return Ok(ExecutionResult::stopped());
                }
            }
        }

        self.state = JobState::Done;
        self.reported = true;

        Ok(ExecutionResult::new(self.status))
    }

    /// Moves the job to execute in the background.
    pub fn move_to_background(&mut self) -> Result<(), error::Error> {
        self.continue_job()
    }

    /// Moves the job to execute in the foreground.
    pub fn move_to_foreground(&mut self) -> Result<(), error::Error> {
        // The job gets the terminal before it's continued, so that it doesn't find itself in the
        // background and stop again on reading from the terminal. (Without a terminal, as in a
        // script that enables job control, there's none to give it, and it's continued anyway.)
        if let Some(pgid) = self.own_process_group()
            && let Err(err) = sys::terminal::move_to_foreground(pgid)
        {
            tracing::debug!(target: trace_categories::JOBS, "not giving job {} the terminal: {err}", self.id);
        }

        self.continue_job()
    }

    /// Continues the job, and records it running.
    fn continue_job(&mut self) -> Result<(), error::Error> {
        if matches!(self.state, JobState::Stopped) {
            self.continue_processes()?;
            self.state = JobState::Running;
        } else {
            // As bash does for `fg`, continue it anyway: it may have been stopped without the
            // shell noticing yet (e.g., by reading from the terminal in the background).
            let _ = self.continue_processes();
        }

        Ok(())
    }

    /// Continues the job's stopped processes: all of its process group, if it has one.
    fn continue_processes(&self) -> Result<(), error::Error> {
        if let Some(pgid) = self.own_process_group() {
            sys::signal::continue_process_group(pgid)
        } else {
            self.for_each_process(sys::signal::continue_process)
        }
    }

    /// Checks whether the job can be signaled.
    pub fn check_signalable(&self) -> Result<(), error::Error> {
        if let Some(result) = self
            .pid
            .and_then(|pid| crate::background::signal(pid, None))
        {
            result
        } else if let Some(pgid) = self.own_process_group() {
            sys::signal::check_process_group_signalable(pgid)
        } else {
            self.for_each_process(sys::signal::check_signalable)
        }
    }

    /// JBash: does something with each process that still runs. The number of one that has ended may
    /// belong to a stranger by now. `$( )` in a process of its own is no parent, but in the same group.
    fn for_each_process(
        &self,
        act: impl Fn(sys::process::ProcessId) -> Result<(), error::Error>,
    ) -> Result<(), error::Error> {
        let mut result = Err(error::ErrorKind::FailedToSendSignal.into());
        for pid in self.parts.iter().copied() {
            if sys::signal::is_child(pid) || (self.inherited && sys::signal::in_own_group(pid)) {
                result = act(pid).or(result);
            }
        }
        result
    }

    /// Kills the job: sends the signal to all of its process group, if it has one. A job sent
    /// SIGTERM or SIGHUP is also continued, so that it acts on it if it's stopped.
    ///
    /// # Arguments
    ///
    /// * `signal` - The signal to send to the job.
    pub fn kill(&mut self, signal: traps::TrapSignal) -> Result<(), error::Error> {
        if let Some(result) = self
            .pid
            .and_then(|pid| crate::background::signal(pid, Some(signal)))
        {
            return result;
        }
        if let Some(pgid) = self.own_process_group() {
            sys::signal::kill_process_group(pgid, signal)?;
        } else {
            self.for_each_process(|pid| sys::signal::kill_process(pid, signal))?;
        }

        // As bash does, continue a stopped job sent SIGTERM or SIGHUP, so that it acts on it;
        // and one not known to be stopped, which may have stopped without the shell's noticing.
        if sys::signal::continue_stopped_on(signal) {
            self.continue_job()?;
        }

        Ok(())
    }

    /// Tries to retrieve a "representative" pid for the job. JBash: as in Bash that is the one of the
    /// first program in a pipeline.
    pub fn representative_pid(&self) -> Option<sys::process::ProcessId> {
        self.parts.first().copied().or(self.pid)
    }

    /// JBash: returns the number that `$!` gives, that of the last program in a pipeline.
    pub const fn last_pid(&self) -> Option<sys::process::ProcessId> {
        self.pid
    }

    /// JBash: returns the numbers by which `wait` knows the job.
    pub fn pids(&self) -> impl Iterator<Item = sys::process::ProcessId> {
        let own = self.pid.filter(|pid| !self.parts.contains(pid));
        self.parts.iter().copied().chain(own)
    }

    /// Tries to retrieve the process group ID (PGID) of the job: that of its own process group,
    /// if it has one, or else its representative pid.
    pub fn process_group_id(&self) -> Option<sys::process::ProcessId> {
        self.own_process_group()
            .or_else(|| self.representative_pid())
    }

    /// Returns the job's own process group, if it has one: under job control, its processes
    /// run in a group of their own, which needn't be led by the first of them.
    fn own_process_group(&self) -> Option<sys::process::ProcessId> {
        self.tasks.iter().find_map(|task| match task {
            JobTask::External(child) => child.pgid(),
            JobTask::Internal(_) => None,
        })
    }
}
