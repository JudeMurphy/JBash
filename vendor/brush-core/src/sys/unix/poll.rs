//! File descriptor polling utilities for timeout support.

use std::os::fd::BorrowedFd;
use std::time::{Duration, Instant};

use nix::poll::{PollFd, PollFlags, PollTimeout, poll};

use crate::openfiles::OpenFile;

/// Polls an open file for input readability with a timeout.
///
/// Returns `Ok(true)` if data is available for reading, `Ok(false)` if the timeout
/// elapsed without data becoming available.
///
/// For regular files, always returns `Ok(true)` immediately since they're always
/// "ready" (matching bash behavior where `-t` has no effect on regular files).
///
/// # Arguments
///
/// * `file` - The open file to poll.
/// * `timeout` - Maximum time to wait. Use `Duration::ZERO` to check without blocking.
///
/// # Errors
///
/// Returns an error if polling fails or the file descriptor cannot be borrowed.
pub fn poll_for_input(file: &OpenFile, timeout: Duration) -> std::io::Result<bool> {
    let fd = file
        .try_borrow_as_fd()
        .map_err(|e| std::io::Error::other(e.to_string()))?;

    // Regular files are always ready - timeout has no effect (bash behavior).
    if is_regular_file(fd) {
        return Ok(true);
    }

    // Convert timeout to deadline for accurate time tracking across EINTR retries.
    let deadline = if timeout.is_zero() {
        // For zero timeout, use current instant so first check sees zero remaining.
        Some(Instant::now())
    } else {
        Some(Instant::now() + timeout)
    };

    poll_fd_for_input(fd, deadline)
}

/// What a file is to somebody who reads it.
#[cfg(target_os = "macos")]
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// It can go back to a place, and never waits.
    File,
    /// It can't be read.
    Folder,
    /// Such as `/dev/zero`. macOS can't say that one is ready.
    Device,
    /// It has a prompt and settings.
    Terminal,
    /// A pipe with a name.
    Fifo,
    /// A pipe without one.
    Pipe,
    /// Such as a socket.
    Other,
}

/// JBash: a file to read until the time is over or a signal comes, even one that comes just before
/// the read. If that ends the shell, or the time is over, a read fails as
/// [`std::io::ErrorKind::TimedOut`].
#[cfg(target_os = "macos")]
pub struct Input {
    /// The file itself.
    pub file: OpenFile,
    /// What it is.
    pub kind: Kind,
    /// When a read gives up. Files and devices don't.
    pub deadline: Option<Instant>,
    /// From [`crate::Shell::watch_traps`] if the caller runs signal handlers. Then a read that waits
    /// fails as [`Input::TRAPPED`] if one has to run first.
    pub traps: Option<crate::traps::Watch>,
    /// How many bytes have come, so that the next reads don't wait. A shell reads single bytes from
    /// a pipe, and asking before each takes as long as reading it.
    arrived: usize,
    /// The line of an interactive shell that the command is a part of.
    line: Option<u32>,
    /// What a loop that reads all of a pipe has read ahead.
    ahead: Option<std::sync::Arc<crate::hot::Ahead>>,
}

#[cfg(target_os = "macos")]
impl Input {
    /// The system never says this of a read.
    pub const TRAPPED: std::io::ErrorKind = std::io::ErrorKind::ResourceBusy;

    /// Returns nothing if the file has no descriptor.
    pub fn new(file: OpenFile) -> Option<Self> {
        use nix::sys::stat::{SFlag, fstat};

        // A terminal is one file for all three, but only copies of the outputs can be read.
        let file = match file {
            OpenFile::Stdout(_) | OpenFile::Stderr(_) => {
                std::fs::File::from(file.try_clone_to_owned().ok()?).into()
            }
            file => file,
        };
        let fd = file.try_borrow_as_fd().ok()?;
        let stat = fstat(fd).ok()?;
        let is_output = || {
            let mode = nix::fcntl::fcntl(fd, nix::fcntl::FcntlArg::F_GETFL);
            mode.is_ok_and(|mode| mode & nix::libc::O_ACCMODE == nix::libc::O_WRONLY)
        };
        let kind = match SFlag::from_bits_truncate(stat.st_mode) & SFlag::S_IFMT {
            SFlag::S_IFREG => Kind::File,
            SFlag::S_IFDIR => Kind::Folder,
            // A read fails at once, and nothing ever tells of input.
            _ if is_output() => Kind::Device,
            SFlag::S_IFCHR if nix::unistd::isatty(fd).ok()? => Kind::Terminal,
            SFlag::S_IFCHR => Kind::Device,
            // Others are on no volume.
            SFlag::S_IFIFO if stat.st_dev != 0 => Kind::Fifo,
            SFlag::S_IFIFO => Kind::Pipe,
            _ => Kind::Other,
        };
        Some(Self {
            file,
            kind,
            deadline: None,
            traps: None,
            arrived: 0,
            line: None,
            ahead: None,
        })
    }

    /// Ends with the typed line around the command, and uses what the loop around it has read ahead
    /// of this file.
    pub fn go_on(&mut self, params: &crate::ExecutionParameters) {
        self.line = params.line;
        let ahead = params.ahead.as_ref();
        self.ahead = ahead.filter(|ahead| ahead.is_for(&self.file)).cloned();
    }

    /// Returns whether it may have nothing yet.
    pub const fn waits(&self) -> bool {
        !matches!(self.kind, Kind::File | Kind::Folder | Kind::Device)
    }

    /// Returns whether a read has something now, or the end.
    ///
    /// # Errors
    /// Returns the error from borrowing or watching the descriptor.
    pub fn ready(&self) -> std::io::Result<bool> {
        let now = Some(Instant::now());
        Ok(!self.waits() || matches!(wait_for_read(self.fd()?, now, None, self.line)?, Woken::Ready(_)))
    }

    fn fd(&self) -> std::io::Result<BorrowedFd<'_>> {
        let fd = self.file.try_borrow_as_fd();
        fd.map_err(|e| std::io::Error::other(e.to_string()))
    }
}

#[cfg(target_os = "macos")]
impl std::io::Read for Input {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if let Some(ahead) = self.ahead.take() {
            let count = ahead.read(buf, |block| self.read(block));
            self.ahead = Some(ahead);
            return count;
        }
        let watched =
            self.deadline.is_some() || super::pending::wake_fd() >= 0 || self.line.is_some();
        if self.arrived > 0 || !(watched && self.waits()) || buf.is_empty() {
            let count = self.file.read(buf)?;
            self.arrived = self.arrived.saturating_sub(count);
            return Ok(count);
        }
        // Once somebody has read the end of a FIFO, `select` doesn't tell of it again. Whoever still
        // waits after a millisecond asks with a read.
        let soon = Instant::now() + Duration::from_millis(1);
        let asks = self.kind == Kind::Fifo && self.deadline.is_none_or(|end| soon < end);
        let deadline = if asks { Some(soon) } else { self.deadline };
        let mut woken = wait_for_read(self.fd()?, deadline, self.traps.as_ref(), self.line)?;
        if asks && woken == Woken::Over && !super::pending::ending() {
            let file = self.file.clone();
            let read = move || {
                let fd = file.try_borrow_as_fd().map_err(|_| nix::Error::EBADF)?;
                let mut byte = [0];
                nix::unistd::read(fd, &mut byte).map(|count| (count, byte))
            };
            match super::fifo::call(read, self.deadline, self.traps.as_ref())? {
                Ok((count, byte)) => {
                    buf[..count].copy_from_slice(&byte[..count]);
                    return Ok(count);
                }
                Err(other) => woken = other,
            }
        }
        match woken {
            Woken::Ready(arrived) => {
                let count = self.file.read(buf)?;
                // Elsewhere one byte can take more with it: a message, or Ctrl-D.
                if matches!(self.kind, Kind::Fifo | Kind::Pipe) {
                    self.arrived = arrived.saturating_sub(count);
                }
                Ok(count)
            }
            Woken::Over => Err(std::io::ErrorKind::TimedOut.into()),
            Woken::Trapped => Err(Self::TRAPPED.into()),
        }
    }
}

/// Why [`wait_for_read`] has returned.
#[cfg(target_os = "macos")]
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Woken {
    /// There is input, or its end. With how many bytes, if they were there at once.
    Ready(usize),
    /// The time is over, or a signal ends the shell.
    Over,
    /// A signal has come whose handler has to run before the wait goes on.
    Trapped,
}

/// Waits for input or a signal, see [`Input`]. A part of a typed `line` ends with it.
#[cfg(target_os = "macos")]
pub(super) fn wait_for_read(
    input: BorrowedFd<'_>,
    deadline: Option<Instant>,
    traps: Option<&crate::traps::Watch>,
    line: Option<u32>,
) -> std::io::Result<Woken> {
    use super::pending;
    use std::os::fd::AsRawFd as _;

    let (input, wake) = (input.as_raw_fd(), pending::wake_fd());
    // Nothing wakes another thread. Without this it would take what somebody types after Ctrl-C.
    let line = line.filter(|_| wake < 0);
    loop {
        if line.is_some_and(pending::is_over) {
            return Ok(Woken::Over);
        }
        if pending::ending() {
            // Whoever ends the shell must not miss it, if this has taken the notice.
            pending::wake();
            return Ok(Woken::Over);
        }
        // What has arrived comes before the handlers, as in Bash. This is faster than a wait.
        let mut count: i32 = 0;
        // SAFETY: this only fills in the number.
        if unsafe { libc::ioctl(input, libc::FIONREAD, &raw mut count) } == 0 && count > 0 {
            return Ok(Woken::Ready(count.unsigned_abs() as usize));
        }
        if traps.is_some_and(|traps| traps.signal().is_some()) {
            return Ok(Woken::Trapped);
        }
        let left = deadline.map(|end| end.saturating_duration_since(Instant::now()));
        // shortcut: looks every 50 ms, only in parts of a line that somebody typed.
        let most = Duration::from_millis(50);
        let looks = line.is_some() && left.is_none_or(|left| left > most);
        match readable([input, wake], if looks { Some(most) } else { left }) {
            Ok([_, true]) => pending::taken_notice(),
            // It has come after Ctrl-C, for the next line.
            Ok([true, _]) if line.is_some_and(pending::is_over) => {}
            Ok([true, _]) => return Ok(Woken::Ready(0)),
            Ok(_) if looks => {}
            Ok(_) => return Ok(Woken::Over),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
}

/// Waits until one of two descriptors has input or an end. A negative one is none.
#[cfg(target_os = "macos")]
fn readable(fds: [i32; 2], limit: Option<Duration>) -> std::io::Result<[bool; 2]> {
    let ended = |status: i32| match status {
        0.. => Ok(()),
        _ => Err(std::io::Error::last_os_error()),
    };
    // `select` takes numbers up to 1,023. `poll` doesn't know `/dev/tty`, and doesn't tell of the
    // end of a FIFO.
    if fds.iter().any(|fd| *fd >= 1024) {
        let mut watched = fds.map(|fd| libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        });
        let ms = limit.map_or(-1, |limit| {
            i32::try_from(limit.as_millis()).unwrap_or(i32::MAX)
        });
        // SAFETY: both entries are initialized and writable for this synchronous call.
        ended(unsafe { libc::poll(watched.as_mut_ptr(), 2, ms) })?;
        return Ok(watched.map(|one| one.revents != 0));
    }
    // SAFETY: zeros are an empty set.
    let mut set: libc::fd_set = unsafe { std::mem::zeroed() };
    for fd in fds.into_iter().filter(|fd| *fd >= 0) {
        // SAFETY: the set has room for the number.
        unsafe { libc::FD_SET(fd, &raw mut set) };
    }
    let mut limit = limit.map(|limit| libc::timeval {
        // The most that it takes, about three years.
        tv_sec: limit.as_secs().min(100_000_000).cast_signed(),
        tv_usec: limit.subsec_micros().cast_signed(),
    });
    let limit = limit
        .as_mut()
        .map_or(std::ptr::null_mut(), std::ptr::from_mut);
    let none = std::ptr::null_mut();
    // SAFETY: the set and the limit live until the call is over.
    ended(unsafe { libc::select(1024, &raw mut set, none, none, limit) })?;
    // SAFETY: as above.
    Ok(fds.map(|fd| fd >= 0 && unsafe { libc::FD_ISSET(fd, &raw const set) }))
}

/// Polls a file descriptor for input readability with a deadline.
///
/// Returns `Ok(true)` if data is available, `Ok(false)` if deadline passed.
///
/// # Arguments
///
/// * `fd` - File descriptor to poll
/// * `deadline` - Optional deadline; `None` indicates no deadline.
fn poll_fd_for_input(fd: BorrowedFd<'_>, deadline: Option<Instant>) -> std::io::Result<bool> {
    let mut poll_fds = [PollFd::new(fd, PollFlags::POLLIN)];
    let mut first_iteration = true;

    loop {
        // Calculate remaining time on each iteration to handle EINTR correctly.
        let timeout_ms = match deadline {
            Some(d) => {
                let remaining = d.saturating_duration_since(Instant::now());
                // On first iteration, always do at least one poll even with zero timeout.
                // This allows `-t 0` to check if input is immediately available.
                if remaining.is_zero() && !first_iteration {
                    return Ok(false); // Deadline passed after initial poll.
                }
                i32::try_from(remaining.as_millis()).unwrap_or(i32::MAX)
            }
            None => -1, // Block indefinitely.
        };
        first_iteration = false;
        let poll_timeout = PollTimeout::try_from(timeout_ms).unwrap_or(PollTimeout::MAX);

        match poll(&mut poll_fds, poll_timeout) {
            Ok(0) => return Ok(false), // Timeout
            Ok(_) => {
                let revents = poll_fds[0].revents().unwrap_or(PollFlags::empty());
                // POLLIN means data available. POLLHUP/POLLERR without POLLIN means
                // EOF/error - return true so caller reads and gets the proper result.
                return Ok(
                    revents.intersects(PollFlags::POLLIN | PollFlags::POLLHUP | PollFlags::POLLERR)
                );
            }
            Err(nix::errno::Errno::EINTR) => (), // Retry on signal with recalculated timeout.
            Err(e) => return Err(std::io::Error::from_raw_os_error(e as i32)),
        }
    }
}

/// Checks if a file descriptor refers to a regular file.
///
/// Regular files are always "ready" for reading (poll has no effect).
///
/// # Arguments
///
/// * `fd` - File descriptor to check
fn is_regular_file(fd: BorrowedFd<'_>) -> bool {
    match nix::sys::stat::fstat(fd) {
        Ok(stat) => {
            use nix::sys::stat::{SFlag, mode_t};
            // By the whole file type: a socket's, for one, has the regular file's bit set.
            mode_t::try_from(stat.st_mode).is_ok_and(|mode| {
                (SFlag::from_bits_truncate(mode) & SFlag::S_IFMT) == SFlag::S_IFREG
            })
        }
        Err(_) => false,
    }
}

#[cfg(test)]
#[allow(clippy::panic_in_result_fn, reason = "assertions in a fallible test")]
mod tests {
    use std::os::fd::AsFd as _;

    use super::*;

    /// Only a regular file is one: a socket's file type has the regular file's bit set among
    /// others, and a read from one must poll, not take the input to be ready.
    #[test]
    fn only_a_regular_file_is_regular() -> std::io::Result<()> {
        let file = tempfile::tempfile()?;
        assert!(is_regular_file(file.as_fd()));

        let (socket, _other_end) = std::os::unix::net::UnixStream::pair()?;
        assert!(!is_regular_file(socket.as_fd()));

        let (reader, _writer) = std::io::pipe()?;
        assert!(!is_regular_file(reader.as_fd()));
        Ok(())
    }

    /// Polling a socket with nothing to read waits out the timeout, as `read -t` from one does.
    #[test]
    fn a_socket_without_input_times_out() -> std::io::Result<()> {
        let (socket, _other_end) = std::os::unix::net::UnixStream::pair()?;
        let socket: OpenFile = std::fs::File::from(std::os::fd::OwnedFd::from(socket)).into();

        assert!(!poll_for_input(&socket, Duration::from_millis(50))?);
        Ok(())
    }
}
