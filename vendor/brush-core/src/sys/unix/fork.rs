//! JBash: shell code in the background as a process of its own, as in Bash.
//!
//! Only the thread that forks lives on in the new process, with the runtime of the old one, which
//! can't be used there. So this happens only while no other thread works, and the code runs on a
//! new thread with a runtime of its own.

use std::{
    cell::RefCell,
    io::{Read as _, Write as _},
    os::{
        fd::{AsRawFd as _, OwnedFd, RawFd},
        unix::{net::UnixStream, process::ExitStatusExt as _},
    },
    process::Output,
    sync::{Arc, Condvar, Mutex, MutexGuard, Once, OnceLock, PoisonError},
};

use nix::{
    errno::Errno,
    libc,
    sys::signal::{SigSet, SigmaskHow, pthread_sigmask},
};

use crate::{
    ExecutionResult, error,
    processes::{ChildProcess, ProcessGroup},
    sys,
};

/// Deep functions need about 50 KiB per call. Only touched pages use memory.
const STACK: usize = 256 << 20;

/// The two ends of the socket by which tokio's signal handler wakes its runtimes.
static SIGNALS: OnceLock<[RawFd; 2]> = OnceLock::new();
/// The event queues of the runtimes, also of those that other processes run.
static QUEUES: Mutex<Vec<RawFd>> = Mutex::new(vec![]);

/// Builds the runtime of a shell whose background jobs may be processes of their own.
///
/// # Arguments
///
/// * `build` - Builds the runtime. No other thread may open files meanwhile.
pub fn with_processes<T>(build: impl FnOnce() -> T) -> T {
    /// More than a runtime opens.
    const FREE: usize = 12;
    // What is opened gets the lowest free numbers.
    let free: Vec<_> = (3..).filter(|fd| flags(*fd) < 0).take(FREE).collect();
    let built = build();
    let opened = free.into_iter().filter(|fd| flags(*fd) >= 0);
    let (sockets, queues) = opened.partition::<Vec<_>, _>(|fd| kind(*fd) == Some(libc::S_IFSOCK));
    all_queues().extend(queues);
    // The first runtime makes the pair, and each has a copy of its first end.
    if let [receiver, sender, _] = sockets[..] {
        let _ = SIGNALS.set([receiver, sender]);
    }
    built
}

fn all_queues() -> MutexGuard<'static, Vec<RawFd>> {
    QUEUES.lock().unwrap_or_else(PoisonError::into_inner)
}

fn flags(fd: RawFd) -> i32 {
    // SAFETY: this only looks at a number.
    unsafe { libc::fcntl(fd, libc::F_GETFD) }
}

fn kind(fd: RawFd) -> Option<libc::mode_t> {
    // SAFETY: the kernel fills in the structure, for which zeros are valid.
    let mut stat: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: as above.
    (unsafe { libc::fstat(fd, &raw mut stat) } == 0).then_some(stat.st_mode & libc::S_IFMT)
}

/// Finishes what macOS prepares once for notifications, as when a program first asks for a user.
/// While another thread is in the middle of that, the system kills each new process of a `fork`.
pub(crate) fn finish_notifications() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        // SAFETY: this only looks for a name.
        let found = unsafe { libc::dlsym(libc::RTLD_DEFAULT, c"notify_is_valid_token".as_ptr()) };
        if !found.is_null() {
            // SAFETY: notify.h declares it like this.
            let is_valid: extern "C" fn(i32) -> bool = unsafe { std::mem::transmute(found) };
            is_valid(0);
        }
    });
}

/// Returns whether [`start`] may be used now.
pub(crate) fn is_possible() -> bool {
    SIGNALS.get().is_some() && sys::tasks::alone()
}

/// Runs code in a process of its own.
///
/// # Arguments
///
/// * `job` - Only the child takes this. The caller needs it back if fork fails.
/// * `folder` - Where the process begins.
/// * `group` - The process group it runs in.
/// * `prepare` - Called first in the new process.
pub(crate) fn start<J: Send + 'static, F>(
    job: &mut Option<J>,
    folder: super::folder::Folder,
    group: ProcessGroup,
    prepare: impl FnOnce(J) -> Result<F, error::Error> + Send + 'static,
) -> Result<ChildProcess, error::Error>
where
    F: Future<Output = u8> + Send + 'static,
{
    let ended = sys::signal::chld_signal_listener()?;
    if !matches!(group, ProcessGroup::Inherit) {
        // The first listener replaces the default, which the child takes back.
        drop(sys::signal::tstp_signal_listener()?);
    }
    let _ = std::io::stdout().flush();
    let held = sys::tasks::hold_runtime().ok_or(error::ErrorKind::ChildCreationFailure)?;
    crate::background::shell_id();
    // After Ctrl-C the shell would go on before a late child takes the terminal away from it.
    let takes_terminal = matches!(group, ProcessGroup::New { take_foreground: true });
    let taken = if takes_terminal { Some(std::io::pipe()?) } else { None };
    let (mut waits, tells) = taken.unzip();
    // The child needs an initial stack of its own for subsequent ulimit calls.
    let mut state = job.take();
    let (result, state) = on_initial_stack(move || {
        // This may be another thread than that of the shell.
        let _stay = folder.stay();
        folder.is_here(true);
        let pid = fork_here(|| {
            join(0, group);
            if let Some(mut tells) = tells.as_ref() {
                let _ = tells.write_all(b"1");
            }
            prepare(state.take().ok_or(error::ErrorKind::ChildCreationFailure)?)
        });
        (pid, state)
    });
    *job = state;
    drop(held);
    let pid = result?;
    // Both do this, as nobody knows who comes first.
    join(pid, group);
    if let Some(waits) = &mut waits {
        let _ = waits.read(&mut [0]);
    }
    let own = match group {
        ProcessGroup::Join(group) => Some(group),
        ProcessGroup::New { .. } => Some(pid),
        _ => None,
    };
    wait_for_child(pid, own, ended)
}

/// Puts a new process into its process group.
///
/// # Arguments
///
/// * `pid` - The process, or 0 for this one, which Ctrl-Z then stops.
/// * `group` - The process group.
fn join(pid: i32, group: ProcessGroup) {
    let (leader, foreground) = match group {
        ProcessGroup::Join(leader) => (leader, false),
        ProcessGroup::New { take_foreground } => (pid, take_foreground),
        _ => return,
    };
    // SAFETY: these only tell the system. It refuses when the process has ended or is there already.
    unsafe {
        libc::setpgid(pid, leader);
        if foreground {
            let leader = if leader == 0 { libc::getpid() } else { leader };
            libc::tcsetpgrp(0, leader);
        }
        if pid == 0 {
            for signal in [libc::SIGTSTP, libc::SIGTTIN, libc::SIGTTOU] {
                libc::signal(signal, libc::SIG_DFL);
            }
        }
    }
}

fn fork_here<F: Future<Output = u8> + Send + 'static>(
    prepare: impl FnOnce() -> Result<F, error::Error>,
) -> Result<i32, error::Error> {
    // On Darwin sigprocmask would be for all threads.
    let mut mask = SigSet::empty();
    pthread_sigmask(
        SigmaskHow::SIG_SETMASK,
        Some(&SigSet::all()),
        Some(&mut mask),
    )?;
    // SAFETY: no other thread of the shell does anything now, so none holds a lock that is needed later.
    let pid = unsafe { libc::fork() };
    if pid == 0 {
        // Nothing of the old process may run here again, not even a destructor.
        let run = std::panic::AssertUnwindSafe(|| run(prepare, &mask));
        let status = std::panic::catch_unwind(run).unwrap_or(1);
        let _ = std::io::stdout().flush();
        // SAFETY: this ends the process.
        unsafe { libc::_exit(status.into()) };
    }
    let failed = Errno::last();
    pthread_sigmask(SigmaskHow::SIG_SETMASK, Some(&mask), None)?;
    if pid < 0 {
        return Err(failed.into());
    }
    Ok(pid)
}

fn wait_for_child(
    pid: i32,
    group: Option<i32>,
    mut ended: tokio::signal::unix::Signal,
) -> Result<ChildProcess, error::Error> {
    let exited = async move {
        loop {
            let mut status = 0;
            // SAFETY: this is a child that nobody else waits for.
            match unsafe { libc::waitpid(pid, &raw mut status, libc::WNOHANG) } {
                0 => (),
                -1 if Errno::last() == Errno::EINTR => continue,
                -1 => return Err(std::io::Error::last_os_error()),
                _ => {
                    return Ok(ExecutionResult::from(Output {
                        status: std::process::ExitStatus::from_raw(status),
                        stdout: vec![],
                        stderr: vec![],
                    }));
                }
            }
            ended.recv().await;
        }
    };
    Ok(ChildProcess::from_future(exited).native_child(Some(pid), group))
}

fn run<F>(prepare: impl FnOnce() -> Result<F, error::Error>, mask: &SigSet) -> u8
where
    F: Future<Output = u8> + Send + 'static,
{
    let started = || -> Result<_, error::Error> {
        sys::tasks::forget();
        super::pending::forget();
        crate::background::forget();
        renew_signals()?;
        let code = prepare()?;
        // The new thread takes this mask along.
        pthread_sigmask(SigmaskHow::SIG_SETMASK, Some(mask), None)?;
        Ok(on_worker(move || {
            let runtime = with_processes(|| {
                tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .thread_stack_size(STACK)
                    .build()
            })?;
            let status = runtime.block_on(code);
            runtime.shutdown_background();
            std::io::Result::Ok(status)
        })?)
    };
    match started().map(std::thread::JoinHandle::join) {
        Ok(Ok(Ok(status))) => status,
        Ok(Err(_)) => 1,
        Ok(Ok(Err(err))) => cannot_start(&err),
        Err(err) => cannot_start(&err),
    }
}

type Request = Box<dyn FnOnce() + Send>;
scoped_tls::scoped_thread_local!(static PARENT: corosensei::Yielder<(), Request>);

/// Grow the stack without moving the interpreter off the signal-receiving thread.
/// Darwin needs the original stack for stack limits and forking shell jobs.
///
/// # Arguments
///
/// * `run` - Starts the shell before any runtime exists.
pub fn with_shell_stack<T: Send + 'static>(
    run: impl FnOnce() -> T + Send + 'static,
) -> std::io::Result<T> {
    use corosensei::{Coroutine, CoroutineResult, stack::DefaultStack};
    if PARENT.is_set() {
        return Ok(run());
    }
    let mut shell = Coroutine::with_stack(DefaultStack::new(STACK)?, move |parent, ()| {
        PARENT.set(parent, run)
    });
    loop {
        match shell.resume(()) {
            CoroutineResult::Yield(call) => call(),
            CoroutineResult::Return(result) => return Ok(result),
        }
    }
}

fn on_worker<T: Send + 'static>(
    run: impl FnOnce() -> T + Send + 'static,
) -> std::io::Result<std::thread::JoinHandle<T>> {
    let job = Arc::new(Handoff::default());
    let worker = Arc::clone(&job);
    let mask = SigSet::thread_get_mask()?;
    let thread = std::thread::Builder::new()
        .stack_size(STACK)
        .spawn(move || {
            let _done = Worker(Arc::clone(&worker));
            WORKER.set(Some(worker));
            let result = run();
            WORKER.set(None);
            result
        })?;
    job.serve(mask);
    mask.thread_set_mask()?;
    Ok(thread)
}

#[derive(Default)]
enum Phase {
    #[default]
    Running,
    Call(Request),
    Done,
}

// A channel receive can park on a libdispatch semaphore inherited across fork.
#[derive(Default)]
struct Handoff {
    caller: Mutex<()>,
    phase: Mutex<Phase>,
    changed: Condvar,
}

impl Handoff {
    fn set(&self, phase: Phase) {
        *self.phase.lock().unwrap_or_else(PoisonError::into_inner) = phase;
        self.changed.notify_one();
    }

    fn wait(&self, until: fn(&Phase) -> bool) -> MutexGuard<'_, Phase> {
        let current = self.phase.lock().unwrap_or_else(PoisonError::into_inner);
        self.changed
            .wait_while(current, |phase| !until(phase))
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn serve(&self, mask: SigSet) {
        loop {
            let mut phase = self.wait(|p| !matches!(p, Phase::Running));
            let Phase::Call(call) = std::mem::take(&mut *phase) else {
                return;
            };
            // Keep the worker waiting until its result is ready, even on a spurious wake.
            // A fork or exec must inherit the shell's original mask.
            mask.thread_set_mask().expect("restore caller mask");
            call();
            if let Some(signals) = FOR_WORKER.get() {
                let parked = mask | signals;
                parked.thread_set_mask().expect("mask parked thread");
            }
            self.changed.notify_one();
        }
    }
}

struct Worker(Arc<Handoff>);

impl Drop for Worker {
    fn drop(&mut self) {
        self.0.set(Phase::Done);
    }
}

thread_local! {
    static WORKER: RefCell<Option<Arc<Handoff>>> = const { RefCell::new(None) };
    static FOR_WORKER: std::cell::Cell<Option<SigSet>> = const { std::cell::Cell::new(None) };
}

/// Leaves signals to the worker, which runs the shell code. If the initial thread took one, the
/// next command could start before its handler. That thread must accept the signals that end the
/// job, even during a spawn.
pub(super) fn leave_to_worker(signals: SigSet) {
    if WORKER.with_borrow(Option::is_some) {
        on_initial_stack(move || FOR_WORKER.set(Some(signals)));
    }
}

/// Pipeline and substitution threads share the interpreter's initial stack.
pub(crate) fn share_stack<T>(run: impl FnOnce() -> T) -> impl FnOnce() -> T {
    let job = WORKER.with_borrow(Clone::clone);
    move || {
        WORKER.set(job);
        let result = run();
        WORKER.set(None);
        result
    }
}

/// Returns whether this is the thread that the process began with, and the shell runs on it.
pub(crate) fn is_main_thread() -> bool {
    PARENT.is_set()
}

pub(super) fn has_initial_stack() -> bool {
    PARENT.is_set() || WORKER.with_borrow(Option::is_some)
}

/// Darwin checks the caller's stack pointer when reducing RLIMIT_STACK. Both the
/// probe and any child that sets the limit must start from the initial thread.
pub(crate) fn on_initial_stack<T: Send + 'static>(call: impl FnOnce() -> T + Send + 'static) -> T {
    WORKER.with_borrow(|worker| {
        if worker.is_none() && !PARENT.is_set() {
            return call();
        }
        let result = Arc::new(Mutex::new(None));
        let slot = Arc::clone(&result);
        let request: Request = Box::new(move || {
            let value = std::panic::catch_unwind(std::panic::AssertUnwindSafe(call));
            *slot.lock().unwrap_or_else(PoisonError::into_inner) = Some(value);
        });
        if let Some(job) = worker {
            let _caller = job.caller.lock().unwrap_or_else(PoisonError::into_inner);
            job.set(Phase::Call(request));
            drop(job.wait(|p| matches!(p, Phase::Running)));
        } else {
            PARENT.with(|parent| parent.suspend(request));
        }
        result
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
            .expect("the initial thread returned a result")
            .unwrap_or_else(|e| std::panic::resume_unwind(e))
    })
}

/// During exec only the thread replacing the process can receive signals.
pub(crate) fn during_exec(
    exec: impl FnOnce() -> std::io::Error + Send + 'static,
) -> std::io::Error {
    if PARENT.is_set() || !has_initial_stack() {
        return on_initial_stack(exec);
    }
    let run = || -> nix::Result<_> {
        let mask = SigSet::thread_get_mask()?;
        loop {
            SigSet::all().thread_set_mask()?;
            match is_signal_pending(&mask) {
                Ok(false) => break,
                pending => {
                    mask.thread_set_mask()?;
                    pending?;
                }
            }
        }
        let failed = on_initial_stack(exec);
        mask.thread_set_mask()?;
        Ok(failed)
    };
    run().unwrap_or_else(Into::into)
}

/// Signals already blocked by the caller can't be drained by restoring its mask.
fn is_signal_pending(mask: &SigSet) -> nix::Result<bool> {
    let mut pending = 0;
    // SAFETY: this only writes the set, which is a number here.
    Errno::result(unsafe { libc::sigpending(&raw mut pending) })?;
    Ok(pending & !*mask.as_ref() != 0)
}

fn cannot_start(err: &dyn std::fmt::Display) -> u8 {
    let _ = writeln!(std::io::stderr(), "jbash: background job: {err}");
    1
}

/// Gives this process what tokio needs for signals. With the old socket, each of the two processes
/// would take what is meant for the other.
fn renew_signals() -> std::io::Result<()> {
    // A process doesn't inherit event queues. The signal handler still wakes the tasks of the old
    // runtimes, which never run again, and that needs a queue. This comes first, as whatever is
    // opened gets one of the free numbers.
    // SAFETY: this makes a descriptor.
    let queue = unsafe { libc::kqueue() };
    if queue < 0 {
        return Err(std::io::Error::last_os_error());
    }
    let queues = all_queues();
    for old in queues.iter().filter(|old| **old != queue) {
        replace(queue, *old)?;
    }
    if !queues.contains(&queue) {
        // SAFETY: this is the one from above.
        unsafe { libc::close(queue) };
    }
    drop(queues);

    let (receiver, sender) = UnixStream::pair()?;
    for (new, old) in [receiver, sender]
        .iter()
        .zip(SIGNALS.get().into_iter().flatten())
    {
        new.set_nonblocking(true)?;
        replace(new.as_raw_fd(), *old)?;
    }
    Ok(())
}

/// Gives a file another number, under which programs don't inherit it.
fn replace(file: RawFd, fd: RawFd) -> std::io::Result<()> {
    // SAFETY: the owners of what had the number are tokio's and go on with the new file.
    if unsafe { libc::dup2(file, fd) < 0 || libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) < 0 } {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

/// Makes one of the process's standard files another name of a file.
pub(crate) fn set_standard(file: &OwnedFd, fd: RawFd) -> std::io::Result<()> {
    // SAFETY: only the standard descriptors are replaced, whose owners keep to the number.
    if unsafe { libc::dup2(file.as_raw_fd(), fd) } < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

/// Closes the pipes and folders that only the old process uses. Otherwise who reads from a pipe
/// would wait for this process, too, and the disk of a folder would stay in use.
///
/// # Arguments
///
/// * `used` - The descriptors that this process uses.
pub(crate) fn close_other_pipes(used: &[RawFd]) {
    let Ok(open) = std::fs::read_dir("/dev/fd") else {
        return;
    };
    let open = open.filter_map(|entry| entry.ok()?.file_name().to_str()?.parse().ok());
    let open: Vec<RawFd> = open.collect();
    let queues = all_queues();
    let others = |fd: &RawFd| *fd > 2 && !used.contains(fd) && !queues.contains(fd);
    for fd in open.into_iter().filter(others) {
        let flags = flags(fd);
        if flags >= 0
            && flags & libc::FD_CLOEXEC != 0
            && matches!(kind(fd), Some(libc::S_IFIFO | libc::S_IFDIR))
        {
            // SAFETY: what owns the descriptor belongs to the old process and never runs here.
            unsafe { libc::close(fd) };
        }
    }
}
