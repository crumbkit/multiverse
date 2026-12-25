//! The message of a unit that missed its readiness timeout, and what became
//! of a unit that did not become ready.

use std::fmt;
use std::path::Path;

use multiverse::Waited;
use multiverse::phase::StartedBy;

use crate::question::seen;

/// Writes the message of [`super::RunFailure::NotReady`] for `process`,
/// which was not ready as `waited` says within `seconds`, and whose log is
/// `log`. `started_by` says whether mxv stopped it.
pub(super) fn fmt_not_ready(
    formatter: &mut fmt::Formatter<'_>,
    process: &str,
    waited: &Waited,
    seconds: u64,
    (log, started_by): (Option<&Path>, StartedBy),
) -> fmt::Result {
    let then = stopped_or_running(started_by, "it");
    match waited {
        Waited::Log { pattern } => write!(
            formatter,
            "the unit {process} wrote no log line that matches {} within {seconds} seconds, {then}",
            multiverse::quoted(pattern)
        ),
        Waited::Port { port, number } => write!(
            formatter,
            "the unit {process} did not accept a connection on {port} (port {number}) within {seconds} seconds, {then}"
        ),
        Waited::Exit => {
            write!(
                formatter,
                "the oneshot {process} did not exit within {seconds} seconds, the fixed limit of a oneshot, {then}"
            )?;
            match log {
                Some(log) => write!(formatter, "; its log is {}", seen(log)),
                None => Ok(()),
            }
        }
        Waited::Service | _ => write!(
            formatter,
            "the unit {process} was not ready within {seconds} seconds, {then}"
        ),
    }
}

/// Returns the clause that says what became of `unit`, which did not become
/// ready: mxv stops what it started, and leaves running what an earlier
/// command started.
pub(super) fn stopped_or_running(started_by: StartedBy, unit: &str) -> String {
    match started_by {
        StartedBy::EarlierOperation => {
            format!("and {unit} keeps running, because an earlier command started it")
        }
        StartedBy::ThisOperation | _ => format!("so mxv stopped {unit}"),
    }
}
