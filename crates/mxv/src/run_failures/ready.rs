//! The message of a unit that missed its readiness timeout.

use std::fmt;

use multiverse::Waited;

/// Writes the message of [`super::RunFailure::NotReady`] for `process`,
/// which was not ready as `waited` says within `seconds`.
pub(super) fn fmt_not_ready(
    formatter: &mut fmt::Formatter<'_>,
    process: &str,
    waited: &Waited,
    seconds: u64,
) -> fmt::Result {
    match waited {
        Waited::Log { pattern } => write!(
            formatter,
            "the unit {process} wrote no log line that matches {} within {seconds} seconds, so mxv stopped it",
            multiverse::quoted(pattern)
        ),
        Waited::Port { port, number } => write!(
            formatter,
            "the unit {process} did not accept a connection on {port} (port {number}) within {seconds} seconds, so mxv stopped it"
        ),
        _ => write!(
            formatter,
            "the unit {process} was not ready within {seconds} seconds, so mxv stopped it"
        ),
    }
}
