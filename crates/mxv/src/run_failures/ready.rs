//! The message of a unit that missed its readiness timeout.

use std::fmt;
use std::path::Path;

use multiverse::Waited;

use crate::question::seen;

/// Writes the message of [`super::RunFailure::NotReady`] for `process`,
/// which was not ready as `waited` says within `seconds`, and whose log is
/// `log`.
pub(super) fn fmt_not_ready(
    formatter: &mut fmt::Formatter<'_>,
    process: &str,
    waited: &Waited,
    seconds: u64,
    log: Option<&Path>,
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
        Waited::Exit => {
            write!(
                formatter,
                "the oneshot {process} did not exit within {seconds} seconds, the fixed limit of a oneshot, so mxv stopped it"
            )?;
            match log {
                Some(log) => write!(formatter, "; its log is {}", seen(log)),
                None => Ok(()),
            }
        }
        _ => write!(
            formatter,
            "the unit {process} was not ready within {seconds} seconds, so mxv stopped it"
        ),
    }
}
