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

/// Wait for input or an EXIT signal, even if it arrives just before the wait.
///
/// # Errors
/// Returns the error from borrowing or watching the input descriptor.
#[cfg(target_os = "macos")]
pub fn wait_for_read(file: &OpenFile, deadline: Option<Instant>) -> std::io::Result<bool> {
    use std::os::fd::AsRawFd as _;
    let wake = super::pending::wake_fd();
    if wake < 0 && deadline.is_none() {
        return Ok(true);
    }
    let input = file
        .try_borrow_as_fd()
        .map_err(|e| std::io::Error::other(e.to_string()))?
        .as_raw_fd();
    loop {
        if super::pending::ending() {
            return Ok(false);
        }
        let left = deadline.map(|end| end.saturating_duration_since(Instant::now()));
        match readable([input, wake], left) {
            Ok([input, wake]) => return Ok(input && !wake),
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
    if watched[0].revents & libc::POLLNVAL == 0 {
        return Ok(watched.map(|one| one.revents != 0));
    }

    // `/dev/tty` works with `select` only, which takes numbers up to 1,023.
    if fds.iter().any(|fd| *fd >= 1024) {
        return Ok([true, false]);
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
