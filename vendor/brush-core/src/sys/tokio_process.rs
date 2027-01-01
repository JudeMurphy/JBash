//! Process management utilities

use std::{
    process::Stdio,
    sync::{Condvar, Mutex, PoisonError},
};

use futures::FutureExt as _;

use crate::{
    ExecutionResult, ShellFd,
    openfiles::OpenFiles,
    processes::{ChildProcess, LaunchRequest, ProcessGroup},
    sys::{
        commands::{self, CommandExt, CommandFdInjectionExt, CommandFgControlExt},
        pipes,
    },
};

pub(crate) type ProcessId = i32;

/// JBash: a program needs some descriptors of the shell while it starts. When many jobs start one
/// at the same moment, they must not use up the shell's limit.
struct Starting;

static STARTING: Mutex<usize> = Mutex::new(0);
static STARTED: Condvar = Condvar::new();

impl Starting {
    const MOST: usize = 4;

    fn wait() -> Self {
        let count = STARTING.lock().unwrap_or_else(PoisonError::into_inner);
        *STARTED
            .wait_while(count, |count| *count >= Self::MOST)
            .unwrap_or_else(PoisonError::into_inner) += 1;
        Self
    }
}

impl Drop for Starting {
    fn drop(&mut self) {
        *STARTING.lock().unwrap_or_else(PoisonError::into_inner) -= 1;
        STARTED.notify_one();
    }
}

/// Starts a native child process.
///
/// # Arguments
///
/// * `command` - The process to start.
pub(crate) fn spawn(command: LaunchRequest) -> std::io::Result<ChildProcess> {
    #[cfg(target_os = "macos")]
    if command.limits.needs_initial_stack() {
        // Only this thread is in the folder.
        if is_lost(&command) && super::unix::folder::thread_is_apart() {
            return Err(std::io::ErrorKind::NotFound.into());
        }
        let runtime = tokio::runtime::Handle::current();
        return super::unix::fork::on_initial_stack(move || {
            let _entered = runtime.enter();
            spawn_here(command)
        });
    }
    spawn_here(command)
}

/// Whether the program starts where the shell is, as no path leads there.
fn is_lost(command: &LaunchRequest) -> bool {
    command.working_dir == std::path::Path::new(crate::shell::LOST)
}

fn spawn_here(
    #[cfg_attr(not(target_os = "macos"), expect(unused_mut))] mut command: LaunchRequest,
) -> std::io::Result<ChildProcess> {
    let process_group = command.process_group;
    // See `CreateOptions::kill_external_commands_on_drop` (false for ordinary shells).
    let kill_on_drop = command.kill_on_drop;

    let starting = Starting::wait();
    // The standard library starts such a program by `fork`, with a pipe of its own.
    let forks = !matches!(
        process_group,
        ProcessGroup::Inherit
            | ProcessGroup::Join(_)
            | ProcessGroup::New {
                take_foreground: false
            }
    ) || command.open_files.iter_fds().any(|(fd, _)| fd > 2)
        || command.open_files.closed().next().is_some()
        || (0..=2).any(|fd| command.open_files.try_fd(fd).is_none())
        || command.limits.any()
        // Darwin's posix_spawn reports a wrong error for `./program` in another folder.
        || !command.program.is_absolute();
    #[cfg(unix)]
    let forks = forks || command.ignores_sigpipe;
    // SAFETY: this only asks which thread it is.
    #[cfg(target_os = "macos")]
    let quiet = (command.coprocess && !forks && unsafe { nix::libc::pthread_main_np() } == 1)
        .then(super::unix::pending::no_interrupts)
        .flatten();
    #[cfg(target_os = "macos")]
    let forks = {
        command.coprocess &= quiet.is_none();
        forks || command.coprocess
    };
    let mut command = tokio::process::Command::from(compose_std_command(command)?);
    command.kill_on_drop(kill_on_drop);
    let io = super::tasks::enter_io()?;
    let child = if forks {
        #[cfg(target_os = "macos")]
        super::unix::fork::finish_notifications();
        let _alone = pipes::alone();
        command.spawn()?
    } else {
        #[cfg(target_os = "macos")]
        if let Some(before) = quiet {
            let _alone = pipes::alone();
            super::unix::pending::while_ignoring_interrupts(before, || command.spawn())??
        } else {
            let _beside = pipes::beside_others();
            command.spawn()?
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _beside = pipes::beside_others();
            command.spawn()?
        }
    };
    drop(io);
    drop(command);
    drop(starting);

    #[expect(clippy::cast_possible_wrap)]
    let pid = child.id().map(|id| id as ProcessId);
    if pid.is_none() {
        tracing::warn!("could not retrieve pid for child process");
    }

    let pgid = match process_group {
        ProcessGroup::Inherit => None,
        ProcessGroup::Join(pgid) => Some(pgid),
        ProcessGroup::New { .. } | ProcessGroup::NewSession => pid,
    };

    let exited = child
        .wait_with_output()
        .map(|output| output.map(ExecutionResult::from));
    Ok(ChildProcess::from_future(exited).native_child(pid, pgid))
}

/// Replaces the current process with a new one. Returns only if that fails, with
/// the reason why.
///
/// # Arguments
///
/// * `command` - The process to replace the current one with.
pub(crate) fn exec(command: LaunchRequest) -> std::io::Error {
    // The program begins where this thread is, not the process.
    #[cfg(target_os = "macos")]
    if let Err(err) = super::unix::folder::bring_process() {
        return err;
    }
    let files = command.open_files.iter_fds().map(|(fd, _)| fd);
    let files: Vec<_> = files.chain(command.open_files.closed()).collect();
    match compose_std_command(command) {
        Ok(command) => commands::exec(command, files.into_iter()),
        Err(err) => err,
    }
}

/// Composes the `std::process::Command` that starts a process.
fn compose_std_command(command: LaunchRequest) -> std::io::Result<std::process::Command> {
    let mut cmd = std::process::Command::new(command.program);

    // Override argv[0].
    // NOTE: Not supported on all platforms.
    cmd.arg0(command.argv0);
    cmd.args(command.args);
    // JBash: going to a folder that can't be read fails, but staying there does not.
    if command.working_dir != std::path::Path::new(crate::shell::LOST) {
        cmd.current_dir(command.working_dir);
    }
    cmd.env_clear();
    cmd.envs(command.env);

    let mut open_files = command.open_files;
    let mut closed = 0u8;
    cmd.stdin(take_stdio(
        &mut open_files,
        OpenFiles::STDIN_FD,
        &mut closed,
    )?);
    cmd.stdout(take_stdio(
        &mut open_files,
        OpenFiles::STDOUT_FD,
        &mut closed,
    )?);
    cmd.stderr(take_stdio(
        &mut open_files,
        OpenFiles::STDERR_FD,
        &mut closed,
    )?);

    cmd.inject_fds(open_files.iter_fds().map(|(fd, file)| (fd, file.clone())))
        .map_err(std::io::Error::other)?;

    match command.process_group {
        ProcessGroup::Inherit => {}
        ProcessGroup::Join(pgid) => {
            cmd.process_group(pgid);
        }
        ProcessGroup::New { take_foreground } => {
            cmd.process_group(0);
            if take_foreground {
                cmd.take_foreground();
            }
        }
        // setsid() makes a new process group too.
        ProcessGroup::NewSession => cmd.lead_session(),
    }

    #[cfg(target_os = "macos")]
    if command.coprocess {
        // SAFETY: only sigaction and errno conversion in the child before exec.
        unsafe {
            cmd.pre_exec(|| {
                super::unix::pending::ignore_interrupts()?;
                Ok(())
            });
        }
    }

    #[cfg(unix)]
    if command.ignores_sigpipe {
        // SAFETY: signal may be called between fork and exec. The standard library has just set
        // the default, as this process ignores the signal for reasons of its own.
        unsafe {
            cmd.pre_exec(|| {
                libc::signal(libc::SIGPIPE, libc::SIG_IGN);
                Ok(())
            });
        }
    }

    // After the descriptors, which a limit could forbid.
    #[cfg(unix)]
    command.limits.apply(&mut cmd);

    // Keep posix_spawn available for ordinary commands. On explicit closures,
    // release reserved standard descriptors after other child mappings are set.
    #[cfg(unix)]
    let passed: Vec<_> = open_files.closed().collect();
    #[cfg(unix)]
    if closed != 0 || !passed.is_empty() {
        // SAFETY: The child only performs async-signal-safe close calls and
        // captures the error number on failure. No heap or locking operations.
        unsafe {
            cmd.pre_exec(move || {
                for fd in 0..=2 {
                    if closed & (1 << fd) != 0 && libc::close(fd) < 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                }
                for fd in &passed {
                    libc::close(*fd);
                }
                Ok(())
            });
        }
    }
    Ok(cmd)
}

/// Takes the file for standard stream `fd` out of `open_files`, for the process
/// to have as that stream. Reserve closed slots until child setup completes.
fn take_stdio(open_files: &mut OpenFiles, fd: ShellFd, closed: &mut u8) -> std::io::Result<Stdio> {
    match open_files.remove_fd(fd) {
        Some(file) => commands::stdio_for(file),
        None => {
            *closed |= 1 << fd;
            Ok(Stdio::null())
        }
    }
}
