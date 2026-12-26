//! Anonymous pipes backed by the operating system.

use std::sync::{PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard};

pub use std::io::{PipeReader, PipeWriter};

/// JBash: Darwin can't make a pipe that programs don't inherit. It takes a second call to say
/// so, and a program that another job starts in between keeps the pipe open until it ends. So
/// programs start side by side, but not while somebody makes a pipe.
static STARTS: RwLock<()> = RwLock::new(());

/// Creates a pipe that programs don't inherit.
pub fn pipe() -> std::io::Result<(PipeReader, PipeWriter)> {
    let _alone = alone();
    std::io::pipe()
}

/// Keeps others from making a pipe while a program starts.
pub(crate) fn beside_others() -> RwLockReadGuard<'static, ()> {
    STARTS.read().unwrap_or_else(PoisonError::into_inner)
}

/// Keeps others from starting a program, too.
pub(crate) fn alone() -> RwLockWriteGuard<'static, ()> {
    STARTS.write().unwrap_or_else(PoisonError::into_inner)
}
