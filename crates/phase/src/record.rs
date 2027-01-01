//! The run record and sweep.
//!
//! phase writes a run record (`phase/run/v8`) for each workspace, keyed by
//! its stable id, before it creates anything. The record names every
//! keeper and app process by pid, process start time and process group, and
//! the hash of the plan that started them. It holds no environment value.
//! The `store` module writes the record atomically (DUR-1) and takes the
//! workspace's lifecycle lock (DUR-2), and `sweep` reads the record and
//! stops what a crashed run left behind, removing only what the record names
//! and still matches (DUR-4).

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::name::{AppName, ProcessName};

pub(crate) mod process;
pub(crate) mod run;
pub(crate) mod store;
pub(crate) mod sweep;
#[cfg(test)]
pub(crate) mod testing;

#[cfg(test)]
mod tests;

/// How phase finds a running process: by pid and start time.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase", deny_unknown_fields)]
#[non_exhaustive]
pub enum Handle {
    /// A host process, which phase matches by its pid and its start time
    /// together, so a reused pid is never mistaken for it.
    #[non_exhaustive]
    Pid {
        /// The process id.
        pid: u32,
        /// When the process started, in microseconds: since the Unix epoch
        /// on macOS, and since the machine booted on Linux, where the
        /// kernel counts a process's start in clock ticks. phase only
        /// compares it with the start time it reads again.
        started_at_us: u64,
    },
}

impl Handle {
    /// Returns the handle of the host process `pid` that started at
    /// `started_at_us`, in the unit that [`Handle::Pid`] describes.
    #[must_use]
    pub const fn pid(pid: u32, started_at_us: u64) -> Self {
        Self::Pid { pid, started_at_us }
    }
}

/// The text is not 64 lowercase hexadecimal digits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct BadHex;

impl fmt::Display for BadHex {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("the text is not 64 lowercase hexadecimal digits")
    }
}

/// Returns `text` when it is 64 lowercase hexadecimal digits, the form of a
/// 32-byte digest.
pub(crate) fn hex_id(text: String) -> Result<String, BadHex> {
    if text.len() == 64
        && text
            .chars()
            .all(|character| matches!(character, '0'..='9' | 'a'..='f'))
    {
        Ok(text)
    } else {
        Err(BadHex)
    }
}

/// What `sweep` found and did.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct Swept {
    /// One entry per keeper or process that the run record names.
    pub items: Vec<SweptItem>,
}

impl Swept {
    /// Returns the result of a sweep that found `items`.
    #[must_use]
    pub const fn new(items: Vec<SweptItem>) -> Self {
        Self { items }
    }
}

/// Whether a swept host process is an app's process or the keeper of one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
#[non_exhaustive]
pub enum Role {
    /// The keeper of the process.
    Keeper,
    /// The process on the host.
    Process,
}

/// One process that the run record names, and what `sweep` did to it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct SweptItem {
    /// The app.
    pub app: AppName,
    /// The process.
    pub process: ProcessName,
    /// Whether the item is the process or its keeper.
    pub role: Role,
    /// How phase found it, or `None` when the run record names it as
    /// planned and nothing of it was found.
    pub handle: Option<Handle>,
    /// What `sweep` did.
    pub outcome: SweepOutcome,
}

impl SweptItem {
    /// Returns the item for `process` of `app` in `role`, found by
    /// `handle`, to which `sweep` did `outcome`.
    #[must_use]
    pub const fn new(
        app: AppName,
        process: ProcessName,
        role: Role,
        handle: Option<Handle>,
        outcome: SweepOutcome,
    ) -> Self {
        Self {
            app,
            process,
            role,
            handle,
            outcome,
        }
    }
}

/// What `sweep` did to one recorded process.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
#[non_exhaustive]
pub enum SweepOutcome {
    /// `sweep` stopped it and checked that it is gone.
    Stopped,
    /// `sweep --dry-run` would stop it.
    WouldStop,
    /// It was already gone.
    Gone,
    /// The pid is in use by a process with another start time, so it is not
    /// the recorded process, and `sweep` left it alone.
    PidReused,
    /// phase may not read the process that has the pid, as inside a
    /// sandbox, so it cannot tell whether that is the recorded process.
    /// `sweep` left it alone, and the run record keeps it unchanged.
    ///
    /// `sweep` also reports this for a host entry whose recorded pid or
    /// group is 0 or 1, which phase never signals. Such an entry stays in
    /// the run record, and every later `sweep` reports it again, until
    /// someone removes it from the record by hand.
    Unknown,
    /// It was still there after `KILL` and the kill wait, so the run record
    /// keeps it and `sweep` can try again.
    Unstoppable,
}
