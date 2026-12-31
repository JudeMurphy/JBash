//! JBash: where a shell is, beside the path of that folder.
//!
//! A folder that is deleted or gets another name keeps who is in it. In Bash programs still start
//! there, and `cd ..` leads out. No path leads to such a folder, only a process or a thread can be
//! in it. So the first shell of a process takes the process along with `cd`, a subshell its thread.

use std::{
    cell::Cell,
    ffi::{CString, c_char, c_int},
    fs::{File, Metadata},
    io,
    os::{
        fd::AsRawFd as _,
        unix::{
            ffi::OsStrExt as _,
            fs::{MetadataExt as _, OpenOptionsExt as _},
        },
    },
    path::Path,
    sync::{
        Arc, OnceLock,
        atomic::{
            AtomicBool, AtomicU64,
            Ordering::{Relaxed, SeqCst},
        },
    },
};

use futures::FutureExt as _;
use nix::libc;

unsafe extern "C" {
    // A program that this thread starts begins in the folder of the thread.
    fn pthread_chdir_np(path: *const c_char) -> c_int;
    fn pthread_fchdir_np(fd: c_int) -> c_int;
}

/// The folder in which the process starts. Each move gives the next number.
const START: u64 = 1;
static LAST: AtomicU64 = AtomicU64::new(START);
/// The folder in which the process is now.
static PROCESS: AtomicU64 = AtomicU64::new(START);
/// Stands for the folder of a process on its way.
const MOVING: u64 = u64::MAX;

std::thread_local! {
    /// The folder in which this thread is, if it isn't that of the process.
    static THREAD: Cell<Option<u64>> = const { Cell::new(None) };
}

/// How many programs and jobs have started and how many of them have ended. Each may delete a folder
/// or give it another name.
static STARTED: AtomicU64 = AtomicU64::new(0);
static ENDED: AtomicU64 = AtomicU64::new(0);

/// Notes that a program or a job has started, and later that it has ended.
///
/// # Arguments
///
/// * `end` - Waits for its end.
pub(crate) fn watch<T>(end: impl Future<Output = T>) -> impl Future<Output = T> {
    STARTED.fetch_add(1, SeqCst);
    end.inspect(|_| {
        ENDED.fetch_add(1, SeqCst);
    })
}

/// Returns whether this thread has left the folder of the process.
pub(crate) fn thread_is_apart() -> bool {
    THREAD.get().is_some()
}

/// Takes the process along to the folder of this thread, for a program that takes its place.
pub(crate) fn bring_process() -> io::Result<()> {
    if let Some(number) = THREAD.get() {
        nix::unistd::fchdir(open_here()?)?;
        PROCESS.store(number, SeqCst);
        follow_process();
    }
    Ok(())
}

/// Runs something that takes this thread elsewhere and leaves it in the folder of the process.
pub(crate) fn return_after<T>(run: impl FnOnce() -> T) -> T {
    let back = thread_is_apart().then(open_here);
    let result = run();
    // SAFETY: the file is open.
    let there = |back: File| unsafe { pthread_fchdir_np(back.as_raw_fd()) } == 0;
    if back.is_some_and(|back| !back.is_ok_and(there)) {
        follow_process();
    }
    result
}

/// Takes this thread back when the shell that ran on it meanwhile has ended. Otherwise a disk to
/// which that shell went would stay in use.
#[derive(Default)]
pub(crate) struct Stay(Option<Folder>);

impl Drop for Stay {
    fn drop(&mut self) {
        if !self.0.as_ref().is_some_and(|folder| folder.is_here(false)) {
            follow_process();
        }
    }
}

/// What a shell knows about its folder. By default it isn't in it.
#[derive(Default)]
pub(crate) struct Folder {
    number: u64,
    /// How many programs had ended when the shell last looked for the path.
    looked: AtomicU64,
    shared: Arc<Shared>,
}

/// What all shells in a folder know about it.
#[derive(Default)]
struct Shared {
    /// The folder itself, which leads a thread there that is elsewhere. Without the right to search it
    /// nobody can open it or go there. Then the process stays.
    open: OnceLock<Option<File>>,
    /// Whether its path has turned out to lead nowhere or elsewhere, so that names lead from where the
    /// shells are.
    lost: AtomicBool,
    /// Which folder it is, once somebody had to know. Its path may lead to another one by now, where a
    /// `rm` would delete the wrong files.
    id: OnceLock<(u64, u64)>,
}

impl Clone for Folder {
    fn clone(&self) -> Self {
        // Only this thread is here. A subshell may get another one.
        if thread_is_apart() {
            self.hold();
        }
        Self {
            number: self.number,
            looked: self.looked.load(Relaxed).into(),
            shared: Arc::clone(&self.shared),
        }
    }
}

impl Folder {
    /// Returns the folder to which this thread or the process has just gone.
    fn new(number: u64) -> Self {
        let folder = Self {
            number,
            looked: ENDED.load(SeqCst).into(),
            shared: Arc::default(),
        };
        if cfg!(debug_assertions) {
            folder.which();
        }
        folder
    }

    /// Returns the folder in which the process starts.
    pub(crate) fn start() -> Self {
        Self::new(START)
    }

    /// Goes from here to another folder.
    ///
    /// # Arguments
    ///
    /// * `path` - The path of the folder. It may lead from this one.
    /// * `leads` - Whether the shell takes the process along, not only this thread.
    pub(crate) fn enter(&self, path: &Path, leads: bool) -> io::Result<Self> {
        let path = CString::new(path.as_os_str().as_bytes())?;
        let next = |failed: c_int| {
            if failed != 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(LAST.fetch_add(1, Relaxed) + 1)
        };
        // It stays for subshells on other threads that are here only along with it. Others find the
        // folder by the file.
        let leads_here = |folder: &File| {
            let search = nix::unistd::AccessFlags::X_OK;
            nix::unistd::faccessat(folder, ".", search, nix::fcntl::AtFlags::empty()).is_ok()
        };
        let is_free = || {
            PROCESS.load(SeqCst) == self.number
                && (Arc::strong_count(&self.shared) == 1
                    || matches!(self.hold(), Some(Some(folder)) if leads_here(folder)))
        };
        if !leads || !is_free() {
            // SAFETY: this only reads the path, which ends with a zero.
            let number = next(unsafe { pthread_chdir_np(path.as_ptr()) })?;
            THREAD.set(Some(number));
            return Ok(Self::new(number));
        }
        let before = PROCESS.swap(MOVING, SeqCst);
        // SAFETY: as above.
        let moved = next(unsafe { libc::chdir(path.as_ptr()) });
        PROCESS.store(*moved.as_ref().unwrap_or(&before), SeqCst);
        let number = moved?;
        follow_process();
        Ok(Self::new(number))
    }

    /// Returns whether names without a path lead from this folder in this thread. If it is elsewhere
    /// it goes there, as long as the folder can be found.
    ///
    /// # Arguments
    ///
    /// * `leads` - Whether the shell takes the process along. Others can't rely on where that is.
    pub(crate) fn is_here(&self, leads: bool) -> bool {
        let along = || {
            let here = PROCESS.load(SeqCst) == self.number;
            if here {
                follow_process();
            }
            here
        };
        let by_file = |folder: &File| {
            // SAFETY: the file is open.
            let here = unsafe { pthread_fchdir_np(folder.as_raw_fd()) } == 0;
            if here {
                THREAD.set(Some(self.number));
            }
            here
        };
        let here = THREAD.get() == Some(self.number)
            || leads && along()
            || match self.hold() {
                Some(folder) => folder.as_ref().is_some_and(by_file) || along(),
                None => false,
            };
        debug_assert!(!here || self.is_same());
        here
    }

    /// Returns whether this thread is in this folder and stays there.
    ///
    /// # Arguments
    ///
    /// * `leads` - Whether the shell takes the process along. Others can't rely on where that is.
    pub(crate) fn has_thread(&self, leads: bool) -> bool {
        let here = THREAD.get().map_or_else(
            || leads && PROCESS.load(SeqCst) == self.number,
            |number| number == self.number,
        );
        debug_assert!(!here || self.is_same());
        here
    }

    /// Returns whether this thread is where it is thought to be.
    fn is_same(&self) -> bool {
        self.which().zip(id_here()).is_none_or(|(a, b)| a == b)
    }

    /// Returns whether a path leads to this folder, or `None` if it leads nowhere. As long as nobody
    /// can tell which one this is, every folder will do.
    pub(crate) fn is_at(&self, path: impl AsRef<Path>) -> Option<bool> {
        let there = id(path.as_ref().metadata())?;
        Some(self.which().is_none_or(|here| here == there))
    }

    /// Returns the device and the number of this folder if this thread can tell.
    fn which(&self) -> Option<(u64, u64)> {
        if self.shared.id.get().is_none() {
            let found = match self.shared.open.get() {
                Some(Some(folder)) => id(folder.metadata()),
                _ => self.if_here(id_here()).flatten(),
            };
            if let Some(found) = found {
                let _ = self.shared.id.set(found);
            }
        }
        self.shared.id.get().copied()
    }

    /// Returns what was found where this thread is, if that is this folder and the process hasn't
    /// gone on since.
    fn if_here<T>(&self, found: T) -> Option<T> {
        let there = THREAD.get().unwrap_or_else(|| PROCESS.load(SeqCst));
        (there == self.number).then_some(found)
    }

    /// Notes in the process of a job where it is, for the first shell there. The one that started the
    /// job goes on beside it, also with folders.
    pub(crate) fn settle(&mut self) {
        STARTED.fetch_add(1, SeqCst);
        // The process begins where the thread was that forked it, and nobody else came along.
        if let Some(number) = THREAD.take() {
            PROCESS.store(number, SeqCst);
        }
        self.shared = Arc::new(Shared {
            open: OnceLock::new(),
            lost: self.is_lost().into(),
            id: self.shared.id.clone(),
        });
    }

    /// Returns what takes this thread back to where it is now, after a subshell that runs on it.
    pub(crate) fn stay(&self) -> Stay {
        Stay(thread_is_apart().then(|| self.clone()))
    }

    /// Keeps the folder open for threads that are elsewhere, if this one is there. A process that goes
    /// on does the same.
    fn hold(&self) -> Option<&Option<File>> {
        if self.shared.open.get().is_none()
            && let Some(folder) = self.if_here(open_here().ok())
        {
            let _ = self.shared.open.set(folder);
        }
        self.shared.open.get()
    }

    pub(crate) fn is_lost(&self) -> bool {
        self.shared.lost.load(Relaxed)
    }

    /// Notes that the path of the folder doesn't lead there any more.
    pub(crate) fn lose(&self) {
        self.shared.lost.store(true, Relaxed);
    }

    /// Returns whether a program or a job that runs, or has ended since the last call, may have
    /// taken away the path of the folder.
    pub(crate) fn is_doubtful(&self) -> bool {
        let ended = ENDED.load(SeqCst);
        self.looked.swap(ended, Relaxed) != ended || STARTED.load(SeqCst) != ended
    }
}

/// Opens the folder in which this thread is. That needs no right to read it. After an `open` to read a
/// deleted folder macOS doesn't find `..` the first time.
pub(crate) fn open_here() -> io::Result<File> {
    let mut options = File::options();
    options.read(true).custom_flags(libc::O_SEARCH).open(".")
}

/// Returns the device and the number of the folder in which this thread is. After a `stat` of one
/// that is deleted along with its parent, macOS wouldn't find the next `..` either.
fn id_here() -> Option<(u64, u64)> {
    id(open_here().and_then(|folder| folder.metadata()))
}

/// Returns the device and the number of a folder.
fn id(found: io::Result<Metadata>) -> Option<(u64, u64)> {
    found.ok().map(|found| (found.dev(), found.ino()))
}

/// Ends the stay of this thread in a folder of its own, such as after a subshell.
pub(crate) fn follow_process() {
    if THREAD.take().is_some() {
        // SAFETY: this takes no memory.
        unsafe { pthread_fchdir_np(-1) };
    }
}
