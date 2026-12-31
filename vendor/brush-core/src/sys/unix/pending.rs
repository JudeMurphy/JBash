//! JBash Darwin signal delivery. Only the main shell owns process dispositions.
use crate::{
    error,
    traps::{TrapHandlerConfig, TrapSignal},
};
use nix::{
    fcntl::{FcntlArg, OFlag, fcntl},
    sys::signal::{SaFlags, SigAction, SigHandler, SigSet, Signal, sigaction},
};
use std::{
    collections::HashMap,
    io::PipeReader,
    os::fd::{AsRawFd as _, IntoRawFd as _},
    sync::{
        Mutex, OnceLock, PoisonError,
        atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicUsize, Ordering},
    },
};

static PENDING: AtomicU32 = AtomicU32::new(0);

/// The signals that the caller of the shell ignores, as bits.
pub(crate) static IGNORED: OnceLock<u32> = OnceLock::new();

/// Returns [`IGNORED`]. Ask before the shell itself changes what a signal does.
pub(crate) fn ignored_by_caller() -> u32 {
    let ignores = |sig: &Signal| {
        if *sig == Signal::SIGPIPE {
            return crate::commands::caller_ignores_sigpipe();
        }
        // SAFETY: zeros are a valid action, and without a new one this only reads the present one.
        unsafe {
            let mut now: nix::libc::sigaction = std::mem::zeroed();
            nix::libc::sigaction(*sig as i32, std::ptr::null(), &raw mut now) == 0
                && now.sa_sigaction == nix::libc::SIG_IGN
        }
    };
    *IGNORED.get_or_init(|| {
        let ignored = Signal::iterator().filter(ignores);
        ignored.fold(0, |bits, sig| bits | 1 << sig as u32)
    })
}

extern "C" fn record(sig: i32) {
    note(sig);
    wake();
}

fn note(sig: i32) {
    PENDING.fetch_or(1u32.wrapping_shl(sig as u32), Ordering::Relaxed);
}

/// This process ignores SIGPIPE, but its handler runs as if the signal had come.
pub(crate) fn note_broken_pipe() {
    note(Signal::SIGPIPE as i32);
}

/// Whether somebody waits in [`ended`].
static WATCHED: AtomicBool = AtomicBool::new(false);
static SHELL_THREAD: AtomicUsize = AtomicUsize::new(0);
/// The signal that ends the shell once its `EXIT` handler has run, or 0.
static ENDING: AtomicI32 = AtomicI32::new(0);
/// Signal handlers write here, which wakes the reader. Never closed: a handler on another thread
/// could be about to write.
static WRITER: AtomicI32 = AtomicI32::new(-1);
static READER: Mutex<Option<PipeReader>> = Mutex::new(None);
static WAKE: AtomicI32 = AtomicI32::new(-1);

/// Ends the present wait of the shell's thread, or its next one.
pub(super) fn wake() {
    let writer = WRITER.load(Ordering::Relaxed);
    if writer >= 0 {
        // SAFETY: a signal handler may do this, and the interrupted call finds its error again. The
        // write never waits. In a full pipe there is something to read anyway.
        unsafe {
            let error = nix::libc::__error();
            let before = *error;
            nix::libc::write(writer, [0u8].as_ptr().cast(), 1);
            *error = before;
        }
    }
}

/// Takes what handlers have written, once `poll` has found something. Look for signals after this.
pub(super) fn taken_notice() {
    let mut bytes = [0u8; 64];
    // SAFETY: the buffer is as long as it says. There is something to read, so this doesn't wait.
    unsafe { nix::libc::read(wake_fd(), bytes.as_mut_ptr().cast(), bytes.len()) };
}

/// What tells the shell's thread of signals, or -1 on others, which have to leave them to it.
pub(crate) fn wake_fd() -> i32 {
    // SAFETY: pthread_self always identifies this thread.
    if SHELL_THREAD.load(Ordering::Relaxed) == unsafe { nix::libc::pthread_self() } {
        WAKE.load(Ordering::Relaxed)
    } else {
        -1
    }
}
static ARMED: futures::task::AtomicWaker = futures::task::AtomicWaker::new();

extern "C" fn end(sig: i32) {
    let shell = SHELL_THREAD.load(Ordering::Relaxed);
    // SAFETY: these calls are async-signal-safe, and the shell's thread lives as long as the process.
    unsafe {
        // Only the shell thread may wake the EXIT handler. Publishing before forwarding
        // can interrupt the handler's own wait with a second copy of the same signal.
        if nix::libc::pthread_self() != shell {
            nix::libc::pthread_kill(shell, sig);
            return;
        }
    }
    ENDING.store(sig, Ordering::Relaxed);
    wake();
}

/// Returns whether a signal has come that ends the shell, and with it what this thread does.
/// Jobs have threads of their own and go on, as the `EXIT` handler may wait for them.
pub(crate) fn ending() -> bool {
    ENDING.load(Ordering::Relaxed) != 0
        // SAFETY: always succeeds.
        && SHELL_THREAD.load(Ordering::Relaxed) == unsafe { nix::libc::pthread_self() }
}

/// Waits for a signal that ends a shell with an `EXIT` handler, and returns its number.
pub(crate) async fn ended() -> i32 {
    // SAFETY: always succeeds.
    let thread = unsafe { nix::libc::pthread_self() };
    SHELL_THREAD.store(thread, Ordering::Relaxed);
    WATCHED.store(true, Ordering::Relaxed);
    let reader = std::future::poll_fn(|cx| {
        ARMED.register(cx.waker());
        let reader = READER.lock().unwrap_or_else(PoisonError::into_inner).take();
        reader.map_or(std::task::Poll::Pending, std::task::Poll::Ready)
    })
    .await;
    let Ok(mut reader) = super::async_pipe::AsyncPipeReader::new(reader) else {
        return std::future::pending().await;
    };
    // Signals with a handler of their own come here, too.
    while ENDING.load(Ordering::Relaxed) == 0 {
        if reader.wait().await.is_err() {
            return std::future::pending().await;
        }
    }
    // From here on a signal ends the shell at once, as it does without a handler.
    WATCHED.store(false, Ordering::Relaxed);
    WAKE.store(-1, Ordering::Relaxed);
    WRITER.store(-1, Ordering::Relaxed);
    ENDING.swap(0, Ordering::Relaxed)
}

/// Forgets what the process that this one was forked from had noted.
pub(crate) fn forget() {
    PENDING.store(0, Ordering::Relaxed);
    ENDING.store(0, Ordering::Relaxed);
    WATCHED.store(false, Ordering::Relaxed);
    WRITER.store(-1, Ordering::Relaxed);
    WAKE.store(-1, Ordering::Relaxed);
    *READER.lock().unwrap_or_else(PoisonError::into_inner) = None;
    ARMED.take();
}

/// Whoever interrupts the shell doesn't mean its background jobs.
pub(crate) fn ignore_interrupts() -> nix::Result<()> {
    ignored_by_caller();
    let ignore = SigAction::new(SigHandler::SigIgn, SaFlags::empty(), SigSet::empty());
    for sig in [Signal::SIGINT, Signal::SIGQUIT] {
        // SAFETY: this only makes the kernel ignore the signal.
        unsafe { sigaction(sig, &ignore) }?;
    }
    Ok(())
}

/// Arranges for [`ended`] and whoever waits to see the signals that come.
fn arm() -> Result<(), error::Error> {
    if WRITER.load(Ordering::Relaxed) < 0 && ENDING.load(Ordering::Relaxed) == 0 {
        let (reader, writer) = crate::sys::pipes::pipe()?;
        fcntl(&writer, FcntlArg::F_SETFL(OFlag::O_NONBLOCK))?;
        WAKE.store(reader.as_raw_fd(), Ordering::Relaxed);
        WRITER.store(writer.into_raw_fd(), Ordering::Relaxed);
        *READER.lock().unwrap_or_else(PoisonError::into_inner) = Some(reader);
        ARMED.wake();
    }
    Ok(())
}

pub(super) const TRAP_SIGNALS: [Signal; 7] = {
    use Signal::*;
    [SIGHUP, SIGINT, SIGTERM, SIGUSR1, SIGUSR2, SIGALRM, SIGQUIT]
};

pub(crate) fn update(traps: &mut TrapHandlerConfig) -> Result<(), error::Error> {
    ignored_by_caller();
    // Like Bash, clean up before a signal ends the shell.
    let watched = WATCHED.load(Ordering::Relaxed);
    let cleans_up = watched
        && traps
            .own_handler(TrapSignal::Exit)
            .is_some_and(|handler| !handler.command.is_empty());
    if cleans_up || watched && traps.catches_signals() {
        arm()?;
    }
    let handles = |sig: &Signal| {
        let handler = traps.own_handler(TrapSignal::Signal(*sig));
        cleans_up || handler.is_some_and(|handler| !handler.command.is_empty())
    };
    let handled = TRAP_SIGNALS.into_iter().chain([Signal::SIGCONT]);
    super::fork::leave_to_worker(handled.filter(handles).collect());
    // Darwin can leave a stopped worker in its syscall with TERM pending until
    // another signal interrupts it. Catch CONT so resumption is such an event.
    extern "C" fn resume(_: i32) {}
    for sig in TRAP_SIGNALS.into_iter().chain([Signal::SIGCONT]) {
        let ends = cleans_up && sig != Signal::SIGQUIT;
        let handler = traps.own_handler(TrapSignal::Signal(sig));
        let action = if let Some(handler) = handler {
            let disposition = if handler.command.is_empty() {
                SigHandler::SigIgn
            } else {
                SigHandler::Handler(record)
            };
            SigAction::new(disposition, SaFlags::SA_RESTART, SigSet::empty())
        } else if ends {
            let callback = if sig == Signal::SIGCONT { resume } else { end };
            SigAction::new(
                SigHandler::Handler(callback),
                SaFlags::empty(),
                SigSet::empty(),
            )
        } else if let Some(saved) = traps.saved.get(&sig) {
            *saved
        } else {
            continue;
        };
        let handled = handler.is_some();
        // SAFETY: record and end keep to what a signal handler may do. Other dispositions
        // are SIG_IGN or the kernel-provided action we replaced for this signal.
        let old = unsafe { sigaction(sig, &action) }?;
        if handled || ends {
            let first = *traps.saved.entry(sig).or_insert(old);
            // What the shell was started to ignore, it goes on ignoring.
            if !handled && matches!(first.handler(), SigHandler::SigIgn) {
                // SAFETY: this is the action the shell started with.
                unsafe { sigaction(sig, &first) }?;
            }
        } else {
            traps.saved.remove(&sig);
        }
    }
    traps.changed = false;
    Ok(())
}

pub(crate) type Saved = HashMap<Signal, SigAction>;

/// Returns the number of a signal whose handler is still to run.
pub(crate) fn first() -> Option<i32> {
    crate::background::first(PENDING.load(Ordering::Relaxed))
}

pub(crate) fn take() -> impl Iterator<Item = TrapSignal> {
    let mut bits = PENDING.swap(0, Ordering::Relaxed);
    std::iter::from_fn(move || {
        if bits == 0 {
            return None;
        }
        let signum = bits.trailing_zeros() as i32;
        bits &= bits - 1;
        Signal::try_from(signum).ok().map(TrapSignal::Signal)
    })
}
