//! Implements a shell variable environment.

use std::borrow::Cow;
use std::collections::HashMap;
use std::collections::hash_map;
use std::sync::OnceLock;

use crate::Shell;
use crate::error;
use crate::extensions;
use crate::variables::{self, ShellValue, ShellValueUnsetType, ShellVariable};

/// Represents the policy for looking up variables in a shell environment.
#[derive(Clone, Copy)]
pub enum EnvironmentLookup {
    /// Look anywhere.
    Anywhere,
    /// Look only in the global scope.
    OnlyInGlobal,
    /// Look only in the innermost scope of the given type (e.g. the current function's
    /// local scope, for [`EnvironmentScope::Local`]).
    OnlyInCurrent(EnvironmentScope),
    /// Look only in local scopes.
    OnlyInLocal,
}

impl EnvironmentLookup {
    /// Returns a filter that, given the environment's scopes' types from the innermost
    /// out, says whether this policy looks in each.
    fn scope_filter(self) -> impl FnMut(EnvironmentScope) -> bool {
        let mut found_current = false;
        move |scope_type| match self {
            Self::Anywhere => true,
            Self::OnlyInGlobal => scope_type == EnvironmentScope::Global,
            Self::OnlyInLocal => scope_type == EnvironmentScope::Local,
            Self::OnlyInCurrent(current) => {
                let is_current = !found_current && scope_type == current;
                found_current |= is_current;
                is_current
            }
        }
    }
}

/// Represents a shell environment scope.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum EnvironmentScope {
    /// Scope local to a function instance
    Local,
    /// Globals
    Global,
    /// Transient overrides for a command invocation
    Command,
}

impl std::fmt::Display for EnvironmentScope {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Local => write!(f, "local"),
            Self::Global => write!(f, "global"),
            Self::Command => write!(f, "command"),
        }
    }
}

/// Represents the shell variable environment, composed of a stack of scopes.
#[derive(Clone, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ShellEnvironment {
    /// Stack of scopes, with the top of the stack being the current scope.
    scopes: Vec<(EnvironmentScope, ShellVariableMap)>,
    /// Whether or not to auto-export variables on creation or modification.
    export_variables_on_modification: bool,
    /// Count of total entries (may include duplicates with shadowed variables).
    entry_count: usize,
}

impl Default for ShellEnvironment {
    fn default() -> Self {
        Self::new()
    }
}

impl ShellEnvironment {
    /// Returns a new shell environment.
    pub fn new() -> Self {
        Self {
            scopes: vec![(EnvironmentScope::Global, ShellVariableMap::default())],
            export_variables_on_modification: false,
            entry_count: 0,
        }
    }

    /// Returns how many scopes deep the environment is.
    pub(crate) const fn scope_depth(&self) -> usize {
        self.scopes.len()
    }

    /// Pushes a new scope of the given type onto the environment's scope stack.
    ///
    /// # Arguments
    ///
    /// * `scope_type` - The type of scope to push.
    pub fn push_scope(&mut self, scope_type: EnvironmentScope) {
        self.scopes.push((scope_type, ShellVariableMap::default()));
    }

    /// Pops the top-most scope off the environment's scope stack.
    ///
    /// # Arguments
    ///
    /// * `expected_scope_type` - The type of scope that is expected to be atop the stack.
    pub fn pop_scope(&mut self, expected_scope_type: EnvironmentScope) -> Result<(), error::Error> {
        // TODO(env): Should we panic instead on failure? It's effectively a broken invariant.
        // Either way, don't pop a scope that isn't the one expected.
        match self.scopes.last() {
            Some((actual_scope_type, _)) if *actual_scope_type == expected_scope_type => {
                self.scopes.pop();
                Ok(())
            }
            Some((actual_scope_type, _)) => Err(error::ErrorKind::UnexpectedScopeType {
                expected: expected_scope_type,
                actual: *actual_scope_type,
            }
            .into()),
            None => Err(error::ErrorKind::MissingScope.into()),
        }
    }

    //
    // Iterators/Getters
    //

    /// Returns an iterator over all exported variables defined in the variable.
    pub fn iter_exported(&self) -> impl Iterator<Item = (&String, &ShellVariable)> {
        // With no overlays, each export is already unique. Avoid rebuilding a
        // hash table for every child process and every fused command's size check.
        if let [(_, global), rest @ ..] = self.scopes.as_slice()
            && rest.iter().all(|(_, scope)| scope.variables.is_empty())
        {
            return itertools::Either::Left(
                global.variables.iter().filter(|(_, var)| var.is_exported()),
            );
        }
        // We won't actually need to store all entries, but we expect it should be
        // within the same order.
        let mut visible_vars: HashMap<&String, &ShellVariable> =
            HashMap::with_capacity(self.entry_count);

        for (_, var_map) in self.scopes.iter().rev() {
            // A pending SHELL is never exported, so don't look it up for every child.
            for (name, var) in var_map.variables.iter().filter(|(_, v)| v.is_exported()) {
                // Only insert the variable if it hasn't been seen yet.
                if let hash_map::Entry::Vacant(entry) = visible_vars.entry(name) {
                    entry.insert(var);
                }
            }
        }

        itertools::Either::Right(visible_vars.into_iter())
    }

    /// Returns an iterator over all the variables defined in the environment.
    pub fn iter(&self) -> impl Iterator<Item = (&String, &ShellVariable)> {
        self.iter_using_policy(EnvironmentLookup::Anywhere)
    }

    /// JBash: whether any variable stands for another one. This does not look up the login shell.
    pub(crate) fn has_namerefs(&self) -> bool {
        let mut maps = self.scopes.iter().map(|(_, map)| &map.variables);
        maps.any(|map| map.values().any(ShellVariable::is_treated_as_nameref))
    }

    /// Returns an iterator over all the variables defined in the environment,
    /// using the given lookup policy.
    ///
    /// # Arguments
    ///
    /// * `lookup_policy` - The policy to use when looking up variables.
    pub fn iter_using_policy(
        &self,
        lookup_policy: EnvironmentLookup,
    ) -> impl Iterator<Item = (&String, &ShellVariable)> {
        // We won't actually need to store all entries, but we expect it should be
        // within the same order.
        let mut visible_vars: HashMap<&String, &ShellVariable> =
            HashMap::with_capacity(self.entry_count);

        let mut looks_in = lookup_policy.scope_filter();
        for (_, var_map) in self.scopes.iter().rev().filter(|(t, _)| looks_in(*t)) {
            for (name, var) in var_map.iter() {
                // Only insert the variable if it hasn't been seen yet.
                if let hash_map::Entry::Vacant(entry) = visible_vars.entry(name) {
                    entry.insert(var);
                }
            }
        }

        visible_vars.into_iter()
    }

    /// JBash: returns the name of the variable that a name stands for, and in how many scopes to
    /// look for it. A `local -n x=x` means the `x` around the function.
    fn follow<'a>(&'a self, name: &'a str) -> (usize, &'a str) {
        let all = self.scopes.len();
        if !variables::are_namerefs_used() {
            return (all, name);
        }
        let (mut depth, mut at) = (all, name);
        // As deep as in Bash.
        for _ in 0..8 {
            let mut scopes = self.scopes[..depth].iter().enumerate().rev();
            let found = scopes.find_map(|(index, (_, map))| Some((index, map.get(at)?)));
            let target = found.and_then(|(index, var)| Some((index, Self::target(var)?)));
            let Some((index, target)) = target.filter(|(_, target)| valid_variable_name(target))
            else {
                return (depth, at);
            };
            depth = if target == at { index } else { all };
            at = target;
        }
        (all, name)
    }

    fn target(var: &ShellVariable) -> Option<&str> {
        match var.value() {
            ShellValue::String(target) if var.is_treated_as_nameref() => Some(target),
            _ => None,
        }
    }

    /// JBash: returns what a name reference holds, such as `name` or `name[1]`.
    pub(crate) fn nameref(&self, name: &str) -> Option<&str> {
        if !variables::are_namerefs_used() {
            return None;
        }
        Self::target(self.get_using_policy(name, EnvironmentLookup::Anywhere)?)
    }

    /// JBash: returns the element of an array that a name stands for, such as `name[1]`.
    pub(crate) fn nameref_element(&self, name: &str) -> Option<&str> {
        if !variables::are_namerefs_used() {
            return None;
        }
        self.nameref(self.follow(name).1)
            .filter(|target| target.ends_with(']'))
    }

    /// JBash: removes a name reference itself. Does nothing for other variables.
    ///
    /// # Arguments
    ///
    /// * `name` - The name of the reference.
    pub fn unset_nameref(&mut self, name: &str) -> Result<(), error::Error> {
        for (_, map) in self.scopes.iter_mut().rev() {
            if let Some(var) = map.get(name) {
                if var.is_treated_as_nameref() {
                    Self::try_unset_in_map(map, name)?;
                    self.entry_count = self.entry_count.saturating_sub(1);
                }
                break;
            }
        }
        Ok(())
    }

    /// JBash: like [`Self::get_using_policy`], but finds what a name reference stands for.
    pub(crate) fn find(&self, name: &str, lookup: EnvironmentLookup) -> Option<&ShellVariable> {
        match lookup {
            EnvironmentLookup::Anywhere => self.get(name).map(|(_, var)| var),
            _ => self.get_using_policy(name, lookup),
        }
    }

    /// JBash: the same for a variable to change.
    pub(crate) fn find_mut(
        &mut self,
        name: &str,
        lookup: EnvironmentLookup,
    ) -> Option<&mut ShellVariable> {
        match lookup {
            EnvironmentLookup::Anywhere => self.get_mut(name).map(|(_, var)| var),
            _ => self.get_mut_using_policy(name, lookup),
        }
    }

    /// JBash: returns the name to create a variable with.
    pub(crate) fn name_to_add(&self, name: String, lookup: EnvironmentLookup) -> String {
        match lookup {
            EnvironmentLookup::Anywhere if variables::are_namerefs_used() => {
                self.follow(&name).1.to_owned()
            }
            _ => name,
        }
    }

    /// Tries to retrieve an immutable reference to the variable with the given name
    /// in the environment. JBash: a name reference leads to its variable.
    ///
    /// # Arguments
    ///
    /// * `name` - The name of the variable to retrieve.
    pub fn get<S: AsRef<str>>(&self, name: S) -> Option<(EnvironmentScope, &ShellVariable)> {
        let (depth, name) = self.follow(name.as_ref());
        // Look through scopes, from the top of the stack on down.
        for (scope_type, map) in self.scopes[..depth].iter().rev() {
            if let Some(var) = map.get(name) {
                return Some((*scope_type, var));
            }
        }

        None
    }

    /// JBash: returns whether the present command has this variable for itself, as in
    /// `NAME=value command`.
    pub(crate) fn is_for_command(&self, name: &str) -> bool {
        matches!(self.scopes.last(), Some((EnvironmentScope::Command, map)) if map.get(name).is_some())
    }

    /// JBash: returns the variable that counts without those that the present command has for itself.
    pub(crate) fn get_around_command(&self, name: &str) -> Option<&ShellVariable> {
        let own = matches!(self.scopes.last(), Some((EnvironmentScope::Command, _)));
        let mut scopes = self.scopes.iter().rev().skip(usize::from(own));
        scopes.find_map(|(_, map)| map.get(name))
    }

    /// Tries to retrieve a mutable reference to the variable with the given name
    /// in the environment.
    ///
    /// # Arguments
    ///
    /// * `name` - The name of the variable to retrieve.
    pub fn get_mut<S: AsRef<str>>(
        &mut self,
        name: S,
    ) -> Option<(EnvironmentScope, &mut ShellVariable)> {
        let target;
        let (mut depth, mut name) = (self.scopes.len(), name.as_ref());
        if variables::are_namerefs_used() {
            (depth, name) = self.follow(name);
            target = name.to_owned();
            name = &target;
        }
        // Look through scopes, from the top of the stack on down.
        for (scope_type, map) in self.scopes[..depth].iter_mut().rev() {
            if let Some(var) = map.get_mut(name) {
                return Some((*scope_type, var));
            }
        }

        None
    }

    /// Tries to retrieve the string value of the variable with the given name in the
    /// environment.
    ///
    /// # Arguments
    ///
    /// * `name` - The name of the variable to retrieve.
    /// * `shell` - The shell owning the environment.
    pub fn get_str<S: AsRef<str>, SE: extensions::ShellExtensions>(
        &self,
        name: S,
        shell: &Shell<SE>,
    ) -> Option<Cow<'_, str>> {
        self.get(name.as_ref())
            .map(|(_, v)| v.value().to_cow_str(shell))
    }

    /// Checks if a variable of the given name is set in the environment.
    ///
    /// # Arguments
    ///
    /// * `name` - The name of the variable to check.
    pub fn is_set<S: AsRef<str>>(&self, name: S) -> bool {
        if let Some((_, var)) = self.get(name) {
            !matches!(var.value(), ShellValue::Unset(_))
        } else {
            false
        }
    }

    //
    // Setters
    //

    /// Tries to unset the variable with the given name in the environment, returning
    /// whether or not such a variable existed.
    ///
    /// # Arguments
    ///
    /// * `name` - The name of the variable to unset.
    pub fn unset(&mut self, name: &str) -> Result<Option<ShellVariable>, error::Error> {
        let (depth, name) = self.follow(name);
        let name = &*name.to_owned();
        let mut local_count = 0;
        for (scope_type, map) in self.scopes[..depth].iter_mut().rev() {
            if matches!(scope_type, EnvironmentScope::Local) {
                local_count += 1;
            }

            let unset_result = Self::try_unset_in_map(map, name)?;

            if unset_result.is_some() {
                // If we end up finding a local in the top-most local frame, then we replace
                // it with a placeholder.
                if matches!(scope_type, EnvironmentScope::Local) && local_count == 1 {
                    map.set(
                        name,
                        ShellVariable::new(ShellValue::Unset(ShellValueUnsetType::Untyped)),
                    );
                } else if self.entry_count > 0 {
                    // Entry count should never be 0 here, but we're being defensive.
                    self.entry_count -= 1;
                }

                return Ok(unset_result);
            }
        }

        Ok(None)
    }

    /// Tries to unset an array element from the environment, using the given name and
    /// element index for lookup. Returns whether or not an element was unset.
    ///
    /// # Arguments
    ///
    /// * `name` - The name of the array variable to unset an element from.
    /// * `index` - The index of the element to unset.
    pub fn unset_index(&mut self, name: &str, index: &str) -> Result<bool, error::Error> {
        if let Some((_, var)) = self.get_mut(name) {
            var.unset_index(index)
        } else {
            Ok(false)
        }
    }

    fn try_unset_in_map(
        map: &mut ShellVariableMap,
        name: &str,
    ) -> Result<Option<ShellVariable>, error::Error> {
        match map.get(name).map(|v| v.is_readonly()) {
            Some(true) => Err(error::ErrorKind::ReadonlyVariable.into()),
            Some(false) => Ok(map.unset(name)),
            None => Ok(None),
        }
    }

    /// Tries to retrieve an immutable reference to a variable from the environment,
    /// using the given name and lookup policy.
    ///
    /// # Arguments
    ///
    /// * `name` - The name of the variable to retrieve.
    /// * `lookup_policy` - The policy to use when looking up the variable.
    pub fn get_using_policy<N: AsRef<str>>(
        &self,
        name: N,
        lookup_policy: EnvironmentLookup,
    ) -> Option<&ShellVariable> {
        let mut looks_in = lookup_policy.scope_filter();
        self.scopes
            .iter()
            .rev()
            .filter(|(t, _)| looks_in(*t))
            .find_map(|(_, var_map)| var_map.get(name.as_ref()))
    }

    /// Tries to retrieve a mutable reference to a variable from the environment,
    /// using the given name and lookup policy.
    ///
    /// # Arguments
    ///
    /// * `name` - The name of the variable to retrieve.
    /// * `lookup_policy` - The policy to use when looking up the variable.
    pub fn get_mut_using_policy<N: AsRef<str>>(
        &mut self,
        name: N,
        lookup_policy: EnvironmentLookup,
    ) -> Option<&mut ShellVariable> {
        let mut looks_in = lookup_policy.scope_filter();
        self.scopes
            .iter_mut()
            .rev()
            .filter(|(t, _)| looks_in(*t))
            .find_map(|(_, var_map)| var_map.get_mut(name.as_ref()))
    }

    /// Update a variable in the environment, or add it if it doesn't already exist.
    ///
    /// # Arguments
    ///
    /// * `name` - The name of the variable to update or add.
    /// * `value` - The value to assign to the variable.
    /// * `updater` - A function to call to update the variable after assigning the value.
    /// * `lookup_policy` - The policy to use when looking up the variable.
    /// * `scope_if_creating` - The scope to create the variable in if it doesn't already exist.
    pub fn update_or_add<N: AsRef<str> + Into<String>>(
        &mut self,
        name: N,
        value: variables::ShellValueLiteral,
        updater: impl Fn(&mut ShellVariable) -> Result<(), error::Error>,
        lookup_policy: EnvironmentLookup,
        scope_if_creating: EnvironmentScope,
    ) -> Result<(), error::Error> {
        let auto_export = self.export_variables_on_modification;
        if let Some(var) = self.find_mut(name.as_ref(), lookup_policy) {
            var.assign(value, false)?;
            if auto_export {
                var.export();
            }
            updater(var)
        } else {
            let mut var = ShellVariable::new(ShellValue::Unset(ShellValueUnsetType::Untyped));
            var.assign(value, false)?;
            if auto_export {
                var.export();
            }
            updater(&mut var)?;

            let name = self.name_to_add(name.into(), lookup_policy);
            self.add(name, var, scope_if_creating)
        }
    }

    /// Update an array element in the environment, or add it if it doesn't already exist.
    ///
    /// # Arguments
    ///
    /// * `name` - The name of the variable to update or add.
    /// * `index` - The index of the element to update or add.
    /// * `value` - The value to assign to the variable.
    /// * `updater` - A function to call to update the variable after assigning the value.
    /// * `lookup_policy` - The policy to use when looking up the variable.
    /// * `scope_if_creating` - The scope to create the variable in if it doesn't already exist.
    pub fn update_or_add_array_element<N: Into<String>>(
        &mut self,
        name: N,
        index: String,
        value: String,
        updater: impl Fn(&mut ShellVariable) -> Result<(), error::Error>,
        lookup_policy: EnvironmentLookup,
        scope_if_creating: EnvironmentScope,
    ) -> Result<(), error::Error> {
        let name = name.into();

        if let Some(var) = self.find_mut(&name, lookup_policy) {
            var.assign_at_index(index, value, false)?;
            updater(var)
        } else {
            let mut var = ShellVariable::new(ShellValue::Unset(ShellValueUnsetType::Untyped));
            var.assign(
                variables::ShellValueLiteral::Array(variables::ArrayLiteral(vec![(
                    Some(index),
                    value,
                )])),
                false,
            )?;
            updater(&mut var)?;

            let name = self.name_to_add(name, lookup_policy);
            self.add(name, var, scope_if_creating)
        }
    }

    /// Adds a variable to the environment.
    ///
    /// # Arguments
    ///
    /// * `name` - The name of the variable to add.
    /// * `var` - The variable to add.
    /// * `target_scope` - The scope to add the variable to.
    pub fn add<N: Into<String>>(
        &mut self,
        name: N,
        mut var: ShellVariable,
        target_scope: EnvironmentScope,
    ) -> Result<(), error::Error> {
        if self.export_variables_on_modification {
            var.export();
        }

        for (scope_type, map) in self.scopes.iter_mut().rev() {
            if *scope_type == target_scope {
                let prev_var = map.set(name, var);
                if prev_var.is_none() {
                    self.entry_count += 1;
                }

                return Ok(());
            }
        }

        Err(error::ErrorKind::MissingScopeForNewVariable.into())
    }

    /// Empties an ordinary string variable, keeping its storage, and returns the text to fill
    /// in. `None` when assigning to it involves more than replacing the text. With `global`,
    /// the variable must be a global one without attributes.
    pub(crate) fn plain_text(&mut self, name: &str, global: bool) -> Option<&mut String> {
        if self.export_variables_on_modification {
            return None;
        }
        let (scope, var) = self.get_mut(name)?;
        if global && !(scope == EnvironmentScope::Global && var.has_no_attributes()) {
            return None;
        }
        var.plain_text()
    }

    /// Sets a global variable in the environment.
    ///
    /// # Arguments
    ///
    /// * `name` - The name of the variable to set.
    /// * `var` - The variable to set.
    pub fn set_global<N: Into<String>>(
        &mut self,
        name: N,
        var: ShellVariable,
    ) -> Result<(), error::Error> {
        self.add(name, var, EnvironmentScope::Global)
    }

    /// Provides the user's login shell as the global `SHELL` when a script first reads it.
    /// Asking the directory service takes about a millisecond on macOS.
    pub(crate) fn set_login_shell_on_demand(&mut self) {
        self.scopes[0].1.login_shell = Some(OnceLock::new());
        self.entry_count += 1;
    }
}

const LOGIN_SHELL_NAME: &str = "SHELL";

fn login_shell() -> Option<(String, ShellVariable)> {
    let path = crate::sys::users::get_current_user_default_shell()?;
    let var = ShellVariable::new(path.to_string_lossy().to_string());
    Some((LOGIN_SHELL_NAME.into(), var))
}

/// Represents a map from names to shell variables.
#[derive(Clone, Debug, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ShellVariableMap {
    variables: crate::names::NameMap<ShellVariable>,
    /// The unassigned `SHELL`, resolved on first use. See
    /// [`ShellEnvironment::set_login_shell_on_demand`].
    #[cfg_attr(feature = "serde", serde(skip))]
    login_shell: Option<OnceLock<Option<(String, ShellVariable)>>>,
}

impl ShellVariableMap {
    //
    // Iterators/Getters
    //

    /// Returns an iterator over all the variables in the map.
    pub fn iter(&self) -> impl Iterator<Item = (&String, &ShellVariable)> {
        self.variables.iter().chain(self.pending_login_shell())
    }

    fn pending_login_shell(&self) -> Option<(&String, &ShellVariable)> {
        let (name, var) = self
            .login_shell
            .as_ref()?
            .get_or_init(login_shell)
            .as_ref()?;
        Some((name, var))
    }

    fn take_login_shell(&mut self, name: &str) -> Option<ShellVariable> {
        if name != LOGIN_SHELL_NAME {
            return None;
        }
        let cell = self.login_shell.take()?;
        cell.into_inner()
            .unwrap_or_else(login_shell)
            .map(|(_, var)| var)
    }

    /// Tries to retrieve an immutable reference to the variable with the given name.
    ///
    /// # Arguments
    ///
    /// * `name` - The name of the variable to retrieve.
    pub fn get(&self, name: &str) -> Option<&ShellVariable> {
        self.variables.get(name).or_else(|| {
            (name == LOGIN_SHELL_NAME)
                .then(|| self.pending_login_shell())?
                .map(|(_, var)| var)
        })
    }

    /// Tries to retrieve a mutable reference to the variable with the given name.
    ///
    /// # Arguments
    ///
    /// * `name` - The name of the variable to retrieve.
    pub fn get_mut(&mut self, name: &str) -> Option<&mut ShellVariable> {
        if let Some(var) = self.take_login_shell(name) {
            self.variables.insert(name.into(), var);
        }
        self.variables.get_mut(name)
    }

    //
    // Setters
    //

    /// Tries to unset the variable with the given name, returning the removed
    /// variable or None if it was not already set.
    ///
    /// # Arguments
    ///
    /// * `name` - The name of the variable to unset.
    pub fn unset(&mut self, name: &str) -> Option<ShellVariable> {
        let pending = self.take_login_shell(name);
        self.variables.remove(name).or(pending)
    }

    /// Sets a variable in the map.
    ///
    /// # Arguments
    ///
    /// * `name` - The name of the variable to set.
    /// * `var` - The variable to set.
    pub fn set<N: Into<String>>(&mut self, name: N, var: ShellVariable) -> Option<ShellVariable> {
        let name = name.into();
        let pending = self.take_login_shell(&name);
        self.variables.insert(name, var).or(pending)
    }
}

/// Checks if the given name is a valid variable name.
pub fn valid_variable_name(s: &str) -> bool {
    let mut bytes = s.bytes();
    matches!(bytes.next(), Some(b'a'..=b'z' | b'A'..=b'Z' | b'_'))
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_valid_variable_name() {
        assert!(!valid_variable_name(""));
        assert!(!valid_variable_name("1"));
        assert!(!valid_variable_name(" a"));
        assert!(!valid_variable_name(" "));

        assert!(valid_variable_name("_"));
        assert!(valid_variable_name("_a"));
        assert!(valid_variable_name("_1"));
        assert!(valid_variable_name("_a1"));
        assert!(valid_variable_name("a"));
        assert!(valid_variable_name("A"));
        assert!(valid_variable_name("a1"));
        assert!(valid_variable_name("A1"));
    }
}
