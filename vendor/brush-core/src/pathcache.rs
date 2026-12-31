//! Path cache

use crate::{error, variables};
use std::path::{Component, Path, PathBuf};

/// JBash: returns whether this is the present folder, written as `.`, `./.` or nothing.
pub(crate) fn is_dot(folder: &Path) -> bool {
    folder.components().all(|part| part == Component::CurDir)
}

/// A cache of paths associated with names.
#[derive(Clone, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct PathCache {
    /// The cache itself.
    cache: std::collections::HashMap<String, PathBuf>,
    /// JBash: the value of PATH that the places belong to.
    path: String,
    /// JBash: whether the present folder is in it.
    dot: bool,
}

impl PathCache {
    /// JBash: returns whether the places belong to this value of PATH.
    pub(crate) fn is_for(&self, path: &str) -> bool {
        self.path == path
    }

    /// JBash: forgets all places, as Bash does with a new PATH. The next ones belong to it.
    pub(crate) fn start(&mut self, path: String) {
        self.reset();
        self.dot = crate::sys::fs::split_paths(&path).any(|folder| is_dot(&folder));
        self.path = path;
    }

    /// JBash: returns whether the present folder is in PATH.
    pub(crate) const fn has_dot(&self) -> bool {
        self.dot
    }

    /// Clears all elements from the cache.
    pub fn reset(&mut self) {
        self.cache.clear();
    }

    /// Returns the path associated with the given name.
    ///
    /// # Arguments
    ///
    /// * `name` - The name to lookup.
    pub fn get<S: AsRef<str>>(&self, name: S) -> Option<PathBuf> {
        self.cache.get(name.as_ref()).cloned()
    }

    /// Sets the path associated with the given name.
    ///
    /// # Arguments
    ///
    /// * `name` - The name to set.
    /// * `path` - The path to associate with the name.
    pub fn set<T: Into<String>>(&mut self, name: T, path: PathBuf) {
        self.cache.insert(name.into(), path);
    }

    /// Projects the cache into a shell value.
    pub fn to_value(&self) -> Result<variables::ShellValue, error::Error> {
        let pairs = self
            .cache
            .iter()
            .map(|(k, v)| (Some(k.to_owned()), v.to_string_lossy().to_string()))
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
