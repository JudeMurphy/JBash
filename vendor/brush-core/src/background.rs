//! JBash: shell code in the background, such as `( … ) &`. It runs as a task of this process,
//! so it has no process ID. It gets a number that no process can have instead, under which
//! `wait` and `kill` find it.

use std::io::Write as _;
use std::sync::{
    Arc, Mutex, PoisonError,
    atomic::{AtomicBool, AtomicI32, AtomicU32, Ordering::Relaxed},
};

use brush_parser::ast;
use futures::task::AtomicWaker;

#[cfg(target_os = "macos")]
pub use crate::sys::unix::fork::{with_processes, with_shell_stack};
use crate::{error, sys::process::ProcessId, traps::TrapSignal};

/// Above every process ID: Darwin ends at 99,999 and Linux at 4,194,304.
const FIRST: ProcessId = 5_000_000;

static RUNNING: Mutex<Vec<Arc<Background>>> = Mutex::new(Vec::new());
/// Woken when code ends, or needs the shell no longer.
static LEFT: AtomicWaker = AtomicWaker::new();

/// Shell code that runs in the background.
pub(crate) struct Background {
    pub(crate) pid: ProcessId,
    /// The signal that ends it, or 0.
    end: AtomicI32,
    caught: AtomicU32,
    ignored: AtomicU32,
    pending: AtomicU32,
    waker: AtomicWaker,
    /// What it runs, for a message.
    command: String,
    /// Whether it only waits for a program and does nothing after that.
    done: AtomicBool,
}

/// Forgets the number when the code ends.
pub(crate) struct Running(pub(crate) Arc<Background>);

impl Drop for Running {
    fn drop(&mut self) {
        running().retain(|other| !Arc::ptr_eq(other, &self.0));
        LEFT.wake();
    }
}

/// Finds the last program of shell code in the background. Once that has started, the shell
/// can end without it, as with `cd dir && server &`.
pub(crate) struct Last {
    /// `None` in a job that is a process of its own.
    background: Option<Arc<Background>>,
    /// The pipelines after which nothing is left to do, by address, and how many functions deep
    /// they are.
    pipelines: Vec<usize>,
    depth: usize,
    /// Whether one of them runs now.
    now: bool,
    /// Whether that is a single command, whose status is that of the job.
    single: bool,
    /// The simple command that is all of the job, if it is one, and whether it is in `( )`.
    only: Option<(usize, bool)>,
}

impl Last {
    pub(crate) fn new(
        background: Option<&Arc<Background>>,
        list: &ast::AndOrList,
        depth: usize,
    ) -> Self {
        let mut pipelines = vec![];
        last_pipelines(list, true, &mut pipelines);
        Self {
            background: background.cloned(),
            pipelines,
            depth,
            now: false,
            single: false,
            only: only_command(list),
        }
    }

    /// Returns whether the pipeline is all of the job. As in Bash no `ERR` handler runs for it.
    pub(crate) fn is_all(&self, pipeline: &ast::Pipeline) -> bool {
        self.only == Some((address(pipeline), false))
    }

    /// Returns whether the program that starts next is all of the job, whatever handlers there are.
    pub(crate) const fn is_only(&self) -> bool {
        self.only.is_some()
    }

    /// What a handler changes while it runs, to be given back to [`Self::go_on`].
    pub(crate) const fn state(&self) -> (bool, bool) {
        (self.now, self.single)
    }

    pub(crate) const fn go_on(&mut self, (now, single): (bool, bool)) {
        self.now = now;
        self.single = single;
    }

    pub(crate) fn is(&self, pipeline: &ast::Pipeline, depth: usize) -> bool {
        self.depth == depth && self.pipelines.contains(&address(pipeline))
    }

    /// Notes that a pipeline starts, with the function that it calls.
    pub(crate) fn enter(
        &mut self,
        pipeline: &ast::Pipeline,
        depth: usize,
        function: Option<&crate::functions::Registration>,
    ) {
        self.now = self.is(pipeline, depth);
        self.single = pipeline.seq.len() == 1 && !pipeline.bang;
        if self.now
            && let Some(function) = function
        {
            self.now = false;
            self.only = None;
            self.depth += 1;
            self.pipelines.clear();
            last_of_compound(&function.definition().body.0, true, &mut self.pipelines);
        }
    }

    /// Notes that the program that starts next takes the place of the shell.
    pub(crate) const fn replaced(&mut self) {
        self.now = true;
    }

    /// Notes that all programs of the pipeline have started.
    pub(crate) fn started(&self) {
        if let Some(background) = &self.background
            && self.now
        {
            background.done.store(true, Relaxed);
            LEFT.wake();
        }
    }

    /// Returns whether the program that starts next can take the place of the job's process.
    pub(crate) const fn can_be_replaced(&self) -> bool {
        self.background.is_none() && self.now && self.single
    }
}

fn address(pipeline: &ast::Pipeline) -> usize {
    std::ptr::from_ref(pipeline).addr()
}

fn only_command(mut list: &ast::AndOrList) -> Option<(usize, bool)> {
    let mut inside = false;
    loop {
        if !list.additional.is_empty() || list.first.bang || list.first.timed.is_some() {
            return None;
        }
        match list.first.seq.as_slice() {
            [ast::Command::Simple(_)] => return Some((address(&list.first), inside)),
            [ast::Command::Compound(ast::CompoundCommand::Subshell(sub), _)] => {
                let [ast::CompoundListItem(inner, ast::SeparatorOperator::Sequence)] =
                    sub.list.0.as_slice()
                else {
                    return None;
                };
                list = inner;
                inside = true;
            }
            _ => return None,
        }
    }
}

/// `own` is whether subshells run in the shell of the code itself.
fn last_pipelines(list: &ast::AndOrList, own: bool, found: &mut Vec<usize>) {
    let last = match list.additional.last() {
        Some(ast::AndOr::And(pipeline) | ast::AndOr::Or(pipeline)) => pipeline,
        None => &list.first,
    };
    if last.timed.is_some() {
        return;
    }
    found.push(address(last));
    if let [ast::Command::Compound(compound, _)] = last.seq.as_slice() {
        last_of_compound(compound, own && list.additional.is_empty(), found);
    }
}

fn last_of_compound(compound: &ast::CompoundCommand, own: bool, found: &mut Vec<usize>) {
    let mut add = |list: &ast::CompoundList| {
        if let Some(ast::CompoundListItem(list, ast::SeparatorOperator::Sequence)) = list.0.last() {
            last_pipelines(list, false, found);
        }
    };
    match compound {
        ast::CompoundCommand::BraceGroup(group) => add(&group.list),
        ast::CompoundCommand::Subshell(sub) if own => add(&sub.list),
        ast::CompoundCommand::IfClause(clause) => {
            add(&clause.then);
            for other in clause.elses.iter().flatten() {
                add(&other.body);
            }
        }
        _ => (),
    }
}

fn next_to_wait_for() -> Option<Arc<Background>> {
    let running = running();
    running.iter().find(|one| !one.done.load(Relaxed)).cloned()
}

/// Returns whether shell code in the background still needs this process.
pub(crate) fn needs_shell() -> bool {
    next_to_wait_for().is_some()
}

/// Waits until no shell code in the background needs this process. In Bash it is a process of
/// its own and lives on when the script ends; here it would end with the script.
pub(crate) async fn finish() {
    let wait = std::future::poll_fn(|cx| {
        LEFT.register(cx.waker());
        if needs_shell() {
            std::task::Poll::Pending
        } else {
            std::task::Poll::Ready(())
        }
    });
    let mut wait = std::pin::pin!(wait);
    #[cfg(not(target_family = "wasm"))]
    if tokio::time::timeout(std::time::Duration::from_secs(2), &mut wait)
        .await
        .is_ok()
    {
        return;
    } else if let Some(background) = next_to_wait_for() {
        // Otherwise it looks like a script that hangs.
        let words: Vec<_> = background.command.split_whitespace().collect();
        let line: String = words.join(" ").chars().take(100).collect();
        let _ = writeln!(
            std::io::stderr(),
            "jbash: the script has ended, waiting for its background job: {line}"
        );
    }
    wait.await;
}

fn running() -> std::sync::MutexGuard<'static, Vec<Arc<Background>>> {
    RUNNING.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Returns a number for `$!`. It holds the shell's process ID, so that two shells at the same
/// time don't use the same one.
#[allow(clippy::cast_possible_wrap, reason = "at most 200,000")]
pub(crate) fn number() -> ProcessId {
    static NEXT: AtomicI32 = AtomicI32::new(1);
    let shell = if cfg!(target_family = "wasm") {
        0
    } else {
        std::process::id() % 200_000
    };
    FIRST + shell as ProcessId * 10_000 + NEXT.fetch_add(1, Relaxed)
}

#[cfg(target_os = "macos")]
/// Forgets the code that runs in the process this one was forked from.
pub(crate) fn forget() {
    running().clear();
}

/// The value of `$$`: the process ID of the shell, also in its background jobs.
pub(crate) fn shell_id() -> u32 {
    *SHELL.get_or_init(std::process::id)
}

static SHELL: std::sync::OnceLock<u32> = std::sync::OnceLock::new();

pub(crate) fn start(command: String) -> Running {
    let background = Arc::new(Background {
        pid: number(),
        end: AtomicI32::new(0),
        caught: AtomicU32::new(0),
        ignored: AtomicU32::new(ignored_by_jobs()),
        pending: AtomicU32::new(0),
        waker: AtomicWaker::new(),
        command,
        done: AtomicBool::new(false),
    });
    running().push(background.clone());
    Running(background)
}

/// Sends a signal to shell code in the background, or only looks for it. Returns `None` if
/// `pid` isn't one of its numbers.
///
/// # Arguments
///
/// * `pid` - The number, as `$!` gave it.
/// * `signal` - The signal to send, if any.
pub fn signal(pid: ProcessId, signal: Option<TrapSignal>) -> Option<Result<(), error::Error>> {
    if pid < FIRST {
        return None;
    }
    let found = running().iter().find(|other| other.pid == pid).cloned();
    Some(match (found, signal) {
        (None, _) => Err(error::ErrorKind::NoSuchProcess.into()),
        (Some(_), None) => Ok(()),
        (Some(background), Some(signal)) => background.signal(signal),
    })
}

/// As in Bash, whoever interrupts the shell doesn't mean its background jobs.
fn ignored_by_jobs() -> u32 {
    ["INT", "QUIT"]
        .into_iter()
        .filter_map(|name| TrapSignal::try_from(name).ok())
        .map(bit)
        .fold(0, std::ops::BitOr::bitor)
}

fn bit(signal: TrapSignal) -> u32 {
    i32::try_from(signal)
        .ok()
        .and_then(|number| 1_u32.checked_shl(number.unsigned_abs()))
        .unwrap_or(0)
}

impl Background {
    fn signal(&self, signal: TrapSignal) -> Result<(), error::Error> {
        let bit = bit(signal);
        let name = signal.as_str();
        if name != "SIGKILL" && self.ignored.load(Relaxed) & bit != 0 {
            return Ok(());
        }
        if name != "SIGKILL" && self.caught.load(Relaxed) & bit != 0 {
            self.pending.fetch_or(bit, Relaxed);
        } else {
            match name {
                "SIGCHLD" | "SIGCONT" | "SIGURG" | "SIGWINCH" | "SIGINFO" | "SIGIO" => {
                    return Ok(());
                }
                // A task can't be stopped, and saying so beats doing nothing.
                "SIGSTOP" | "SIGTSTP" | "SIGTTIN" | "SIGTTOU" => {
                    return Err(error::ErrorKind::FailedToSendSignal.into());
                }
                _ => (),
            }
            let number = i32::try_from(signal).map_err(|_| error::ErrorKind::FailedToSendSignal)?;
            let _ = self.end.compare_exchange(0, number, Relaxed, Relaxed);
            self.waker.wake();
        }
        Ok(())
    }

    /// Notes which signals the code handles or ignores.
    pub(crate) fn set_handled(&self, traps: &crate::traps::TrapHandlerConfig) {
        let (mut caught, mut ignored) = (0, ignored_by_jobs());
        for (signal, handler) in traps.iter_handlers() {
            let bit = bit(signal);
            if handler.command.is_empty() {
                ignored |= bit;
            } else if !traps.is_inherited(signal) {
                caught |= bit;
            }
        }
        self.caught.store(caught, Relaxed);
        self.ignored.store(ignored & !caught, Relaxed);
    }

    /// Waits for a signal that ends the code, and returns its number.
    pub(crate) async fn ended(&self) -> i32 {
        std::future::poll_fn(|cx| {
            self.waker.register(cx.waker());
            match self.end.load(Relaxed) {
                0 => std::task::Poll::Pending,
                number => std::task::Poll::Ready(number),
            }
        })
        .await
    }

    /// Returns the number of a signal whose handler is still to run.
    pub(crate) fn pending(&self) -> Option<i32> {
        first(self.pending.load(Relaxed))
    }

    /// Returns the signals whose handlers are to run now.
    pub(crate) fn take(&self) -> Vec<TrapSignal> {
        let mut bits = self.pending.swap(0, Relaxed);
        let mut signals = vec![];
        while let Some(number) = first(bits) {
            bits &= bits - 1;
            signals.extend(TrapSignal::try_from(number).ok());
        }
        signals
    }
}

#[allow(clippy::cast_possible_wrap, reason = "at most 31")]
pub(crate) const fn first(bits: u32) -> Option<i32> {
    if bits == 0 {
        None
    } else {
        Some(bits.trailing_zeros() as i32)
    }
}
