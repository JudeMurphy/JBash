//! JBash: all shells of this Mac take turns when they start programs.
//!
//! macOS starts twelve programs at the same moment as fast as thirty. With more it is busy with
//! its own locks. 240 programs took 1.6 s at once and 0.08 s in turns.

use std::{
    fs::{File, TryLockError},
    os::fd::AsRawFd as _,
    sync::{
        Mutex, MutexGuard, PoisonError,
        atomic::{AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use nix::sys::resource::{Resource, getrlimit};

/// One program starts for each. Every Mac has these folders, everybody can open them, which is
/// cheaper than opening a file, and nobody else locks them.
const PLACES: [&str; 12] = [
    "/bin",
    "/sbin",
    "/usr",
    "/usr/bin",
    "/usr/lib",
    "/usr/libexec",
    "/usr/sbin",
    "/usr/share",
    "/System",
    "/System/Applications",
    "/System/Library",
    "/System/Volumes",
];
/// Who waits looks at so many of them.
const TRIES: usize = 4;
/// A program that hangs while it starts keeps its place. Nobody waits longer for it.
const PATIENCE: Duration = Duration::from_millis(100);
/// Who has waited in vain starts programs without turns for so long.
const WITHOUT: Duration = Duration::from_secs(1);
/// The start itself needs descriptors, too. A turn never takes one of the last.
const SPARE: u64 = 32;

/// Open places without a lock. Opening one takes longer than all the rest.
static KEPT: Mutex<Vec<File>> = Mutex::new(vec![]);

fn kept() -> MutexGuard<'static, Vec<File>> {
    KEPT.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A new process shares the open files of the old one, and a lock would count for both.
pub(super) fn forget() {
    kept().clear();
}

/// Lasts until it is dropped. After a wait in vain the program starts without one.
pub(crate) struct Turn(Option<File>);

impl Turn {
    pub(crate) fn wait() -> Self {
        Self(take())
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        if let Some(place) = self.0.take()
            && place.unlock().is_ok()
        {
            kept().push(place);
        }
    }
}

fn take() -> Option<File> {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    static IN_VAIN: Mutex<Option<Instant>> = Mutex::new(None);
    let (limit, _) = getrlimit(Resource::RLIMIT_NOFILE).ok()?;
    let next = NEXT.fetch_add(1, Ordering::Relaxed);
    let next = next.wrapping_add(std::process::id() as usize);
    let mut old = kept().pop();
    let mut opened = Vec::with_capacity(TRIES);
    for i in 0..TRIES {
        let open = || File::open(PLACES[next.wrapping_add(i) % PLACES.len()]).ok();
        let place = old.take().or_else(open)?;
        if place.as_raw_fd() as u64 + SPARE > limit {
            forget();
            return None;
        }
        match place.try_lock() {
            Ok(()) => return Some(place),
            Err(TryLockError::WouldBlock) => opened.push(place),
            Err(TryLockError::Error(_)) => return None,
        }
    }
    let in_vain = || IN_VAIN.lock().unwrap_or_else(PoisonError::into_inner);
    if in_vain().is_some_and(|time| time.elapsed() < WITHOUT) {
        return None;
    }
    let start = Instant::now();
    // A shorter pause costs more than it brings.
    let mut pause = Duration::from_micros(50);
    while start.elapsed() < PATIENCE {
        thread::sleep(pause);
        pause = (pause * 2).min(Duration::from_millis(1));
        if let Some(i) = opened.iter().position(|place| place.try_lock().is_ok()) {
            return Some(opened.swap_remove(i));
        }
    }
    *in_vain() = Some(Instant::now());
    None
}
