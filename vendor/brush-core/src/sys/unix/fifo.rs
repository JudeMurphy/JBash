//! JBash: calls that wait at a FIFO until somebody opens its other side, or writes.

use std::{
    io,
    os::{fd::AsFd as _, unix::thread::JoinHandleExt as _},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use nix::{
    errno::Errno,
    libc,
    sys::signal::{SaFlags, SigAction, SigHandler, SigSet, SigmaskHow, Signal, sigaction},
};

use super::poll::{Woken, wait_for_read};
use crate::traps::Watch;

/// SIGCHLD has to wait while this thread opens a file. A job that opens the other side of a FIFO can
/// end before the shell goes on, and Darwin would then start the interrupted call again, for ever.
pub(crate) struct NoSigchld(nix::Result<SigSet>);

impl NoSigchld {
    pub(crate) fn new() -> Self {
        Self(SigSet::from(Signal::SIGCHLD).thread_swap_mask(SigmaskHow::SIG_BLOCK))
    }
}

impl Drop for NoSigchld {
    fn drop(&mut self) {
        if let Ok(before) = self.0 {
            let _ = before.thread_set_mask();
        }
    }
}

/// Makes a call on a thread of its own, so that the shell's thread sees signals and the time
/// meanwhile. Returns why it has given up if the call was not faster.
///
/// # Arguments
///
/// * `call` - Makes the system call, once more if a signal has interrupted it.
/// * `deadline`, `traps` - See [`super::poll::Input`].
pub(crate) fn call<T: Send + 'static>(
    mut call: impl FnMut() -> nix::Result<T> + Send + 'static,
    deadline: Option<Instant>,
    traps: Option<&Watch>,
) -> io::Result<Result<T, Woken>> {
    let (ended, end) = crate::sys::pipes::pipe()?;
    let given_up = Arc::new(AtomicBool::new(false));
    let stop = given_up.clone();
    let thread = std::thread::Builder::new().spawn(move || {
        let _end = end;
        // The caller of the shell could block it.
        let _ = SigSet::from(Signal::SIGURG).thread_unblock();
        loop {
            match call() {
                Err(Errno::EINTR) if !stop.load(Ordering::Relaxed) => {}
                done => return done,
            }
        }
    })?;
    let woken = wait_for_read(ended.as_fd(), deadline, traps, super::pending::line());
    let mut before = None;
    if !matches!(woken, Ok(Woken::Ready(_))) {
        // Whoever opens the other side later would take a thread that still waits for a reader or
        // a writer, and lose what it writes or find nothing to read.
        given_up.store(true, Ordering::Relaxed);
        extern "C" fn interrupt(_: i32) {}
        let interrupts = SigHandler::Handler(interrupt);
        let action = SigAction::new(interrupts, SaFlags::empty(), SigSet::empty());
        // SAFETY: the handler does nothing.
        before = Some(unsafe { sigaction(Signal::SIGURG, &action) }?);
        // A signal that comes before the thread's call doesn't end it, so there may be more.
        while !thread.is_finished() {
            // SAFETY: the number is valid until somebody joins the thread.
            unsafe { libc::pthread_kill(thread.as_pthread_t(), libc::SIGURG) };
            let _ = wait_for_read(ended.as_fd(), Some(Instant::now() + PAUSE), None, None);
        }
    }
    let done = thread.join();
    if let Some(before) = before {
        // Only now: Darwin ends the process if the handler goes while a thread gets the signal.
        // SAFETY: this is the action from before.
        unsafe { sigaction(Signal::SIGURG, &before) }?;
    }
    match done {
        Ok(Ok(done)) => Ok(Ok(done)),
        Ok(Err(Errno::EINTR)) => woken.map(Err),
        Ok(Err(failed)) => Err(failed.into()),
        Err(_) => Err(io::Error::other("a thread has failed")),
    }
}

const PAUSE: Duration = Duration::from_millis(1);
