//! What mxv says when a signal cancelled a start and phase still waits for
//! docker to finish with a container.

use multiverse::phase::{COMPOSE_PATIENCE, Cancel};
use signal_hook::consts::SIGINT;

use crate::run_failures::hints::joined;

#[cfg(test)]
mod tests;

/// Says on standard error which units `cancel`, which `signal` has just set,
/// still waits for, and prints nothing when it waits for none. A person who
/// pressed Ctrl-C at a terminal also reads what a second one does.
///
/// A thread of its own prints the line, so a standard error that blocks holds
/// neither the stop nor the next signal. A line that cannot be written changes
/// nothing.
pub(super) fn tell(cancel: &Cancel, signal: i32) {
    let apps = cancel.waits_for();
    let units: Vec<&str> = apps.iter().map(|app| app.as_str()).collect();
    if units.is_empty() {
        return;
    }
    let again = signal == SIGINT && crate::stdin_is_terminal();
    let line = line(&units, again);
    let printing = std::thread::Builder::new()
        .name("mxv-waiting".to_owned())
        .spawn(move || crate::say(&[line]));
    drop(printing);
}

/// Returns the line that says that mxv waits for docker to finish with
/// `units`, and, when a person can press Ctrl-C `again`, what that does.
fn line(units: &[&str], again: bool) -> String {
    let containers = if units.len() == 1 {
        "its container"
    } else {
        "their containers"
    };
    let next = if again {
        " Press Ctrl-C again to stop now."
    } else {
        ""
    };
    format!(
        "Waiting up to {} seconds for docker to finish with {}, so that mxv can remove {containers}.{next}",
        COMPOSE_PATIENCE.as_secs(),
        joined(units)
    )
}
