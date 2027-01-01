//! JBash: how often signals have come.

use nix::{errno::Errno, sys::signal::Signal};
use std::sync::atomic::{AtomicI32, Ordering};

/// Returns how often each of the signals has come since the last call, also while this process
/// ignores them. `counts` is the kqueue that counts them, or -1 before the first call.
pub(crate) fn came(counts: &AtomicI32, signals: [Signal; 2]) -> nix::Result<[u32; 2]> {
    // A `kevent` that waits for no time takes 12 µs, this flag makes that 0.2.
    use nix::libc::{
        EV_ADD, EVFILT_SIGNAL, KEVENT_FLAG_IMMEDIATE as NOW, kevent64, kevent64_s, kqueue,
    };
    let mut events = signals.map(|sig| kevent64_s {
        ident: sig as u64,
        filter: EVFILT_SIGNAL,
        flags: EV_ADD,
        fflags: 0,
        data: 0,
        udata: 0,
        ext: [0; 2],
    });
    let mut queue = counts.load(Ordering::Relaxed);
    let (none, always) = (std::ptr::null_mut(), std::ptr::null());
    // SAFETY: the lists are as long as they say, and nobody else uses the descriptor.
    let found = unsafe {
        if queue < 0 {
            // A script may allow itself only a few files, so this one goes where it isn't in the way.
            let low = Errno::result(kqueue())?;
            let high = Errno::result(nix::libc::fcntl(low, nix::libc::F_DUPFD_CLOEXEC, 32));
            nix::libc::close(low);
            queue = high?;
            let added = kevent64(queue, events.as_ptr(), 2, none, 0, NOW, always);
            Errno::result(added)?;
            counts.store(queue, Ordering::Relaxed);
        }
        kevent64(queue, none, 0, events.as_mut_ptr(), 2, NOW, always)
    };
    let mut times = [0; 2];
    for event in events.iter().take(Errno::result(found)? as usize) {
        let at = usize::from(event.ident != signals[0] as u64);
        times[at] = event.data as u32;
    }
    Ok(times)
}
