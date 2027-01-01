//! Filesystem interaction in the shell.

use std::{
    borrow::Cow,
    path::{Path, PathBuf},
};

#[cfg(not(target_os = "macos"))]
use normalize_path::NormalizePath as _;

#[cfg(target_os = "macos")]
use crate::sys::unix::folder::Folder;
use crate::{
    ExecutionParameters, ShellFd,
    env::{EnvironmentLookup, EnvironmentScope},
    error, openfiles, pathcache, pathsearch,
    sys::{fs::PathExt as _, users},
    variables,
};

impl<SE: crate::extensions::ShellExtensions> crate::Shell<SE> {
    /// JBash: returns how many loops run around the current command.
    pub const fn loops(&self) -> usize {
        self.loops
    }

    pub(crate) const fn loops_mut(&mut self) -> &mut usize {
        &mut self.loops
    }

    /// JBash: returns the shell's file mode mask and resource limits.
    #[cfg(unix)]
    pub const fn limits(&self) -> &crate::sys::limits::Limits {
        &self.limits
    }

    /// JBash: returns the shell's file mode mask and resource limits, to change them.
    #[cfg(unix)]
    pub const fn limits_mut(&mut self) -> &mut crate::sys::limits::Limits {
        &mut self.limits
    }

    /// Sets the shell's current working directory to the given path.
    ///
    /// # Arguments
    ///
    /// * `target_dir` - The path to set as the working directory.
    pub fn set_working_dir(&mut self, target_dir: impl AsRef<Path>) -> Result<(), error::Error> {
        let physical = self.options.do_not_resolve_symlinks_when_changing_dir;
        self.change_dir(target_dir.as_ref(), physical).map(|_| ())
    }

    /// JBash: goes to another folder as `cd` does. Returns whether its path is known.
    ///
    /// # Arguments
    ///
    /// * `target` - The path of the folder.
    /// * `physical` - Whether its path is to have no links.
    pub fn change_dir(&mut self, target: &Path, physical: bool) -> Result<bool, error::Error> {
        let written = if target.as_os_str().is_empty() {
            PathBuf::new()
        } else {
            self.working_dir.join(target)
        };
        let (entered, cleaned_path) = match self.enter(target, &written, physical) {
            Ok(entered) => entered,
            Err(e) if e.kind() == std::io::ErrorKind::NotADirectory => {
                return Err(error::ErrorKind::NotADirectory(written).into());
            }
            Err(e) => return Err(e.into()),
        };
        #[cfg(target_os = "macos")]
        debug_assert_ne!(entered.is_at(&cleaned_path), Some(false));

        let pwd = cleaned_path.to_string_lossy().to_string();
        let oldpwd = self.env_str("PWD").unwrap_or_default().into_owned();

        // JBash: a variable that can't be set takes nobody back.
        let told = self.env.update_or_add(
            "PWD",
            variables::ShellValueLiteral::Scalar(pwd),
            |_| Ok(()),
            EnvironmentLookup::Anywhere,
            EnvironmentScope::Global,
        );
        self.program_location_cache.enter(&cleaned_path);
        *self.working_dir_mut() = cleaned_path;
        #[cfg(target_os = "macos")]
        {
            self.folder = entered;
        }

        self.env.update_or_add(
            "OLDPWD",
            variables::ShellValueLiteral::Scalar(oldpwd),
            |_| Ok(()),
            EnvironmentLookup::Anywhere,
            EnvironmentScope::Global,
        )?;

        told.map(|()| !self.is_lost())
    }

    /// JBash: returns the path of the working directory without links.
    pub fn physical_dir(&self) -> std::io::Result<PathBuf> {
        #[cfg(target_os = "macos")]
        if self.is_here() {
            return present_path();
        }
        self.working_dir.canonicalize()
    }

    /// JBash: goes to a folder and returns it with its path, which leads nowhere else.
    ///
    /// # Arguments
    ///
    /// * `target` - The path that `cd` got.
    /// * `written` - The same path from the root.
    /// * `physical` - Whether its path is to have no links.
    #[cfg(target_os = "macos")]
    fn enter(
        &self,
        target: &Path,
        written: &Path,
        physical: bool,
    ) -> std::io::Result<(Folder, PathBuf)> {
        let go = |path: &Path| {
            if path.is_relative() && !self.is_here() {
                return Err(std::io::ErrorKind::NotFound.into());
            }
            self.folder.enter(path, self.owns_process())
        };
        let named = |entered: Folder| {
            let path = present_path().unwrap_or_else(|_| {
                entered.lose();
                written.to_owned()
            });
            (entered, path)
        };
        if physical {
            return go(if self.is_here() { target } else { written }).map(named);
        }
        // As in Bash a `..` takes away the name before it, also that of a link.
        let short = shorten(written);
        let entered = go(short.as_deref().unwrap_or(written));
        if entered.is_ok()
            && let Some(short) = short
        {
            return entered.map(|entered| (entered, short));
        }
        // If no folder is there, the system follows the path as it is written, link by link. A shell
        // whose folder has no path any more goes from where it is.
        let entered = entered.or_else(|err| {
            let from_here = || target.is_relative() && self.loses_folder();
            let entered = go(written).or_else(|e| if from_here() { go(target) } else { Err(e) });
            entered.map_err(|_| err)
        });
        entered.map(named)
    }

    /// JBash: as `chdir`, looking up the dot needs the right to search the folder.
    #[cfg(not(target_os = "macos"))]
    fn enter(
        &self,
        _target: &Path,
        written: &Path,
        physical: bool,
    ) -> std::io::Result<((), PathBuf)> {
        let dot = if written.as_os_str().is_empty() { "" } else { "." };
        std::fs::metadata(written.join(dot))?;
        if physical {
            return written.canonicalize().map(|path| ((), path));
        }
        Ok(((), written.normalize()))
    }

    /// JBash: returns whether names without a path lead from the working directory in this thread. If
    /// it is elsewhere it goes there, as long as that is possible.
    #[cfg(target_os = "macos")]
    pub(crate) fn is_here(&self) -> bool {
        self.folder.is_here(self.owns_process())
    }

    /// JBash: returns where names without a path lead from. That is the working directory, but
    /// `.` when its path doesn't lead there any more. If this thread can't get there either, `.` would
    /// be another folder, so they lead nowhere.
    pub(crate) fn place(&self) -> &Path {
        #[cfg(target_os = "macos")]
        if self.is_lost() {
            let nowhere = "/dev/null/.";
            return Path::new(if self.is_here() { super::LOST } else { nowhere });
        }
        &self.working_dir
    }

    /// JBash: returns where a program starts. If this thread is in the working directory it passes that
    /// on, wherever the path leads by now, without a look.
    pub(crate) fn starting_place(&self) -> &Path {
        #[cfg(target_os = "macos")]
        {
            // With a stack limit another thread starts it.
            let own =
                self.limits.needs_initial_stack() && crate::sys::unix::folder::thread_is_apart();
            if !own && self.folder.has_thread(self.owns_process()) {
                return Path::new(super::LOST);
            }
        }
        self.look_for_folder();
        self.place()
    }

    /// JBash: returns whether the path of the working directory doesn't lead there any more.
    pub(crate) fn is_lost(&self) -> bool {
        #[cfg(target_os = "macos")]
        if self.folder.is_lost() {
            return true;
        }
        self.working_dir.as_os_str() == super::LOST
    }

    /// JBash: looks whether the path of the working directory still leads there. If not, names lead
    /// from where the shell is from now on. Another shell in it may have found that out just now.
    pub(crate) fn loses_folder(&self) -> bool {
        #[cfg(target_os = "macos")]
        if !self.is_lost() {
            let path = self.working_dir.join(".");
            if self.folder.is_at(path) != Some(true) {
                self.folder.lose();
            }
        }
        self.is_lost()
    }

    /// JBash: the same, but looks only if a program has run that may have deleted the folder.
    pub(crate) fn look_for_folder(&self) -> bool {
        #[cfg(target_os = "macos")]
        return self.folder.is_doubtful() && self.loses_folder();
        #[cfg(not(target_os = "macos"))]
        false
    }

    /// Tilde-shortens the given string, replacing the user's home directory with a tilde.
    ///
    /// # Arguments
    ///
    /// * `s` - The string to shorten.
    pub fn tilde_shorten(&self, s: String) -> String {
        if let Some(home_dir) = self.home_dir()
            && let Some(stripped) = s.strip_prefix(home_dir.to_string_lossy().as_ref())
            // Home must match whole path components: /home/user is not a prefix of /home/users.
            && (stripped.is_empty() || stripped.starts_with(std::path::is_separator))
        {
            return format!("~{stripped}");
        }
        s
    }

    /// Returns the shell's current home directory, if available.
    pub(crate) fn home_dir(&self) -> Option<PathBuf> {
        if let Some(home) = self.env.get_str("HOME", self) {
            Some(PathBuf::from(home.to_string()))
        } else {
            // HOME isn't set, so let's sort it out ourselves.
            users::get_current_user_home_dir()
        }
    }

    /// JBash: returns the value of PATH.
    pub(crate) fn path_var(&self) -> Cow<'_, str> {
        self.env.get_str("PATH", self).unwrap_or_default()
    }

    /// JBash: returns the value of PATH that counts without one that the present command has for
    /// itself, as in `PATH=... command`.
    pub(crate) fn path_around_command(&self) -> Cow<'_, str> {
        let path = self.env.get_around_command("PATH");
        path.map(|path| path.value().to_cow_str(self))
            .unwrap_or_default()
    }

    /// JBash: returns the folders in PATH as they are written. Without a name it's the present one.
    fn path_folders(&self) -> Vec<PathBuf> {
        self.folders(self.path_var().as_ref())
    }

    fn folders(&self, path: &str) -> Vec<PathBuf> {
        crate::sys::fs::split_paths(path)
            .map(|folder| match folder.strip_prefix("~") {
                Ok(rest) => self
                    .home_dir()
                    .map_or(folder.clone(), |home| home.join(rest)),
                Err(_) if folder.as_os_str().is_empty() => ".".into(),
                Err(_) => folder,
            })
            .collect()
    }

    /// JBash: finds the file that `.` reads for a name in the folders of `path`. It need not be
    /// a program.
    pub fn find_script(&self, name: &str, path: &str) -> Option<PathBuf> {
        let mut places = self.folders(path).into_iter().map(|dir| dir.join(name));
        places.find(|place| {
            let place = self.absolute_path(place);
            place.readable() && !place.is_dir()
        })
    }

    /// JBash: returns the program location cache if it belongs to this value of PATH, otherwise an
    /// empty one. With `set +h` it isn't used.
    pub(crate) fn places_for(&self, path: &str) -> &pathcache::PathCache {
        static NONE: std::sync::LazyLock<pathcache::PathCache> =
            std::sync::LazyLock::new(pathcache::PathCache::default);
        let used = self.options.remember_command_locations;
        if used && self.program_location_cache.is_for(path) {
            &self.program_location_cache
        } else {
            &NONE
        }
    }

    /// JBash: returns where the shell found a program before, unless Bash would look for it again.
    pub(crate) fn remembered_place(&self, name: &str) -> Option<PathBuf> {
        let options = self.options();
        let place = self.places_for(&self.path_var()).get(name)?;
        if options.check_hashtable_before_command_exec || options.posix_mode {
            let file = self.absolute_path(&place);
            if !file.executable() || file.is_dir() {
                return None;
            }
        }
        // Without a slash the system would look for it in PATH.
        let bare = place.parent().is_some_and(|dir| dir.as_os_str().is_empty());
        Some(if bare { Path::new(".").join(place) } else { place })
    }

    /// JBash: remembers where a program was found.
    pub(crate) fn remember_place(&mut self, name: String, place: PathBuf) {
        if self.options().remember_command_locations {
            let dotted = |dir: &str| dir.is_empty() || dir.starts_with('.');
            let through_here = self.path_var().split(':').any(dotted) && {
                let folders = self.path_folders();
                let mut before = folders.iter().take_while(|dir| place.parent() != Some(dir));
                let cache = self.program_location_cache_mut();
                before.any(|dir| cache.is_here(dir))
            };
            self.program_location_cache_mut()
                .set_found(name, place, through_here);
        }
    }

    /// Finds executables with the given name in the shell's current PATH, yielding each match
    /// in search order.
    ///
    /// # Arguments
    ///
    /// * `filename` - The name of the executable to look for.
    pub fn find_executables_in_path<'a>(
        &'a self,
        filename: &'a str,
    ) -> impl Iterator<Item = PathBuf> + 'a {
        let paths = self.path_folders().into_iter();
        pathsearch::search_for_executable_from(self.place(), paths, filename)
    }

    /// Finds executables in the shell's current default PATH, with filenames matching the
    /// given prefix.
    ///
    /// # Arguments
    ///
    /// * `filename_prefix` - The prefix to match against executable filenames.
    pub fn find_executables_in_path_with_prefix(
        &self,
        filename_prefix: &str,
        case_insensitive: bool,
    ) -> impl Iterator<Item = PathBuf> {
        let paths = self.path_folders().into_iter();
        let paths = paths.map(|folder| self.absolute_path(folder));

        pathsearch::search_for_executable_with_prefix(paths, filename_prefix, case_insensitive)
    }

    /// Determines whether the given filename is the name of an executable in one of the
    /// directories in the shell's current PATH. If found, returns the path.
    ///
    /// # Arguments
    ///
    /// * `candidate_name` - The name of the file to look for.
    pub fn find_first_executable_in_path<S: AsRef<str>>(
        &self,
        candidate_name: S,
    ) -> Option<PathBuf> {
        self.find_executables_in_path(candidate_name.as_ref())
            .next()
    }

    /// Uses the shell's hash-based path cache to check whether the given filename is the name
    /// of an executable in one of the directories in the shell's current PATH. If found,
    /// ensures the path is in the cache and returns it.
    ///
    /// # Arguments
    ///
    /// * `candidate_name` - The name of the file to look for.
    pub fn find_first_executable_in_path_using_cache<S: AsRef<str>>(
        &mut self,
        candidate_name: S,
    ) -> Option<PathBuf>
    where
        String: From<S>,
    {
        if let Some(cached_path) = self.remembered_place(candidate_name.as_ref()) {
            Some(cached_path)
        } else if let Some(found_path) = self.find_first_executable_in_path(&candidate_name) {
            self.remember_place(candidate_name.into(), found_path.clone());
            Some(found_path)
        } else {
            None
        }
    }

    /// Resolves a command name by searching the shell's current PATH.
    ///
    /// Unlike [`Self::find_first_executable_in_path`], a non-executable entry in the PATH
    /// resolves as the command; the shell reports it as the command and then fails to run it.
    /// See [`pathsearch::resolve_command`].
    ///
    /// # Arguments
    ///
    /// * `candidate_name` - The name of the command to resolve.
    pub fn resolve_command_in_path<S: AsRef<str>>(&self, candidate_name: S) -> Option<PathBuf> {
        let paths = self.path_folders();
        pathsearch::resolve_command_from(self.place(), paths, candidate_name.as_ref())
    }

    /// Like [`Self::resolve_command_in_path`], but consults the shell's hash-based path cache
    /// first and caches whatever a search turns up.
    ///
    /// # Arguments
    ///
    /// * `candidate_name` - The name of the command to resolve.
    pub fn resolve_command_in_path_using_cache<S: AsRef<str>>(
        &mut self,
        candidate_name: S,
    ) -> Option<PathBuf>
    where
        String: From<S>,
    {
        let name = candidate_name.as_ref();
        let known = self.remembered_place(name);
        let found_path = if let Some(place) = known {
            place
        } else {
            let place = self.resolve_command_in_path(name)?;
            self.remember_place(name.to_owned(), place.clone());
            place
        };
        self.program_location_cache.count(name);
        Some(found_path)
    }

    /// Resolves the name of an external command to the program to run, as running
    /// the command would: a name with a path separator is a path, relative to the
    /// working directory; any other is looked up in `PATH`, as
    /// [`Self::resolve_command_in_path_using_cache`] does. JBash: as in Bash, a command with a
    /// `PATH` of its own neither uses nor changes what the shell remembers.
    ///
    /// # Arguments
    ///
    /// * `name` - The name of the command.
    pub fn resolve_external_command(&mut self, name: &str) -> Option<PathBuf> {
        if crate::sys::fs::contains_path_separator(name) {
            Some(crate::sys::fs::resolve_executable_path(
                PathBuf::from(name),
                self.place(),
            ))
        } else if self.env.is_for_command("PATH") {
            self.resolve_command_in_path(name)
        } else {
            self.resolve_command_in_path_using_cache(name)
        }
    }

    /// Gets the absolute form of the given path.
    ///
    /// # Arguments
    ///
    /// * `path` - The path to get the absolute form of.
    pub fn absolute_path(&self, path: impl AsRef<Path>) -> PathBuf {
        let path = path.as_ref();
        if path.as_os_str().is_empty() || path.is_absolute() {
            path.to_owned()
        } else {
            self.look_for_folder();
            self.place().join(path)
        }
    }

    /// Gets the path that a file test asks about. JBash: `/dev/stdin` and `/dev/fd/3` are the files
    /// of the shell, and those have other numbers in this process.
    ///
    /// # Arguments
    ///
    /// * `path` - The operand of the test.
    /// * `params` - Execution parameters.
    pub(crate) fn tested_path(&self, path: &str, params: &ExecutionParameters) -> PathBuf {
        let path = self.absolute_path(path);
        #[cfg(target_os = "macos")]
        if let Some(fd_num) = shell_fd_path_to_fd(&path) {
            use openfiles::OpenFileEntry;
            use std::os::fd::AsRawFd as _;

            // The table keeps the file open. Nothing has the empty name.
            return match params.fd_entry(self, fd_num) {
                OpenFileEntry::Open(file) => file.try_borrow_as_fd().map_or_else(
                    |_| PathBuf::new(),
                    |fd| format!("/dev/fd/{}", fd.as_raw_fd()).into(),
                ),
                OpenFileEntry::NotSpecified if openfiles::is_inherited(fd_num) => path,
                _ => PathBuf::new(),
            };
        }
        path
    }

    /// Opens the given file, using the context of this shell and the provided execution parameters.
    ///
    /// # Arguments
    ///
    /// * `options` - The options to use opening the file.
    /// * `path` - The path to the file to open; may be relative to the shell's working directory.
    /// * `params` - Execution parameters.
    pub(crate) fn open_file(
        &self,
        options: &std::fs::OpenOptions,
        path: impl AsRef<Path>,
        params: &ExecutionParameters,
    ) -> Result<openfiles::OpenFile, std::io::Error> {
        // Give platform-specific code a chance to handle special files
        // (e.g. /dev/null on Windows, which needs to open NUL instead).
        // This is checked before absolute_path so that paths like /dev/null
        // are intercepted on platforms where they aren't valid native paths.
        if let Some(result) = crate::sys::fs::try_open_special_file(path.as_ref()) {
            return result.map(openfiles::OpenFile::from);
        }

        let path_to_open = self.absolute_path(path.as_ref());

        // See if this is a reference to a file descriptor. These paths should
        // reflect the shell's current execution fds, which can differ from the
        // host process fds after redirections like here-docs.
        if let Some(fd_num) = shell_fd_path_to_fd(&path_to_open) {
            let open_file = params.try_fd(self, fd_num);
            // JBash: what else has a number in this process belongs to the shell itself.
            #[cfg(target_os = "macos")]
            return open_file.ok_or_else(|| std::io::Error::from_raw_os_error(libc::EBADF));
            #[cfg(not(target_os = "macos"))]
            if let Some(open_file) = open_file {
                return Ok(open_file);
            }
        }

        #[cfg(target_os = "macos")]
        let _held = (!self.jobs.jobs.is_empty() || self.options().runs_last_stage())
            .then(crate::sys::unix::fifo::NoSigchld::new);
        #[cfg(unix)]
        let file = self.limits().open(options, &path_to_open)?;
        #[cfg(not(unix))]
        let file = options.open(path_to_open)?;
        Ok(file.into())
    }

    /// Replaces the shell's currently configured open files with the given set.
    /// Typically only used by exec-like builtins.
    ///
    /// # Arguments
    ///
    /// * `open_files` - The new set of open files to use.
    pub fn replace_open_files(
        &mut self,
        open_fds: impl Iterator<Item = (ShellFd, openfiles::OpenFile)>,
    ) {
        self.open_files = openfiles::OpenFiles::from(open_fds);
        self.settle_open_files();
    }

    /// JBash: closes what `exec` has replaced in this process, too. Whoever reads from that must
    /// not wait for it any longer. A command with files of its own still needs those of the process
    /// after it.
    pub(crate) fn settle_open_files(&mut self) {
        self.unsettled_files = !self.lent_files.is_empty();
        #[cfg(target_os = "macos")]
        if self.owns_process() && !self.unsettled_files {
            if self.traps.own_process {
                let _ = self.open_files.settle();
            } else {
                self.open_files.close_inherited();
            }
        }
    }

    /// JBash: notes that a command with files of its own starts, and what they replace. Returns
    /// whether they replace anything, for [`Self::give_back_files`] at its end.
    pub(crate) fn lend_files(&mut self, replaced: openfiles::Replaced) -> bool {
        let any = !replaced.is_empty();
        if any {
            self.lent_files.push(replaced);
        }
        any
    }

    /// JBash: puts back what the files of a command have replaced.
    pub(crate) fn give_back_files(&mut self, lent: bool) {
        if lent && let Some(replaced) = self.lent_files.pop() {
            self.open_files.give_back(replaced);
        }
        if self.unsettled_files {
            self.settle_open_files();
        }
    }

    /// JBash: puts back what all commands have replaced that never came to their end.
    #[cfg(target_os = "macos")]
    pub(crate) fn give_back_all_files(&mut self) {
        while !self.lent_files.is_empty() {
            self.give_back_files(true);
        }
    }

    pub(crate) const fn persistent_open_files(&self) -> &openfiles::OpenFiles {
        &self.open_files
    }
}

/// JBash: returns an absolute path without `.` and `..`. As in Bash each folder before a `..` has to
/// be there.
#[cfg(target_os = "macos")]
fn shorten(path: &Path) -> Option<PathBuf> {
    let mut short = PathBuf::new();
    for part in path.components() {
        if part != std::path::Component::ParentDir {
            short.push(part);
        } else if short.is_dir() {
            short.pop();
        } else {
            return None;
        }
    }
    short.is_absolute().then_some(short)
}

/// JBash: returns the path of the folder in which this thread is.
#[cfg(target_os = "macos")]
fn present_path() -> std::io::Result<PathBuf> {
    use std::os::unix::fs::MetadataExt as _;

    super::current_dir().or_else(|err| {
        // `getcwd` can't name a folder below one that can't be read.
        let mut path = PathBuf::new();
        let folder = crate::sys::unix::folder::open_here()?;
        nix::fcntl::fcntl(&folder, nix::fcntl::FcntlArg::F_GETPATH(&mut path))?;
        let (there, here) = (path.metadata()?, folder.metadata()?);
        let same = (there.dev(), there.ino()) == (here.dev(), here.ino());
        same.then_some(path).ok_or(err)
    })
}

fn shell_fd_path_to_fd(path: &Path) -> Option<ShellFd> {
    match path.to_str()? {
        "/dev/stdin" => return Some(openfiles::OpenFiles::STDIN_FD),
        "/dev/stdout" => return Some(openfiles::OpenFiles::STDOUT_FD),
        "/dev/stderr" => return Some(openfiles::OpenFiles::STDERR_FD),
        _ => {}
    }

    if let Some(parent) = path.parent()
        && parent == Path::new("/dev/fd")
        && let Some(filename) = path.file_name()?.to_str()
        && filename.bytes().all(|byte| byte.is_ascii_digit())
    {
        filename.parse::<ShellFd>().ok()
    } else {
        None
    }
}
