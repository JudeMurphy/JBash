//! Path cache

use crate::{error, sys::fs::PathExt as _, variables};
use std::path::{Path, PathBuf};

/// A cache of paths associated with names.
#[derive(Clone, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct PathCache {
    /// The cache itself. JBash: with whether the search came through the present folder.
    /// And how often the shell has run the program from there.
    cache: std::collections::HashMap<String, (PathBuf, bool, u32)>,
    /// JBash: the value of PATH that the places belong to.
    path: Option<String>,
    /// JBash: the present folder of the shell.
    folder: PathBuf,
}

impl PathCache {
    /// JBash: returns whether the places belong to this value of PATH.
    pub(crate) fn is_for(&self, path: &str) -> bool {
        self.path.as_deref() == Some(path)
    }

    /// JBash: forgets all places, as Bash does with a new PATH. The next ones belong to it.
    pub(crate) fn start(&mut self, path: String, folder: &Path) {
        self.reset();
        self.path = Some(path);
        self.enter(folder);
    }

    /// JBash: notes the present folder of the shell.
    pub(crate) fn enter(&mut self, folder: &Path) {
        folder.clone_into(&mut self.folder);
    }

    /// JBash: returns whether a folder that is written with a dot in front is the present one.
    pub(crate) fn is_here(&self, folder: &Path) -> bool {
        let id = |folder: &Path| folder.get_device_and_inode().ok();
        folder.as_os_str().as_encoded_bytes().starts_with(b".")
            && id(&self.folder.join(folder)).is_some_and(|there| id(&self.folder) == Some(there))
    }

    /// Clears all elements from the cache.
    pub fn reset(&mut self) {
        self.cache.clear();
    }

    /// Returns the path associated with the given name. JBash: as in Bash, a program in the present
    /// folder wins if the search came through it, and a relative path counts from there.
    ///
    /// # Arguments
    ///
    /// * `name` - The name to lookup.
    pub fn get<S: AsRef<str>>(&self, name: S) -> Option<PathBuf> {
        let (place, through_here, _) = self.cache.get(name.as_ref())?;
        if place.is_relative() || *through_here {
            let near = if place.is_relative() {
                place
            } else {
                Path::new(name.as_ref())
            };
            let near = if near.starts_with(".") {
                near.to_owned()
            } else {
                Path::new(".").join(near)
            };
            let file = self.folder.join(&near);
            if file.executable() && !file.is_dir() {
                return Some(near);
            }
            // It was here before `cd`, so Bash looks for it again.
            if place.parent().is_some_and(|folder| self.is_here(folder)) {
                return None;
            }
        }
        Some(place.clone())
    }

    /// Sets the path associated with the given name.
    ///
    /// # Arguments
    ///
    /// * `name` - The name to set.
    /// * `path` - The path to associate with the name.
    pub fn set<T: Into<String>>(&mut self, name: T, path: PathBuf) {
        self.set_found(name.into(), path, false);
    }

    /// JBash: remembers what a search has found, and whether it came through the present folder.
    pub(crate) fn set_found(&mut self, name: String, path: PathBuf, through_here: bool) {
        let place = self.cache.entry(name).or_default();
        *place = (path, through_here, place.2);
    }

    /// JBash: counts a command that runs the program from its place.
    ///
    /// # Arguments
    ///
    /// * `name` - The name of the command.
    pub fn count(&mut self, name: &str) {
        if let Some((_, _, times)) = self.cache.get_mut(name) {
            *times = times.saturating_add(1);
        }
    }

    /// JBash: returns the names with their places and counts, in the order of Bash 5.3.
    pub fn listed(&self) -> Vec<(&str, &Path, u32)> {
        let bucket = |name: &str| {
            let hash = name.bytes().fold(0x811c_9dc5_u32, |hash, byte| {
                hash.wrapping_mul(0x0100_0193) ^ u32::from(byte)
            });
            hash & 0xff
        };
        let all = self.cache.iter();
        let mut all: Vec<_> = all
            .map(|(name, (place, _, times))| (name.as_str(), place.as_path(), *times))
            .collect();
        all.sort_unstable_by_key(|(name, ..)| (bucket(name), *name));
        all
    }

    /// Projects the cache into a shell value.
    pub fn to_value(&self) -> Result<variables::ShellValue, error::Error> {
        let pairs = self
            .cache
            .iter()
            .map(|(k, (v, ..))| (Some(k.to_owned()), v.to_string_lossy().to_string()))
            .collect::<Vec<_>>();

        variables::ShellValue::associative_array_from_literals(variables::ArrayLiteral(pairs))
    }

    /// Removes the path associated with the given name, if there is one.
    /// Returns whether or not an entry was removed.
    ///
    /// # Arguments
    ///
    /// * `name` - The name to remove.
    pub fn unset<S: AsRef<str>>(&mut self, name: S) -> bool {
        self.cache.remove(name.as_ref()).is_some()
    }
}
