//! JBash: the file mode mask and the resource limits. The system keeps both for each process, but
//! a subshell is a part of this process. So a change in a subshell stays in its [`Limits`], and
//! only the files it creates and the programs it starts get to see it.

use std::{
    fs::{File, OpenOptions, Permissions},
    io::{self, Read as _, Write as _},
    os::{
        fd::{FromRawFd as _, IntoRawFd as _},
        unix::{
            fs::{OpenOptionsExt as _, PermissionsExt as _},
            process::CommandExt as _,
        },
    },
    path::Path,
    sync::{Mutex, MutexGuard, PoisonError},
};

use nix::libc::{self, c_int, mode_t, rlimit};

/// Every mask this process has had. The last one holds. A job goes on with the one from its start.
static MASKS: Mutex<Vec<mode_t>> = Mutex::new(Vec::new());

/// Returns the masks, at least one. The first call has to come before the first thread, as the
/// system tells the mask only to those who change it.
fn masks() -> MutexGuard<'static, Vec<mode_t>> {
    let mut masks = MASKS.lock().unwrap_or_else(PoisonError::into_inner);
    if masks.is_empty() {
        // SAFETY: always succeeds.
        masks.push(unsafe {
            let mask = libc::umask(0o077);
            libc::umask(mask);
            mask
        });
    }
    masks
}

/// Limits changed in a subshell. The main shell changes the process itself.
#[derive(Clone, Default)]
pub struct Limits {
    /// How many of [`MASKS`] there were when the subshell started, or 0 in the main shell.
    masks: usize,
    mask: Option<mode_t>,
    resources: Vec<(c_int, rlimit)>,
}

impl Limits {
    /// Returns the limits for a subshell.
    pub(crate) fn for_subshell(&self) -> Self {
        let mut limits = self.clone();
        if limits.masks == 0 {
            limits.masks = masks().len();
        }
        limits
    }

    /// Returns the mask, and whether it isn't the one of the process.
    fn effective_mask(&self) -> (mode_t, bool) {
        let masks = masks();
        let process = masks[masks.len() - 1];
        let mask = match self.masks {
            0 => process,
            count => self.mask.unwrap_or(masks[count - 1]),
        };
        (mask, mask != process)
    }

    /// Returns the bits that new files don't get.
    pub fn mask(&self) -> u32 {
        self.effective_mask().0.into()
    }

    /// Sets the bits that new files don't get.
    pub fn set_mask(&mut self, mask: u16) {
        if self.masks > 0 {
            self.mask = Some(mask);
            return;
        }
        let mut masks = masks();
        if masks.last() != Some(&mask) {
            // SAFETY: always succeeds.
            unsafe { libc::umask(mask) };
            masks.push(mask);
        }
    }

    /// Returns a limit, such as `RLIMIT_NOFILE`.
    pub fn get(&self, resource: c_int) -> io::Result<rlimit> {
        match self.resources.iter().find(|own| own.0 == resource) {
            Some(own) => Ok(own.1),
            None => getrlimit(resource),
        }
    }

    /// Returns whether a file can have this number.
    pub(crate) fn allow_number(&self, number: c_int) -> bool {
        self.get(libc::RLIMIT_NOFILE as c_int)
            .is_ok_and(|limit| limit.rlim_cur > number.unsigned_abs().into())
    }

    /// Changes a limit.
    pub fn set(&mut self, resource: c_int, limit: rlimit) -> io::Result<()> {
        if self.masks == 0 {
            // Inherit the limit even across jobs that fork on a different thread.
            #[cfg(target_os = "macos")]
            if resource == libc::RLIMIT_STACK as c_int {
                return super::fork::on_initial_stack(move || setrlimit(resource, limit));
            }
            // The shell starts background programs with a descriptor above 31.
            #[cfg(target_os = "macos")]
            if resource == libc::RLIMIT_NOFILE as c_int && limit.rlim_cur <= 32 {
                super::pending::count_interrupts();
            }
            return setrlimit(resource, limit);
        }
        let mut resources = self.resources.clone();
        resources.retain(|own| own.0 != resource);
        let before = self.get(resource)?;
        resources.push((resource, before));
        // Only the system knows what it allows, and it may choose another value.
        let probe = move || {
            in_child(|| {
                for (resource, limit) in &resources {
                    setrlimit(*resource, *limit)?;
                }
                setrlimit(resource, limit)?;
                getrlimit(resource)
            })
        };
        #[cfg(target_os = "macos")]
        let probe = || super::fork::on_initial_stack(probe);
        let limit = probe()?;
        self.resources.retain(|own| own.0 != resource);
        self.resources.push((resource, limit));
        Ok(())
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn needs_initial_stack(&self) -> bool {
        self.resources
            .iter()
            .any(|own| own.0 == libc::RLIMIT_STACK as c_int)
            && super::fork::has_initial_stack()
    }

    /// Returns whether files that the shell writes may grow as large as those of the process.
    pub(crate) fn same_file_size(&self) -> bool {
        self.resources
            .iter()
            .all(|own| own.0 != libc::RLIMIT_FSIZE as c_int)
    }

    /// Opens a file. A new one gets the mode that this shell's mask leaves.
    pub(crate) fn open(&self, options: &OpenOptions, path: &Path) -> io::Result<File> {
        let (mask, own) = self.effective_mask();
        if !own {
            return options.open(path);
        }
        let mode = 0o666 & !u32::from(mask);
        let mut options = options.clone();
        options.mode(mode);
        // The mask of the process still holds, so the bits that it takes away come after.
        if let Ok(file) = options.clone().create_new(true).open(path) {
            file.set_permissions(Permissions::from_mode(mode))?;
            return Ok(file);
        }
        options.open(path)
    }

    /// Returns whether a program needs [`Self::apply`].
    pub(crate) fn any(&self) -> bool {
        !self.resources.is_empty() || self.effective_mask().1
    }

    /// Makes a program start with these limits.
    pub(crate) fn apply(self, command: &mut std::process::Command) {
        if !self.any() {
            return;
        }
        let mask = Some(self.effective_mask()).filter(|mask| mask.1);
        // SAFETY: the child makes only async-signal-safe calls, and allocates nothing.
        unsafe {
            command.pre_exec(move || {
                if let Some((mask, _)) = mask {
                    libc::umask(mask);
                }
                self.resources
                    .iter()
                    .try_for_each(|(resource, limit)| setrlimit(*resource, *limit))
            });
        }
    }
}

fn getrlimit(resource: c_int) -> io::Result<rlimit> {
    let mut limit = rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: the pointer is valid during the call.
    match unsafe { libc::getrlimit(resource as _, &raw mut limit) } {
        0 => Ok(limit),
        _ => Err(io::Error::last_os_error()),
    }
}

fn setrlimit(resource: c_int, limit: rlimit) -> io::Result<()> {
    // SAFETY: the pointer is valid during the call.
    match unsafe { libc::setrlimit(resource as _, &raw const limit) } {
        0 => Ok(()),
        _ => Err(io::Error::last_os_error()),
    }
}

/// Runs a function that only makes async-signal-safe calls in a process of its own.
fn in_child(function: impl FnOnce() -> io::Result<rlimit>) -> io::Result<rlimit> {
    let (mut reader, writer) = crate::sys::pipes::pipe()?;
    let writer = writer.into_raw_fd();
    // SAFETY: the descriptor is ours, and this process or the child closes it once.
    let mut writer = unsafe { File::from_raw_fd(writer) };
    // SAFETY: the child only makes system calls, and ends without running any destructor.
    let pid = unsafe { libc::fork() };
    if pid == 0 {
        let [code, soft, hard] = match function() {
            Ok(limit) => [0, limit.rlim_cur, limit.rlim_max],
            Err(err) => [err.raw_os_error().unwrap_or(libc::EINVAL) as u64, 0, 0],
        }
        .map(u64::to_ne_bytes);
        for part in [code, soft, hard] {
            let _ = writer.write_all(&part);
        }
        // SAFETY: ends the child at once.
        unsafe { libc::_exit(0) };
    }
    drop(writer);
    if pid < 0 {
        return Err(io::Error::last_os_error());
    }
    let mut parts = [[0; 8]; 3];
    let read = parts.iter_mut().try_for_each(|p| reader.read_exact(p));
    // SAFETY: the child is ours, and nobody else waits for it.
    unsafe {
        while libc::waitpid(pid, std::ptr::null_mut(), 0) < 0
            && io::Error::last_os_error().kind() == io::ErrorKind::Interrupted
        {}
    }
    read?;
    let [code, rlim_cur, rlim_max] = parts.map(u64::from_ne_bytes);
    match code {
        0 => Ok(rlimit { rlim_cur, rlim_max }),
        code => Err(io::Error::from_raw_os_error(code as i32)),
    }
}
