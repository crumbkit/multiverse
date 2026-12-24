//! What a readiness probe checks, and the watch of a process that has none.

use std::time::Instant;

use crate::cancel::Cancel;
use crate::clock::{POLL_INTERVAL, now, pause};
use crate::engine::probe::{Check, HostExec, LogLines, LogWatch, Outcome};
use crate::error::PhaseError;
use crate::plan::probe::{HttpStatus, LogPattern, ProbeCheck};
use crate::plan::{AppPlan, ProcessPlan};

/// Returns the check of `probe` against `process` of `app`.
pub(super) fn check<'a>(
    app: &AppPlan,
    process: &ProcessPlan,
    probe: &'a ProbeCheck,
    exec: &'a HostExec<'a>,
    lines: &'a mut dyn LogLines,
) -> Result<Check<'a>, PhaseError> {
    let unusable = |reason: String| PhaseError::ProcessUnstartable {
        app: app.name.clone(),
        process: process.name.clone(),
        reason,
    };
    let port = |name: Option<&crate::name::PortName>| {
        name.and_then(|name| app.ports.get(name))
            .map(|port| port.get())
            .ok_or_else(|| {
                unusable("the readiness probe's port is not one of the app's".to_owned())
            })
    };
    Ok(match probe {
        ProbeCheck::Http { path, status, json } => Check::Http {
            port: port(process.port.as_ref())?,
            path,
            status: status.map(HttpStatus::get),
            json,
        },
        ProbeCheck::Tcp { port: name } => Check::Tcp {
            port: port(Some(name))?,
        },
        ProbeCheck::Command { run } => Check::Command { run, exec },
        ProbeCheck::Log { pattern } => Check::Log {
            watch: LogWatch::new(
                LogPattern::new(pattern).map_err(|error| unusable(error.to_string()))?,
            ),
            lines,
        },
    })
}

/// Watches a process that has no readiness probe until `until`, and
/// returns [`Outcome::Ended`] when it ends first.
pub(super) fn watch(until: Instant, ended: &mut dyn FnMut() -> bool, cancel: &Cancel) -> Outcome {
    loop {
        if cancel.is_cancelled() {
            return Outcome::Cancelled;
        }
        if ended() {
            return Outcome::Ended;
        }
        let left = until.saturating_duration_since(now());
        if left.is_zero() {
            return Outcome::Ready;
        }
        pause(POLL_INTERVAL.min(left));
    }
}
