//! The line that names a unit which `mxv up` or `mxv restart` has waited long
//! for, so a person at the terminal sees what the command does.
//!
//! The line goes to standard error only when crumbkit allows progress, so a
//! pipe, a file and `--json` never hold it. Every text of it is in
//! [`sentence`].

use std::time::Duration;

use crumbkit::Run;
use multiverse::{Waited, printable};

use super::Context;

/// How long mxv waits for a unit before it says so.
const LONG: Duration = Duration::from_secs(3);

/// Has a start of `context` name each unit that it has waited for longer than
/// [`LONG`], when `output` allows progress.
pub(super) fn tell_of_long_waits(output: &Run, context: &mut Context) {
    if output.progress_allowed() {
        context.runs = context
            .runs
            .clone()
            .with_wait_notice(LONG, |unit, waited, limit| {
                crate::progress(&sentence(unit, waited, limit));
            });
    }
}

/// Returns the line that says that mxv waits for `unit` until `waited`, for at
/// most `limit`. The limit is more than [`LONG`], because a shorter one ends the
/// wait before the line comes.
fn sentence(unit: &str, waited: &Waited, limit: Duration) -> String {
    let until = match waited {
        Waited::Port { number, .. } => format!("accept connections on port {number}"),
        Waited::Log { .. } => "write the log line that says it is ready".to_owned(),
        Waited::Exit => "finish".to_owned(),
        Waited::Service | _ => "be ready".to_owned(),
    };
    format!(
        "mxv waits up to {} seconds for {} to {until}.",
        limit.as_secs(),
        printable(unit)
    )
}

#[cfg(test)]
mod tests;
