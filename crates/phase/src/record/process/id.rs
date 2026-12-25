//! The ids of processes and process groups that phase may signal, checked
//! when they are made.

use std::fmt;
use std::io;

use rustix::process::Pid;

/// A process id that phase may signal. It is never 0, which `kill(2)` reads
/// as the caller's own group, never 1, which is init and which as a group
/// id makes `kill(2)` signal every process the caller may signal, and never
/// an id past `i32::MAX`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ProcessId(pub(super) Pid);

/// A process group id that may be signalled, with the same limits as
/// [`ProcessId`]: a group of 0 names the caller's own group and a group of
/// 1 makes `kill(2)` signal every process the caller may signal.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ProcessGroup(pub(super) Pid);

/// The refusal of an id that [`ProcessId`] or [`ProcessGroup`] does not
/// accept: 0, 1, or an id past `i32::MAX`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BadProcessId {
    /// The refused id.
    pub id: u32,
}

impl fmt::Display for BadProcessId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "phase refuses to signal the id {}, because 0, 1 and ids past {} name no single process or group",
            self.id,
            i32::MAX
        )
    }
}

impl std::error::Error for BadProcessId {}

impl From<BadProcessId> for io::Error {
    fn from(refused: BadProcessId) -> Self {
        Self::new(io::ErrorKind::InvalidInput, refused)
    }
}

impl ProcessId {
    /// Returns `pid` as an id that may be signalled.
    ///
    /// # Errors
    ///
    /// Returns [`BadProcessId`] for 0, 1 and any id past `i32::MAX`.
    pub fn new(pid: u32) -> Result<Self, BadProcessId> {
        checked(pid).map(Self)
    }

    /// Returns the id as a number.
    #[must_use]
    pub fn get(self) -> u32 {
        self.0.as_raw_nonzero().get().unsigned_abs()
    }
}

impl ProcessGroup {
    /// Returns `group` as a group id that may be signalled.
    ///
    /// # Errors
    ///
    /// Returns [`BadProcessId`] for 0, 1 and any id past `i32::MAX`.
    pub fn new(group: u32) -> Result<Self, BadProcessId> {
        checked(group).map(Self)
    }

    /// Returns the id as a number.
    #[must_use]
    pub fn get(self) -> u32 {
        self.0.as_raw_nonzero().get().unsigned_abs()
    }
}

/// Returns `id` as rustix's process id when it is above 1 and at most
/// `i32::MAX`.
pub(super) fn checked(id: u32) -> Result<Pid, BadProcessId> {
    i32::try_from(id)
        .ok()
        .filter(|raw| *raw > 1)
        .and_then(Pid::from_raw)
        .ok_or(BadProcessId { id })
}
