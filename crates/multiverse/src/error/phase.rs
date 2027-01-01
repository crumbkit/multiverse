//! Turns a failure that phase reports into this crate's [`Error`].

use std::fmt;
use std::io;
use std::path::PathBuf;

use super::Error;
use crate::printable::printable;

/// A failure of phase is the failure of the same kind that mxv's own
/// runner had, so mxv's codes stay the same where phase reports the same
/// fact, and is [`Error::Phase`] otherwise. phase's lock is not mxv's, so
/// its `Busy` names the run record that phase locks.
impl Error {
    /// Returns the failure of `error`, which phase reported for the
    /// workspace whose run record is `run_record`.
    pub(crate) fn of_phase(error: phase::PhaseError, run_record: PathBuf) -> Self {
        use phase::PhaseError as P;
        match error {
            P::Busy { .. } => Self::Busy { path: run_record },
            P::GrantsBusy { path, .. } => Self::GrantsBusy { path },
            P::RecordUnreadable { path, reason, .. } => Self::StateUnreadable {
                path,
                source: io::Error::other(reason),
            },
            P::StateUnwritable { path, source, .. } => Self::Unwritable { path, source },
            P::LogUnreadable { path, source, .. } => Self::StateUnreadable { path, source },
            P::ProcessTable { message, .. } => Self::ProcessTable { message },
            P::ProcessUnstartable { app, reason, .. } => Self::ProcessUnstartable {
                process: app.to_string(),
                source: io::Error::other(reason),
            },
            P::NotBuilt { .. }
            | P::Environment { .. }
            | P::NewerRecord { .. }
            | P::GrantsUnreadable { .. }
            | P::NewerGrants { .. }
            | P::KeeperUnstartable { .. }
            | P::NotRunnable { .. }
            | P::UnknownTarget { .. }
            | P::ExecUnstartable { .. }
            | P::ExecNeedsTerminal { .. }
            | P::Unplanned { .. } => Self::Phase {
                code: error.code(),
                message: error.to_string(),
            },
            _ => Self::Phase {
                code: error.code(),
                message: error.to_string(),
            },
        }
    }
}

/// Writes the failure of phase with the code `code`, which `message`
/// describes.
pub(super) fn describe(
    formatter: &mut fmt::Formatter<'_>,
    code: &str,
    message: &str,
) -> fmt::Result {
    write!(
        formatter,
        "phase failed with {code}: {}",
        printable(message)
    )
}
