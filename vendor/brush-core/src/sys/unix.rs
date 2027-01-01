pub mod async_pipe;
pub(crate) mod commands;
pub(crate) mod env;
pub mod fd;
#[cfg(target_os = "macos")]
pub(crate) mod fifo;
pub mod fs;
pub mod input;
pub mod limits;
pub use crate::sys::os_pipes as pipes;
#[cfg(target_os = "macos")]
pub(crate) mod folder;
#[cfg(target_os = "macos")]
pub(crate) mod fork;
pub(crate) mod network;
#[cfg(target_os = "macos")]
pub(crate) mod pending;
#[cfg(target_os = "macos")]
mod signal_counts;
pub mod poll;
use crate::error;
pub use crate::sys::tokio_process as process;
pub mod resource;
pub mod signal;
pub(crate) use crate::sys::tokio_tasks as tasks;
pub mod terminal;
pub(crate) mod users;

/// Platform-specific errors.
#[derive(Debug, thiserror::Error)]
pub enum PlatformError {
    /// A system error occurred.
    #[error("system error: {0}")]
    ErrnoError(#[from] nix::errno::Errno),
}

impl From<nix::errno::Errno> for error::ErrorKind {
    fn from(err: nix::errno::Errno) -> Self {
        PlatformError::ErrnoError(err).into()
    }
}
