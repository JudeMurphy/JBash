//! Command execution utilities.

pub use std::os::unix::process::CommandExt;
pub use std::os::unix::process::ExitStatusExt;

use command_fds::{CommandFdExt, FdMapping};
use std::{
    ffi::OsStr,
    io::Read as _,
    os::{fd::AsRawFd as _, unix::ffi::OsStrExt as _},
    path::Path,
};

use crate::ShellFd;
use crate::error;
use crate::openfiles;

/// Replaces the current process with `command`. Returns only if that fails, with
/// the reason why.
pub(crate) fn exec(
    mut command: std::process::Command,
    files: impl Iterator<Item = ShellFd>,
) -> std::io::Error {
    // JBash: the standard library gives this process the files of the program and the default for
    // SIGPIPE before it starts it. When that fails, a shell with `execfail` goes on with its own.
    let files: Vec<_> = files.chain(0..=2).collect();
    // One of them can take the number of a socket through which the shell learns of signals. What
    // waits for it is lost then, so look first.
    if files.iter().any(|fd| *fd > 2) {
        let folder = command.get_current_dir().unwrap_or(Path::new("."));
        if let Err(err) = can_start(folder, command.get_program().as_ref()) {
            return err;
        }
    }
    let above = files.iter().max().map_or(10, |last| last + 1).max(10);
    // SAFETY: fcntl only reads flags and makes copies here.
    let own = files.into_iter().map(|fd| unsafe {
        let copy = libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, above);
        (fd, copy, libc::fcntl(fd, libc::F_GETFD))
    });
    let own: Vec<_> = own.collect();
    #[cfg(target_os = "macos")]
    let failed = super::fork::during_exec(move || CommandExt::exec(&mut command));
    #[cfg(not(target_os = "macos"))]
    let failed = CommandExt::exec(&mut command);
    // SAFETY: this closes only the copies, and what was closed before.
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_IGN);
        for (fd, copy, flags) in own {
            if copy >= 0 {
                libc::dup2(copy, fd);
                libc::fcntl(fd, libc::F_SETFD, flags);
                libc::close(copy);
            } else if flags < 0 {
                libc::close(fd);
            }
        }
    }
    failed
}

/// Returns why the system would not start this program, as far as its file and that of its
/// interpreter tell. Arguments that are too long, another kind of processor, a damaged program, too
/// little memory and what a sandbox forbids only show when it starts.
fn can_start(folder: &Path, program: &Path) -> std::io::Result<()> {
    let mut program = folder.join(program);
    for interpreted in [false, true] {
        if !program.metadata()?.is_file() {
            return Err(std::io::Error::from_raw_os_error(libc::EACCES));
        }
        nix::unistd::access(&program, nix::unistd::AccessFlags::X_OK)?;
        // As much of it as macOS looks at. A program need not be readable.
        let mut start = [0; 512];
        let read = std::fs::File::open(&program).and_then(|mut file| file.read(&mut start));
        let line = read.ok().and_then(|n| start[..n].strip_prefix(b"#!"));
        // Without an end of this line there is no interpreter, and the shell runs the file.
        let line = line.and_then(|line| {
            let end = line.iter().position(|b| b"\n#".contains(b))?;
            Some(&line[..end])
        });
        let mut words = line.into_iter().flat_map(|line| line.split(|b| b" \t".contains(b)));
        // The interpreter of an interpreter doesn't count.
        match words.find(|word| !word.is_empty()) {
            Some(name) if !interpreted => program = folder.join(OsStr::from_bytes(name)),
            _ => break,
        }
    }
    Ok(())
}

/// Returns the standard stream for a process to have `file` as: the shell's own
/// output streams as they are, and any other file as a duplicate of its descriptor,
/// so that the shell's stdin can be an output stream of the process's (e.g., for
/// `>&0`), and a custom stream the process's too.
pub(crate) fn stdio_for(file: openfiles::OpenFile) -> std::io::Result<std::process::Stdio> {
    match file {
        openfiles::OpenFile::Stdout(s) => Ok(s.into()),
        openfiles::OpenFile::Stderr(s) => Ok(s.into()),
        file => Ok(file
            .try_clone_to_owned()
            .map_err(std::io::Error::other)?
            .into()),
    }
}

/// Extension trait for injecting file descriptors into commands.
pub trait CommandFdInjectionExt {
    /// Injects the given open files as file descriptors into the command.
    ///
    /// # Arguments
    ///
    /// * `open_files` - A mapping of child file descriptors to open files.
    fn inject_fds(
        &mut self,
        open_files: impl Iterator<Item = (ShellFd, openfiles::OpenFile)>,
    ) -> Result<(), error::Error>;
}

impl CommandFdInjectionExt for std::process::Command {
    fn inject_fds(
        &mut self,
        open_files: impl Iterator<Item = (ShellFd, openfiles::OpenFile)>,
    ) -> Result<(), error::Error> {
        let fd_mappings: Vec<FdMapping> = open_files
            .map(|(child_fd, open_file)| -> Result<FdMapping, error::Error> {
                let parent_fd = open_file.try_clone_to_owned()?;
                Ok(FdMapping {
                    child_fd,
                    parent_fd,
                })
            })
            .collect::<Result<Vec<_>, _>>()?;

        // JBash: an empty pre_exec hook would prevent posix_spawn on Darwin.
        if fd_mappings.is_empty() {
            return Ok(());
        }

        // JBash: a number that the system doesn't allow, such as after `ulimit -n`, would end the
        // new process with a panic. So ask for it first.
        if let Some(last) = fd_mappings.iter().max_by_key(|one| one.child_fd) {
            let (file, number) = (last.parent_fd.as_raw_fd(), last.child_fd);
            // SAFETY: the child makes only system calls and closes only its copy.
            unsafe {
                self.pre_exec(move || {
                    let copy = libc::fcntl(file, libc::F_DUPFD_CLOEXEC, number);
                    if copy >= 0 {
                        libc::close(copy);
                    } else if std::io::Error::last_os_error().raw_os_error() == Some(libc::EINVAL) {
                        return Err(std::io::Error::from_raw_os_error(libc::EBADF));
                    }
                    Ok(())
                });
            }
        }

        self.fd_mappings(fd_mappings)
            .map_err(|_e| error::ErrorKind::ChildCreationFailure)?;

        Ok(())
    }
}

/// Extension trait for arranging for commands to take the foreground.
pub trait CommandFgControlExt {
    /// Arranges for the command to take the foreground when it is executed.
    fn take_foreground(&mut self);
    /// Arranges for the command to become a session leader when it is executed.
    fn lead_session(&mut self);
}

impl CommandFgControlExt for std::process::Command {
    fn take_foreground(&mut self) {
        // SAFETY:
        // This arranges for a provided function to run in the context of
        // the forked process before it exec's the target command. In general,
        // rust can't guarantee safety of code running in such a context.
        unsafe {
            self.pre_exec(pre_exec_take_foreground);
        }
    }

    fn lead_session(&mut self) {
        // SAFETY:
        // This arranges for a provided function to run in the context of
        // the forked process before it exec's the target command. In general,
        // rust can't guarantee safety of code running in such a context.
        unsafe {
            self.pre_exec(pre_exec_lead_session);
        }
    }
}

fn pre_exec_take_foreground() -> Result<(), std::io::Error> {
    use crate::sys;
    use nix::libc;

    // JBash: the handlers of the shell last until the program starts, and would take its keys.
    for signal in [libc::SIGINT, libc::SIGQUIT, libc::SIGTSTP] {
        // SAFETY: both only change what this new process does with a signal.
        unsafe {
            if libc::signal(signal, libc::SIG_DFL) == libc::SIG_IGN {
                libc::signal(signal, libc::SIG_IGN);
            }
        }
    }

    sys::terminal::move_self_to_foreground()?;
    Ok(())
}

fn pre_exec_lead_session() -> Result<(), std::io::Error> {
    if let Err(e) = nix::unistd::setsid() {
        return Err(std::io::Error::other(format!(
            "failed to become session leader: {e}"
        )));
    }

    #[cfg(not(target_os = "macos"))]
    let control = libc::TIOCSCTTY;
    #[cfg(target_os = "macos")]
    let control: u64 = libc::TIOCSCTTY.into();

    // SAFETY:
    // This is calling a libc function to set the controlling terminal.
    let result = unsafe { libc::ioctl(0, control, 0) };
    if result != 0 {
        return Err(std::io::Error::other("failed to set controlling terminal"));
    }

    Ok(())
}
