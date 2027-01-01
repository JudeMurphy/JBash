//! Facilities for configuring trap handlers.

use std::str::FromStr;
use std::{collections::HashMap, fmt::Display};

use itertools::Itertools as _;

use crate::{error, options::RuntimeOptions, sys};

/// Type of signal that can be trapped in the shell.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum TrapSignal {
    /// A system signal.
    Signal(sys::signal::Signal),
    /// The `DEBUG` trap.
    Debug,
    /// The `ERR` trap.
    Err,
    /// The `EXIT` trap.
    Exit,
    /// The `RETURN` trp.
    Return,
}

#[cfg(feature = "serde")]
impl serde::Serialize for TrapSignal {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        serializer.serialize_str(self.as_str())
    }
}

#[cfg(feature = "serde")]
impl<'de> serde::Deserialize<'de> for TrapSignal {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let s = String::deserialize(deserializer)?;
        Self::try_from(s.as_str()).map_err(serde::de::Error::custom)
    }
}

impl Display for TrapSignal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl TrapSignal {
    /// Returns all possible values of [`TrapSignal`].
    pub fn iterator() -> impl Iterator<Item = Self> {
        const SIGNALS: &[TrapSignal] = &[TrapSignal::Debug, TrapSignal::Err, TrapSignal::Exit];

        let iter = itertools::chain!(
            SIGNALS.iter().copied(),
            sys::signal::Signal::iterator().map(TrapSignal::Signal)
        );

        iter
    }

    /// Converts [`TrapSignal`] into its corresponding signal name as a [`&'static str`](str)
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Signal(s) => s.as_str(),
            Self::Debug => "DEBUG",
            Self::Err => "ERR",
            Self::Exit => "EXIT",
            Self::Return => "RETURN",
        }
    }
}

/// Formats [`Iterator<Item = TrapSignal>`](TrapSignal)  to the provided writer.
///
/// # Arguments
///
/// * `f` - Any type that implements [`std::io::Write`].
/// * `it` - An iterator over the signals that will be formatted into the `f`.
pub fn format_signals(
    mut f: impl std::io::Write,
    it: impl Iterator<Item = TrapSignal>,
) -> Result<(), error::Error> {
    let it = it
        .filter_map(|s| i32::try_from(s).ok().map(|n| (s, n)))
        .sorted_by(|a, b| Ord::cmp(&a.1, &b.1))
        .format_with("\n", |s, f| f(&format_args!("{}) {}", s.1, s.0)));
    write!(f, "{it}")?;
    Ok(())
}

// implement s.parse::<TrapSignal>()
impl FromStr for TrapSignal {
    type Err = error::Error;
    fn from_str(s: &str) -> Result<Self, <Self as FromStr>::Err> {
        if let Ok(n) = s.parse::<i32>() {
            Self::try_from(n)
        } else {
            Self::try_from(s)
        }
    }
}

// from a signal number
impl TryFrom<i32> for TrapSignal {
    type Error = error::Error;
    fn try_from(value: i32) -> Result<Self, Self::Error> {
        // NOTE: DEBUG and ERR are real-time signals, defined based on NSIG or SIGRTMAX (is not
        // available on bsd-like systems),
        // and don't have persistent numbers across platforms, so we skip them here.
        Ok(match value {
            0 => Self::Exit,
            value => Self::Signal(
                sys::signal::Signal::try_from(value)
                    .map_err(|_| error::ErrorKind::InvalidSignal(value.to_string()))?,
            ),
        })
    }
}

// from a signal name
impl TryFrom<&str> for TrapSignal {
    type Error = error::Error;
    fn try_from(value: &str) -> Result<Self, Self::Error> {
        #[allow(unused_mut, reason = "only mutated on some platforms")]
        let mut s = value.to_ascii_uppercase();

        Ok(match s.as_str() {
            "DEBUG" => Self::Debug,
            "ERR" => Self::Err,
            "EXIT" => Self::Exit,
            "RETURN" => Self::Return,
            _ => {
                // Bash compatibility:
                // support for signal names without the `SIG` prefix, for example `HUP` -> `SIGHUP`
                if !s.starts_with("SIG") {
                    s.insert_str(0, "SIG");
                }
                sys::signal::Signal::from_str(s.as_str())
                    .map(TrapSignal::Signal)
                    .map_err(|_| error::ErrorKind::InvalidSignal(value.into()))?
            }
        })
    }
}

/// Error type used when failing to convert a `TrapSignal` to a number.
#[derive(Debug, Clone, Copy)]
pub struct TrapSignalNumberError;

impl TryFrom<TrapSignal> for i32 {
    type Error = TrapSignalNumberError;
    fn try_from(value: TrapSignal) -> Result<Self, Self::Error> {
        Ok(match value {
            TrapSignal::Signal(s) => s as Self,
            TrapSignal::Exit => 0,
            _ => return Err(TrapSignalNumberError),
        })
    }
}

/// A handler for a trap signal.
#[derive(Clone, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct TrapHandler {
    /// The source text of the command to invoke.
    pub command: String,
    /// Source information for where the trap handler was defined.
    pub source_info: crate::SourceInfo,
}

/// Configuration for trap handlers in the shell.
#[derive(Clone, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct TrapHandlerConfig {
    /// Registered handlers for traps; maps signal type to command.
    handlers: HashMap<TrapSignal, TrapHandler>,
    #[cfg(target_os = "macos")]
    #[cfg_attr(feature = "serde", serde(skip))]
    pub(crate) saved: sys::unix::pending::Saved,
    #[cfg_attr(feature = "serde", serde(skip))]
    pub(crate) changed: bool,
    /// JBash: the shell's `EXIT` handler has started. It runs once.
    #[cfg_attr(feature = "serde", serde(skip))]
    pub(crate) exited: bool,
    /// JBash: the `ERR`, `DEBUG` and `RETURN` handlers of those who called a function, with the
    /// depth of the call.
    #[cfg_attr(feature = "serde", serde(skip))]
    outer: Vec<(usize, TrapSignal, TrapHandler)>,
    /// JBash: `$?` before the last `return`, which a `RETURN` handler sees.
    #[cfg_attr(feature = "serde", serde(skip))]
    pub(crate) before_return: u8,
    /// JBash: signals that came while their own handler ran, as bits.
    #[cfg_attr(feature = "serde", serde(skip))]
    pub(crate) again: u32,
    /// JBash: the `DEBUG` handler has run for the next command, in the shell that started this one.
    #[cfg_attr(feature = "serde", serde(skip))]
    pub(crate) seen: bool,
    /// JBash: handlers of the shell this one is a subshell of. They are listed, but don't run.
    #[cfg_attr(feature = "serde", serde(skip))]
    inherited: std::collections::HashSet<TrapSignal>,
    /// JBash: set in the shell of a background job that is a process of its own.
    #[cfg_attr(feature = "serde", serde(skip))]
    pub(crate) own_process: bool,
    /// JBash: set in shell code that runs in the background.
    #[cfg_attr(feature = "serde", serde(skip))]
    pub(crate) background: Option<std::sync::Arc<crate::background::Background>>,
}

/// JBash: tells a waiting builtin that a signal with a handler has arrived.
pub struct Watch(pub(crate) Option<std::sync::Arc<crate::background::Background>>);

impl Watch {
    /// Returns the number of a signal whose handler is still to run.
    pub fn signal(&self) -> Option<i32> {
        match &self.0 {
            Some(background) => background.pending(),
            #[cfg(target_os = "macos")]
            None => sys::unix::pending::first(),
            #[cfg(not(target_os = "macos"))]
            None => None,
        }
    }
}

/// JBash: returns whether the caller of the shell ignores the signal. As in Bash, a script can
/// then neither handle it nor bring it back.
fn ignored_by_caller(signal: TrapSignal) -> bool {
    #[cfg(target_os = "macos")]
    return matches!(signal, TrapSignal::Signal(signal)
        if sys::unix::pending::ignored_by_caller() & 1 << signal as u32 != 0);
    #[cfg(not(target_os = "macos"))]
    false
}

/// JBash: lets a script handle also what the caller ignores, as in an interactive shell of Bash.
pub fn handle_ignored_signals() {
    #[cfg(target_os = "macos")]
    let _ = sys::unix::pending::IGNORED.set(0);
}

/// JBash: lets SIGCHLD through, also where the caller of the shell blocks it, as Bash does. Without
/// it the shell would wait for its programs for ever. Call this before there are other threads.
pub fn unblock_sigchld() {
    #[cfg(unix)]
    let _ = nix::sys::signal::SigSet::from(nix::sys::signal::Signal::SIGCHLD).thread_unblock();
}

/// JBash: waits for a signal that ends the shell although it has an `EXIT` handler to run, and
/// returns its number. Let [`crate::Shell::end_by_signal`] follow.
pub async fn ended_by_signal() -> i32 {
    #[cfg(target_os = "macos")]
    return sys::unix::pending::ended().await;
    #[cfg(not(target_os = "macos"))]
    std::future::pending().await
}

/// JBash: returns whether functions and subshells start with the signal's handler, which `set -E`
/// and `set -T` ask for.
const fn passes_on(options: &RuntimeOptions, signal: TrapSignal) -> bool {
    match signal {
        TrapSignal::Err => options.shell_functions_inherit_err_trap,
        TrapSignal::Debug | TrapSignal::Return => {
            options.shell_functions_inherit_debug_and_return_traps
        }
        TrapSignal::Exit | TrapSignal::Signal(_) => false,
    }
}

impl TrapHandlerConfig {
    /// JBash: returns the configuration a subshell starts with.
    pub(crate) fn for_subshell(&self, options: &RuntimeOptions) -> Self {
        let mut config = self.clone();
        config.background = None;
        config.own_process = false;
        config.exited = false;
        config.again = 0;
        config.seen = false;
        config.outer.clear();
        config.inherited = self
            .handlers
            .iter()
            .filter(|(signal, handler)| {
                !handler.command.is_empty()
                    && (self.is_inherited(**signal) || !passes_on(options, **signal))
            })
            .map(|(signal, _)| *signal)
            .collect();
        config
    }

    /// JBash: takes away what a function doesn't have from its caller.
    pub(crate) fn enter_function(&mut self, depth: usize, options: &RuntimeOptions) {
        let inherited = &self.inherited;
        let taken = self.handlers.extract_if(|signal, handler| {
            !matches!(signal, TrapSignal::Exit | TrapSignal::Signal(_))
                && !handler.command.is_empty()
                && !passes_on(options, *signal)
                && !inherited.contains(signal)
        });
        self.outer
            .extend(taken.map(|(signal, handler)| (depth, signal, handler)));
    }

    /// JBash: gives the caller of a function its handlers back. As in Bash 5.3 those stay that the
    /// function has set.
    pub(crate) fn leave_function(&mut self, depth: usize) {
        while let Some((_, signal, handler)) = self.outer.pop_if(|(at, ..)| *at == depth) {
            self.handlers.entry(signal).or_insert(handler);
        }
    }

    /// JBash: returns whether the caller of a function has a handler that the function doesn't have.
    pub(crate) const fn has_outer(&self) -> bool {
        !self.outer.is_empty()
    }

    /// JBash: returns whether the signal's handler belongs to the shell this one came from.
    pub(crate) fn is_inherited(&self, signal: TrapSignal) -> bool {
        self.inherited.contains(&signal)
    }

    /// JBash: returns the signal's handler, unless it belongs to the shell this one came from.
    pub(crate) fn own_handler(&self, signal: TrapSignal) -> Option<&TrapHandler> {
        self.handlers
            .get(&signal)
            .filter(|_| !self.is_inherited(signal))
    }

    /// JBash: returns whether a command that fails runs a handler here. As every command asks, it
    /// looks through the few handlers, which takes less than hashing.
    pub(crate) fn handles_failures(&self) -> bool {
        self.handlers.iter().any(|(signal, handler)| {
            *signal == TrapSignal::Err
                && !handler.command.is_empty()
                && !self.is_inherited(TrapSignal::Err)
        })
    }

    /// JBash: returns whether a signal from outside runs a handler here.
    pub(crate) fn catches_signals(&self) -> bool {
        self.handlers.iter().any(|(signal, handler)| {
            matches!(signal, TrapSignal::Signal(_))
                && !handler.command.is_empty()
                && !self.is_inherited(*signal)
        })
    }

    fn update(&mut self, signal: TrapSignal) {
        self.changed = true;
        self.seen = false;
        self.inherited.remove(&signal);
        if let Some(background) = &self.background {
            background.set_handled(self);
        }
    }

    /// JBash: returns whether no handler is registered.
    pub(crate) fn is_empty(&self) -> bool {
        self.handlers.is_empty()
    }

    /// Iterates over the registered handlers for trap signals.
    /// JBash: in the order of Bash, and with the signals that the caller of the shell ignores.
    pub fn iter_handlers(&self) -> impl Iterator<Item = (TrapSignal, &TrapHandler)> {
        let signals = (1..32).filter_map(|number| TrapSignal::try_from(number).ok());
        let last = [TrapSignal::Debug, TrapSignal::Err, TrapSignal::Return];
        itertools::chain!([TrapSignal::Exit], signals, last)
            .filter_map(|signal| Some((signal, self.get_handler(signal)?)))
    }

    /// Tries to find the handler associated with the given signal.
    ///
    /// # Arguments
    ///
    /// * `signal_type` - The type of signal to get the handler for.
    pub fn get_handler(&self, signal_type: TrapSignal) -> Option<&TrapHandler> {
        static IGNORE: std::sync::LazyLock<TrapHandler> =
            std::sync::LazyLock::new(Default::default);
        let handler = self.handlers.get(&signal_type);
        handler.or_else(|| ignored_by_caller(signal_type).then(|| &*IGNORE))
    }

    /// Returns whether a handler is registered for the given signal.
    pub fn handles(&self, signal_type: TrapSignal) -> bool {
        self.handlers.contains_key(&signal_type)
    }

    /// Registers a handler for a trap signal.
    ///
    /// # Arguments
    ///
    /// * `signal_type` - The type of signal to register a handler for.
    /// * `command` - The command to execute when the signal is trapped.
    /// * `source_info` - The source info for where the trap handler was defined.
    pub fn register_handler(
        &mut self,
        signal_type: TrapSignal,
        command: String,
        source_info: crate::SourceInfo,
    ) {
        if ignored_by_caller(signal_type) {
            return;
        }
        let _ = self.handlers.insert(
            signal_type,
            TrapHandler {
                command,
                source_info,
            },
        );
        self.update(signal_type);
    }

    /// Removes handlers for a trap signal.
    ///
    /// # Arguments
    ///
    /// * `signal_type` - The type of signal to remove handlers for.
    pub fn remove_handlers(&mut self, signal_type: TrapSignal) {
        if ignored_by_caller(signal_type) {
            return;
        }
        self.handlers.remove(&signal_type);
        self.update(signal_type);
    }
}
