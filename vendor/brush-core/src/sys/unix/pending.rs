//! JBash Darwin signal delivery. Only the main shell owns process dispositions.
use crate::{
    error,
    traps::{TrapHandlerConfig, TrapSignal},
};
use nix::sys::signal::{SaFlags, SigAction, SigHandler, SigSet, Signal, sigaction};
use std::{
    collections::HashMap,
    sync::atomic::{AtomicU32, Ordering},
};

static PENDING: AtomicU32 = AtomicU32::new(0);

extern "C" fn record(sig: i32) {
    PENDING.fetch_or(1u32.wrapping_shl(sig as u32), Ordering::Relaxed);
}

pub(crate) fn update(traps: &mut TrapHandlerConfig) -> Result<(), error::Error> {
    use Signal::*;
    for sig in [SIGHUP, SIGINT, SIGTERM, SIGUSR1, SIGUSR2, SIGALRM, SIGQUIT] {
        let handler = traps.get_handler(TrapSignal::Signal(sig));
        let action = if let Some(handler) = handler {
            let disposition = if handler.command.is_empty() {
                SigHandler::SigIgn
            } else {
                SigHandler::Handler(record)
            };
            SigAction::new(disposition, SaFlags::SA_RESTART, SigSet::empty())
        } else if let Some(saved) = traps.saved.get(&sig) {
            *saved
        } else {
            continue;
        };
        // SAFETY: record only sets a bit in a lock-free atomic. Other dispositions
        // are SIG_IGN or the kernel-provided action we replaced for this signal.
        let old = unsafe { sigaction(sig, &action) }?;
        if handler.is_some() {
            traps.saved.entry(sig).or_insert(old);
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
