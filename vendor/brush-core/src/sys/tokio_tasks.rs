//! Tasks run on tokio's runtime.

use std::{
    cell::Cell,
    sync::{
        Mutex, OnceLock, PoisonError,
        atomic::{AtomicUsize, Ordering::Relaxed},
    },
    time::{Duration, Instant},
};

use futures::FutureExt as _;

use crate::{error, tasks::TaskHandle};

std::thread_local! {
    /// Whether this thread's runtime leaves files and signals to [`io_runtime`].
    static APART: Cell<bool> = const { Cell::new(false) };
    /// Whether another thread drives this one's runtime.
    static BLOCKING: Cell<bool> = const { Cell::new(false) };
    /// When this thread last let others run.
    static LAST_TURN: Cell<Option<Instant>> = const { Cell::new(None) };
}

/// Makes what is created until the guard is dropped, such as a child process or the reader of a
/// pipe, belong to a runtime that watches files and signals.
///
/// Such a runtime holds three descriptors. With one for each job, 60 jobs would use up macOS'
/// usual limit of 256, so those of [`spawn_apart`] share one that does nothing else.
pub(crate) fn enter_io() -> std::io::Result<Option<tokio::runtime::EnterGuard<'static>>> {
    APART.get().then(|| Ok(io_runtime()?.enter())).transpose()
}

static IO: OnceLock<tokio::runtime::Handle> = OnceLock::new();

fn io_runtime() -> std::io::Result<&'static tokio::runtime::Handle> {
    static STARTING: Mutex<()> = Mutex::new(());

    let _starting = STARTING.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(handle) = IO.get() {
        return Ok(handle);
    }
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let handle = runtime.handle().clone();
    std::thread::Builder::new().spawn(move || runtime.block_on(std::future::pending::<()>()))?;
    Ok(IO.get_or_init(|| handle))
}

/// How many futures started with [`spawn`] haven't ended.
static SPAWNED: AtomicUsize = AtomicUsize::new(0);

/// How many threads run shell code beside the first one.
static WORKING: AtomicUsize = AtomicUsize::new(0);
/// How many threads only wait for one of those.
static WAITING: AtomicUsize = AtomicUsize::new(0);

struct Working;

impl Working {
    fn new() -> Self {
        WORKING.fetch_add(1, Relaxed);
        Self
    }
}

impl Drop for Working {
    fn drop(&mut self) {
        WORKING.fetch_sub(1, Relaxed);
    }
}

/// Says that this thread only waits for the one it starts next, until the guard is dropped.
pub(crate) fn wait_for_next() -> impl Drop + Send {
    struct Waiting;

    impl Drop for Waiting {
        fn drop(&mut self) {
            WAITING.fetch_sub(1, Relaxed);
        }
    }

    WAITING.fetch_add(1, Relaxed);
    Waiting
}

/// Returns whether another thread runs shell code.
pub(crate) fn others_work() -> bool {
    WORKING.load(Relaxed) != WAITING.load(Relaxed)
}

/// Returns whether this is the only thread that works.
#[cfg(target_os = "macos")]
pub(crate) fn alone() -> bool {
    !others_work() && !APART.get() && IO.get().is_none()
}

/// Keeps the thread that drives this one's runtime from doing anything until the guard is dropped,
/// so that it holds no lock. Returns `None` if that thread is busy.
#[cfg(target_os = "macos")]
pub(crate) fn hold_runtime() -> Option<impl Drop> {
    struct Held(Option<std::sync::mpsc::Sender<()>>);

    impl Drop for Held {
        fn drop(&mut self) {
            self.0.take();
        }
    }

    if !BLOCKING.get() {
        return Some(Held(None));
    }
    let (arrive, arrived) = std::sync::mpsc::channel();
    let (release, released) = std::sync::mpsc::channel::<()>();
    tokio::spawn(async move {
        let _ = arrive.send(());
        let _ = released.recv();
    });
    arrived.recv_timeout(Duration::from_secs(1)).ok()?;
    Some(Held(Some(release)))
}

/// Forgets what the process that this one was forked from had started.
#[cfg(target_os = "macos")]
pub(crate) fn forget() {
    WORKING.store(0, Relaxed);
    WAITING.store(0, Relaxed);
    SPAWNED.store(0, Relaxed);
}

struct Spawned;

impl Drop for Spawned {
    fn drop(&mut self) {
        SPAWNED.fetch_sub(1, Relaxed);
    }
}

/// Lets the futures started with [`spawn`] go on. They share the shell's thread, and a loop
/// that starts no program never waits for anything, so it would hold up a background job for
/// as long as it runs.
///
/// Asking the system what has happened takes much longer than a short command, so a loop does
/// that now and then, not after each one.
pub(crate) async fn let_others_run() {
    const TURN: Duration = Duration::from_millis(5);

    // A job on a thread of its own has to look for a signal that ends it.
    let others = SPAWNED.load(Relaxed) > 0 || APART.get();
    if others && LAST_TURN.get().is_none_or(|last| last.elapsed() > TURN) {
        tokio::task::yield_now().await;
        LAST_TURN.set(Some(Instant::now()));
    }
}

/// Starts running a future concurrently with the caller.
///
/// # Arguments
///
/// * `future` - The future to run.
pub(crate) fn spawn<F>(future: F) -> TaskHandle<F::Output>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    SPAWNED.fetch_add(1, Relaxed);
    let spawned = Spawned;
    let future = async move {
        let _spawned = spawned;
        future.await
    };
    TaskHandle::from_future(tokio::spawn(future).map(|r| r.map_err(join_error)))
}

/// Starts running a future that may block the thread it runs on (e.g., with
/// synchronous I/O) on a thread of its own, so it doesn't hold up the caller.
/// The returned future yields the task's handle once the caller may go on,
/// which here is right away.
///
/// This isn't an `async fn`, so the caller's future doesn't have to make room
/// for `future`.
///
/// # Arguments
///
/// * `future` - The future to run.
pub(crate) fn spawn_blocking<F>(future: F) -> impl Future<Output = TaskHandle<F::Output>>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    spawn_stage(future, false)
}

/// Starts running a stage of a pipeline as [`spawn_blocking`] does.
///
/// # Arguments
///
/// * `future` - The future to run.
/// * `own_runtime` - Whether it can't rely on the caller's thread to drive the runtime.
pub(crate) fn spawn_stage<F>(
    future: F,
    own_runtime: bool,
) -> impl Future<Output = TaskHandle<F::Output>>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    let apart = APART.get();
    let working = Working::new();
    let run = move || {
        let _working = working;
        #[cfg(target_os = "macos")]
        let _stay = super::unix::folder::Stay::default();
        if own_runtime {
            return run_apart(future);
        }
        BLOCKING.set(true);
        APART.set(apart);
        Ok(tokio::runtime::Handle::current().block_on(future))
    };
    #[cfg(target_os = "macos")]
    let run = super::unix::fork::share_stack(run);
    let handle = tokio::task::spawn_blocking(run);
    let task = TaskHandle::from_future(handle.map(|r| Ok(r.map_err(join_error)??)));
    std::future::ready(task)
}

/// Room for deep functions, like the main thread's.
const STACK: usize = 256 << 20;

/// Runs a future on a runtime of its own, which this thread drives.
fn run_apart<F: Future>(future: F) -> std::io::Result<F::Output> {
    BLOCKING.set(false);
    APART.set(true);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .thread_stack_size(STACK)
        .build()?;
    let output = runtime.block_on(future);
    runtime.shutdown_background();
    Ok(output)
}

/// Starts running a future on a thread with a runtime of its own. Neither it nor the caller
/// holds up the other, even when a builtin such as `read` blocks its thread.
///
/// # Arguments
///
/// * `future` - The future to run.
pub(crate) fn spawn_apart<F>(future: F) -> TaskHandle<F::Output>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    let working = Working::new();
    let (sender, receiver) = tokio::sync::oneshot::channel();
    let run = move || {
        let _working = working;
        let output = run_apart(future);
        #[cfg(target_os = "macos")]
        super::unix::folder::follow_process();
        let _ = sender.send(output);
    };
    #[cfg(target_os = "macos")]
    let run = super::unix::fork::share_stack(run);
    let thread = std::thread::Builder::new().stack_size(STACK).spawn(run);
    TaskHandle::from_future(async move {
        thread?;
        match receiver.await {
            Ok(output) => Ok(output?),
            Err(err) => Err(error::ErrorKind::TaskError(Box::new(err)).into()),
        }
    })
}

fn join_error(err: tokio::task::JoinError) -> error::Error {
    error::ErrorKind::TaskError(Box::new(err)).into()
}

#[cfg(test)]
#[allow(clippy::panic_in_result_fn, reason = "assertions in a fallible test")]
mod tests {
    use super::*;

    /// How long a test task waits for the test to signal it.
    const TIMEOUT: Duration = Duration::from_secs(10);

    /// Returns whether `result` is the error for a task that didn't finish.
    fn is_task_error<T>(result: &Result<T, error::Error>) -> bool {
        result
            .as_ref()
            .is_err_and(|err| matches!(err.kind(), error::ErrorKind::TaskError(_)))
    }

    /// Unwinds the way a panic does, without printing a panic message.
    fn unwind() {
        std::panic::resume_unwind(Box::new("task unwound"));
    }

    #[tokio::test]
    async fn spawn_yields_the_tasks_output() -> Result<(), error::Error> {
        assert_eq!(spawn(async { 42 }).await?, 42);
        Ok(())
    }

    #[tokio::test]
    async fn spawn_yields_a_task_error_if_the_task_panics() {
        assert!(is_task_error(&spawn(async { unwind() }).await));
    }

    #[tokio::test]
    async fn spawn_blocking_yields_the_tasks_output() -> Result<(), error::Error> {
        assert_eq!(spawn_blocking(async { 42 }).await.await?, 42);
        Ok(())
    }

    #[tokio::test]
    async fn spawn_blocking_yields_a_task_error_if_the_task_panics() {
        assert!(is_task_error(
            &spawn_blocking(async { unwind() }).await.await
        ));
    }

    /// A task that blocks its thread mustn't keep the caller from going on: the
    /// task here blocks until the caller signals it.
    #[tokio::test]
    async fn spawn_blocking_does_not_hold_up_the_caller() -> Result<(), error::Error> {
        let (sender, receiver) = std::sync::mpsc::channel();
        let task = spawn_blocking(async move { receiver.recv_timeout(TIMEOUT).is_ok() }).await;

        // If the task held up the caller, it has given up by now and dropped the
        // receiver, so this fails and so does the assertion below.
        let _ = sender.send(());
        assert!(task.await?, "the task should have been signaled");

        Ok(())
    }
}
