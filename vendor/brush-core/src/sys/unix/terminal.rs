//! Terminal utilities.

use crate::{error, openfiles, sys, terminal};
use std::{io::IsTerminal, os::fd::AsFd, path::PathBuf};
#[cfg(target_os = "macos")]
use {
    nix::libc,
    std::{
        cell::UnsafeCell,
        os::fd::AsRawFd as _,
        sync::atomic::{AtomicI32, Ordering},
    },
};

/// Terminal configuration.
#[derive(Clone, Debug)]
pub struct Config {
    termios: nix::sys::termios::Termios,
}

impl Config {
    /// Creates a new `Config` from the actual terminal attributes of the terminal associated
    /// with the given file descriptor.
    ///
    /// # Arguments
    ///
    /// * `file` - A reference to the open terminal.
    pub fn from_term(file: &openfiles::OpenFile) -> Result<Self, error::Error> {
        let fd = file.try_borrow_as_fd()?;
        let termios = nix::sys::termios::tcgetattr(fd)?;
        Ok(Self { termios })
    }

    /// Applies the terminal settings to the terminal associated with the given file descriptor.
    ///
    /// # Arguments
    ///
    /// * `file` - A reference to the open terminal.
    pub fn apply_to_term(&self, file: &openfiles::OpenFile) -> Result<(), error::Error> {
        let fd = file.try_borrow_as_fd()?;
        nix::sys::termios::tcsetattr(fd, nix::sys::termios::SetArg::TCSANOW, &self.termios)?;
        Ok(())
    }

    /// Applies the given high-level terminal settings to this configuration. Does not modify any
    /// terminal itself.
    ///
    /// # Arguments
    ///
    /// * `settings` - The high-level terminal settings to apply to this configuration.
    pub fn update(&mut self, settings: &terminal::Settings) {
        if settings.raw_input {
            nix::sys::termios::cfmakeraw(&mut self.termios);
        }

        if let Some(echo_input) = &settings.echo_input {
            if *echo_input {
                self.termios.local_flags |= nix::sys::termios::LocalFlags::ECHO;
            } else {
                use nix::sys::termios::LocalFlags as Local;
                self.termios.local_flags -= Local::ECHO | Local::ECHOK | Local::ECHONL;
            }
        }

        if let Some(line_input) = &settings.line_input {
            if *line_input {
                self.termios.local_flags |= nix::sys::termios::LocalFlags::ICANON;
            } else {
                // JBash: as in Bash each key comes at once and Ctrl-C is a signal, also after a
                // `stty raw` or `stty min 0`.
                use nix::sys::termios::{
                    InputFlags as In, LocalFlags as Local, OutputFlags as Out,
                    SpecialCharacterIndices as At,
                };
                let now = &mut self.termios;
                now.local_flags -= Local::ICANON;
                now.local_flags |= Local::ISIG | Local::IEXTEN;
                now.input_flags |= In::ICRNL;
                now.input_flags -= In::INLCR;
                now.output_flags |= Out::OPOST | Out::ONLCR;
                now.output_flags -= Out::OCRNL | Out::ONOCR | Out::ONLRET;
                now.control_chars[At::VMIN as usize] = 1;
                now.control_chars[At::VTIME as usize] = 0;
            }
        }

        if let Some(interrupt_signals) = &settings.interrupt_signals {
            if *interrupt_signals {
                self.termios.local_flags |= nix::sys::termios::LocalFlags::ISIG;
            } else {
                self.termios.local_flags -= nix::sys::termios::LocalFlags::ISIG;
            }
        }

        if let Some(output_nl_as_nlcr) = &settings.output_nl_as_nlcr {
            if *output_nl_as_nlcr {
                self.termios.output_flags |=
                    nix::sys::termios::OutputFlags::OPOST | nix::sys::termios::OutputFlags::ONLCR;
            } else {
                self.termios.output_flags -= nix::sys::termios::OutputFlags::ONLCR;
            }
        }
    }
}

/// JBash: the settings that a signal puts back before it ends the shell.
#[cfg(target_os = "macos")]
struct Before {
    /// The terminal, or -1.
    fd: AtomicI32,
    settings: UnsafeCell<libc::termios>,
}

// SAFETY: the settings change only while there is no terminal, and handlers read them only if there is one.
#[cfg(target_os = "macos")]
unsafe impl Sync for Before {}

#[cfg(target_os = "macos")]
static BEFORE: Before = Before {
    fd: AtomicI32::new(-1),
    // SAFETY: zeros are valid settings.
    settings: UnsafeCell::new(unsafe { std::mem::zeroed() }),
};

#[cfg(target_os = "macos")]
extern "C" fn put_back_and_end(sig: i32) {
    let fd = BEFORE.fd.load(Ordering::Acquire);
    // SAFETY: a signal handler may call all of these. The signal comes once this one returns.
    unsafe {
        if fd >= 0 {
            libc::tcsetattr(fd, libc::TCSANOW, BEFORE.settings.get());
        }
        libc::signal(sig, libc::SIG_DFL);
        libc::raise(sig);
    }
}

/// Changes what a signal does that ends the shell, where that is the given action.
#[cfg(target_os = "macos")]
fn change_action(from: libc::sighandler_t, to: libc::sighandler_t) {
    for sig in super::pending::TRAP_SIGNALS {
        // SAFETY: zeros are a valid action, and the new one is the default or the handler above.
        unsafe {
            let mut now: libc::sigaction = std::mem::zeroed();
            if libc::sigaction(sig as i32, std::ptr::null(), &raw mut now) == 0
                && now.sa_sigaction == from
            {
                libc::signal(sig as i32, to);
            }
        }
    }
}

/// JBash: until it is dropped, a signal that ends the shell puts the terminal back first.
#[cfg(target_os = "macos")]
pub struct PutBack(());

#[cfg(target_os = "macos")]
impl PutBack {
    /// Returns nothing if a terminal is to be put back already.
    ///
    /// # Arguments
    ///
    /// * `settings` - The settings from before a change.
    /// * `file` - The open terminal.
    pub fn new(settings: &Config, file: &openfiles::OpenFile) -> Option<Self> {
        let fd = file.try_borrow_as_fd().ok()?.as_raw_fd();
        if BEFORE.fd.load(Ordering::Relaxed) >= 0 {
            return None;
        }
        // SAFETY: without a terminal no handler reads them, and only the thread that reads from one gets here.
        unsafe { *BEFORE.settings.get() = settings.termios.clone().into() };
        BEFORE.fd.store(fd, Ordering::Release);
        change_action(libc::SIG_DFL, put_back_and_end as *const () as usize);
        Some(Self(()))
    }
}

#[cfg(target_os = "macos")]
impl Drop for PutBack {
    fn drop(&mut self) {
        change_action(put_back_and_end as *const () as usize, libc::SIG_DFL);
        BEFORE.fd.store(-1, Ordering::Release);
    }
}

/// Get the process ID of this process's parent.
pub fn get_parent_process_id() -> Option<sys::process::ProcessId> {
    Some(nix::unistd::getppid().as_raw())
}

/// Get the process group ID for this process's process group.
pub fn get_process_group_id() -> Option<sys::process::ProcessId> {
    Some(nix::unistd::getpgrp().as_raw())
}

/// Get the foreground process ID of the attached terminal.
pub fn get_foreground_pid() -> Option<sys::process::ProcessId> {
    nix::unistd::tcgetpgrp(std::io::stdin())
        .ok()
        .map(|pgid| pgid.as_raw())
}

/// Move the specified process to the foreground of the attached terminal.
pub fn move_to_foreground(pid: sys::process::ProcessId) -> Result<(), error::Error> {
    nix::unistd::tcsetpgrp(std::io::stdin(), nix::unistd::Pid::from_raw(pid))?;
    Ok(())
}

/// Moves the current process to the foreground of the attached terminal.
// This function needs to return `std::io::Error` so that the OS error code can be recovered.
pub fn move_self_to_foreground() -> Result<(), std::io::Error> {
    if std::io::stdin().is_terminal() {
        let pgid = nix::unistd::getpgid(None)?;

        // TODO(jobs): This sometimes fails with ENOTTY even though we checked that stdin is a
        // terminal. We should investigate why this is happening.
        let _ = nix::unistd::tcsetpgrp(std::io::stdin(), pgid);
    }

    Ok(())
}

/// Tries to get the path of the terminal device associated with the attached terminal.
/// Returns `None` if there is no terminal attached or the lookup failed.
pub fn try_get_terminal_device_path() -> Option<PathBuf> {
    nix::unistd::ttyname(std::io::stdin()).ok()
}

/// Returns the width, in columns, of the terminal associated with the given file.
/// Returns `None` if it isn't a terminal or doesn't report a width.
///
/// # Arguments
///
/// * `file` - A reference to the open terminal.
pub fn get_columns(file: &openfiles::OpenFile) -> Option<usize> {
    let fd = file.try_borrow_as_fd().ok()?;
    let (terminal_size::Width(columns), _) = terminal_size::terminal_size_of(fd)?;
    Some(usize::from(columns))
}
