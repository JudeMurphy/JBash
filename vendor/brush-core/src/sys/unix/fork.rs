//! JBash: shell code in the background as a process of its own, as in Bash.
//!
//! Only the thread that forks lives on in the new process, with the runtime of the old one, which
//! can't be used there. So this happens only while no other thread works, and the code runs on a
//! new thread with a runtime of its own.

use std::{
    io::Write as _,
    os::{
        fd::{AsRawFd as _, OwnedFd, RawFd},
        unix::{net::UnixStream, process::ExitStatusExt as _},
    },
    process::Output,
    sync::{Mutex, MutexGuard, OnceLock, PoisonError},
};

use nix::{
    errno::Errno,
    libc,
    sys::signal::{SigSet, SigmaskHow, pthread_sigmask},
};

use crate::{ExecutionResult, error, processes::ChildProcess, sys};

/// Room for deep functions, like the main thread's.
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

/// Returns whether [`start`] may be used now.
pub(crate) fn is_possible() -> bool {
    SIGNALS.get().is_some() && sys::tasks::alone()
}

/// Runs code in a process of its own.
///
/// # Arguments
///
/// * `prepare` - Called first in the new process. Returns the code, which returns the status
///   with which the process ends.
pub(crate) fn start<F>(
    prepare: impl FnOnce() -> Result<F, error::Error>,
) -> Result<ChildProcess, error::Error>
where
    F: Future<Output = u8> + Send + 'static,
{
    // Before the process starts, so that its end isn't missed.
    let mut ended = sys::signal::chld_signal_listener()?;
    let _ = std::io::stdout().flush();
    let held = sys::tasks::hold_runtime().ok_or(error::ErrorKind::ChildCreationFailure)?;
    crate::background::shell_id();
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
    drop(held);
    pthread_sigmask(SigmaskHow::SIG_SETMASK, Some(&mask), None)?;
    if pid < 0 {
        return Err(failed.into());
    }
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
    Ok(ChildProcess::from_future(exited).native_child(Some(pid), None))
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
        let (only, is_only) = std::sync::mpsc::channel();
        let thread = std::thread::Builder::new()
            .stack_size(STACK)
            .spawn(move || {
                let runtime = with_processes(|| {
                    tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .thread_stack_size(STACK)
                        .build()
                })?;
                let _ = is_only.recv();
                let status = runtime.block_on(code);
                runtime.shutdown_background();
                std::io::Result::Ok(status)
            })?;
        // Darwin gives a signal to one thread. One that this thread had would be lost when the new
        // one replaces the process with a program.
        loop {
            pthread_sigmask(SigmaskHow::SIG_SETMASK, Some(&SigSet::all()), None)?;
            if !is_signal_pending() {
                break;
            }
            // It came just before that.
            pthread_sigmask(SigmaskHow::SIG_SETMASK, Some(mask), None)?;
        }
        let _ = only.send(());
        Ok(thread)
    };
    match started().map(std::thread::JoinHandle::join) {
        Ok(Ok(Ok(status))) => status,
        Ok(Err(_)) => 1,
        Ok(Ok(Err(err))) => cannot_start(&err),
        Err(err) => cannot_start(&err),
    }
}

/// Returns whether this thread has a signal that it blocks.
fn is_signal_pending() -> bool {
    let mut pending = 0;
    // SAFETY: this only writes the set, which is a number here.
    unsafe { libc::sigpending(&raw mut pending) == 0 && pending != 0 }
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

/// Closes the pipes that only the old process uses. Otherwise who reads from one would wait for
/// this process, too.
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
        if flags >= 0 && flags & libc::FD_CLOEXEC != 0 && kind(fd) == Some(libc::S_IFIFO) {
            // SAFETY: what owns the descriptor belongs to the old process and never runs here.
            unsafe { libc::close(fd) };
        }
    }
}
