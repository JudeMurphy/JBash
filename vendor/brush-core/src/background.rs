//! JBash: shell code in the background, such as `( … ) &`. It runs as a task of this process,
//! so it has no process ID. It gets a number that no process can have instead, under which
//! `wait` and `kill` find it.

use std::sync::{
    Arc, Mutex, PoisonError,
    atomic::{AtomicI32, AtomicU32, Ordering::Relaxed},
};

use futures::task::AtomicWaker;

use crate::{error, sys::process::ProcessId, traps::TrapSignal};

/// Above every process ID: Darwin ends at 99,999 and Linux at 4,194,304.
const FIRST: ProcessId = 5_000_000;

static RUNNING: Mutex<Vec<Arc<Background>>> = Mutex::new(Vec::new());

/// Shell code that runs in the background.
pub(crate) struct Background {
    pub(crate) pid: ProcessId,
    /// The signal that ends it, or 0.
    end: AtomicI32,
    caught: AtomicU32,
    ignored: AtomicU32,
    pending: AtomicU32,
    waker: AtomicWaker,
}

/// Forgets the number when the code ends.
pub(crate) struct Running(pub(crate) Arc<Background>);

impl Drop for Running {
    fn drop(&mut self) {
        running().retain(|other| !Arc::ptr_eq(other, &self.0));
    }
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

pub(crate) fn start() -> Running {
    let mut ignored = 0;
    // As in Bash, whoever interrupts the shell doesn't mean its background jobs.
    for name in ["INT", "QUIT"] {
        ignored |= TrapSignal::try_from(name).map_or(0, bit);
    }
    let background = Arc::new(Background {
        pid: number(),
        end: AtomicI32::new(0),
        caught: AtomicU32::new(0),
        ignored: AtomicU32::new(ignored),
        pending: AtomicU32::new(0),
        waker: AtomicWaker::new(),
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
        let (mut caught, mut ignored) = (0, 0);
        for (signal, handler) in traps.iter_handlers() {
            let bit = bit(signal);
            if handler.command.is_empty() {
                ignored |= bit;
            } else if !traps.is_inherited(signal) {
                caught |= bit;
            }
        }
        self.caught.store(caught, Relaxed);
        // What was ignored from the start stays so, until it gets a handler.
        self.ignored.fetch_or(ignored, Relaxed);
        self.ignored.fetch_and(!caught, Relaxed);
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
