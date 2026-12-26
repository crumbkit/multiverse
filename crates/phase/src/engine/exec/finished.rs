//! How a command that `exec` ran ended.

use std::process::ExitStatus;

use crumbkit_process::{ChildFinished, Outcome, Status};

/// How a command that [`Phase::exec`](crate::Phase::exec) ran ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ExecOutcome {
    /// The command ended by itself.
    Ended,
    /// The request's deadline passed, and phase stopped the command.
    TimedOut,
    /// The cancel flag was set, and phase stopped the command, or started
    /// none.
    Cancelled,
}

/// What [`Phase::exec`](crate::Phase::exec) reports of a command that it
/// ran: how it ended, its status, and whether processes outlived it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExecFinished {
    /// How the command ended.
    outcome: ExecOutcome,
    /// The command's own status.
    pub(super) status: Status,
    /// Whether processes of its group still ran when it ended by itself.
    survivors: bool,
}

impl ExecFinished {
    /// Returns how the command ended.
    #[must_use]
    pub const fn outcome(&self) -> ExecOutcome {
        self.outcome
    }

    /// Returns the command's own status: its exit code, or the signal that
    /// ended it. A command that a cancel kept from starting has the status
    /// of a command that `TERM` ended, so a caller handles a cancel before
    /// the start as it handles one just after it.
    #[must_use]
    pub const fn status(&self) -> Status {
        self.status
    }

    /// Returns the command's status as the standard library's type, as
    /// [`exit_status`](crate::exit_status) gives it.
    #[must_use]
    pub fn exit_status(&self) -> ExitStatus {
        crate::exit::exit_status(self.status)
    }

    /// Returns true when the command ended by itself while other processes
    /// of its process group or session still ran, which phase then
    /// stopped. A command in the caller's process group, and one that phase
    /// stopped, give false.
    #[must_use]
    pub const fn survivors(&self) -> bool {
        self.survivors
    }
}

/// The number of `SIGTERM`, the status of a command that a cancel kept from
/// starting.
const SIGTERM: i32 = 15;

/// Returns the end of a command that a cancel kept from starting. Its
/// status is that of a command that `TERM` ended, so a caller handles a
/// cancel before the start as it handles one just after it.
pub(super) const fn never_started() -> ExecFinished {
    ExecFinished {
        outcome: ExecOutcome::Cancelled,
        status: Status::Signal(SIGTERM),
        survivors: false,
    }
}

/// Returns phase's report of a run that `crumbkit_process::run` followed to
/// its end.
pub(super) fn finished(ran: &ChildFinished) -> ExecFinished {
    let outcome = match ran.outcome() {
        Outcome::Ended(_) => ExecOutcome::Ended,
        Outcome::TimedOut => ExecOutcome::TimedOut,
        // The run keeps no output, so no stream passes a limit, and a stop
        // comes only from the cancel flag.
        Outcome::Stopped(_) | _ => ExecOutcome::Cancelled,
    };
    ExecFinished {
        outcome,
        // A run starts no child only when its cancel was already set.
        status: ran.status().unwrap_or(Status::Signal(SIGTERM)),
        survivors: ran.survivors(),
    }
}
