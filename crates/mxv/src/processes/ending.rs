//! The last lines of an `mxv up` or `mxv restart` that left a unit out or
//! failed: the end of the log of the unit that failed, which units did not
//! start or were stopped, what of the workspace runs, and the `mxv down` that
//! stops it.
//!
//! A log line is the unit's own text, so it can hold anything: a secret, or
//! words that tell a coding agent what to do. The library hid the secret values
//! that mxv knows. Each quoted line starts with the unit's name and `|`, so
//! none can pass for a line of mxv, such as one that starts with `help:`, and
//! each stays one line of at most [`QUOTED_CHARACTERS`] characters. A narrow
//! terminal wraps such a line, and the rest of it then stands on a row without
//! the prefix.

use crumbkit::Call;
use multiverse::{FailedStart, Manifest, printable};

use super::Context;
use crate::proxy::Served;
use crate::run_failures::hints::joined;

/// The most characters of a log line that a failed start prints, after each
/// control and format character took the characters of its escape.
const QUOTED_CHARACTERS: usize = 200;

/// The start that failed and ended the command.
#[derive(Debug)]
pub(super) struct Failed {
    /// The unit that failed, the last lines of its log, and the units that are
    /// down after it.
    pub(super) start: FailedStart,
    /// Whether a process group may be left that `mxv down` does not stop, so
    /// the last line offers none.
    pub(super) group_left: bool,
}

impl Failed {
    /// Returns what a restart says when it fails while it stops the units
    /// `stopping` of `manifest`, or every unit for `None`, or before phase
    /// reports their start. It returns `None` when the restart stops none.
    pub(super) fn of_restart(manifest: &Manifest, stopping: Option<&[String]>) -> Option<Self> {
        let mut start = FailedStart::default();
        start.not_started = match stopping {
            Some(names) => names.to_vec(),
            None => manifest
                .start_order(&[])
                .unwrap_or_default()
                .iter()
                .map(ToString::to_string)
                .collect(),
        };
        (!start.not_started.is_empty()).then_some(Self {
            start,
            group_left: true,
        })
    }
}

/// Leaves in `served` the last lines of a command that failed because a unit did
/// not start: the end of that unit's log, only with the default text, which
/// units are down, and what runs. It says nothing after another failure.
pub(super) fn failed(context: &Context, served: &mut Served) {
    let Some(Failed { start, group_left }) = &context.failed else {
        return;
    };
    if context.text {
        for line in quote(&start.unit, &start.last_lines) {
            served.end_with(line);
        }
    }
    // The failure names the unit, so the line names only the others.
    if let Ok(running) = context.runs.running(&context.workspace) {
        let workspace = context.workspace.name.as_str();
        let down = down(
            &start.not_started,
            &start.stopped,
            &running,
            context.restart,
        );
        if *group_left {
            // The failure names the unit whose group is left, and phase cannot
            // tell what of it runs. A failed stop of a restart gives no unit.
            let others: Vec<&str> = running
                .iter()
                .filter(|unit| !start.unit.is_empty() && **unit != start.unit)
                .map(String::as_str)
                .collect();
            let mut words = vec![down];
            words.retain(|clause| !clause.is_empty());
            if !others.is_empty() {
                words.push(runs(&others));
            }
            if !words.is_empty() {
                served.end_with(format!("mxv: {}.", words.join(". ")));
            }
        } else {
            served.end_with(line(workspace, &down, &running));
        }
    }
}

/// Returns the lines that quote `last_lines`, the last lines that `unit` wrote
/// to its log, or none when there are none.
fn quote(unit: &str, last_lines: &[String]) -> Vec<String> {
    if last_lines.is_empty() {
        return Vec::new();
    }
    let heading = format!("mxv: the last lines that {unit} wrote to its log:");
    let quoted = last_lines.iter().map(|text| {
        let shown = printable(text);
        match shown.char_indices().nth(QUOTED_CHARACTERS) {
            Some((end, _)) => format!("  {unit} | {}…", shown.get(..end).unwrap_or_default()),
            None => format!("  {unit} | {shown}"),
        }
    });
    std::iter::once(heading).chain(quoted).collect()
}

/// Leaves in `served` the last line of a command whose units `left_out` did
/// not start, when there are any. It says nothing when mxv cannot read what
/// runs.
pub(super) fn end(context: &Context, left_out: &[String], served: &mut Served) {
    if left_out.is_empty() {
        return;
    }
    if let Ok(running) = context.runs.running(&context.workspace) {
        let workspace = context.workspace.name.as_str();
        let down = down(left_out, &[], &running, context.restart);
        served.end_with(line(workspace, &down, &running));
    }
}

/// Returns the words about the units that are down: `left_out`, which did not
/// start, or did not `restart`, and `stopped`, which mxv started and then
/// stopped. It returns no words when there are none. `running` holds the units
/// that run.
fn down(left_out: &[String], stopped: &[String], running: &[String], restart: bool) -> String {
    let down = |unit: &&String| !running.contains(unit);
    let mut words = Vec::new();
    // A unit that `up` left out can run since an earlier command, and then the
    // line only says that it runs.
    let left: Vec<&str> = left_out
        .iter()
        .filter(|unit| restart || down(unit))
        .map(String::as_str)
        .collect();
    if !left.is_empty() {
        let verb = if restart { "restart" } else { "start" };
        words.push(format!("{} did not {verb}", joined(&left)));
    }
    let stopped: Vec<&str> = stopped.iter().filter(down).map(String::as_str).collect();
    if !stopped.is_empty() {
        let were = if stopped.len() == 1 { "was" } else { "were" };
        words.push(format!("{} {were} stopped", joined(&stopped)));
    }
    words.join(". ")
}

/// Returns the line about the workspace `workspace`: `down`, the words about the
/// units that are down, then the units `running`, which run, and the `mxv down`
/// that stops them.
fn line(workspace: &str, down: &str, running: &[String]) -> String {
    let names: Vec<&str> = running.iter().map(String::as_str).collect();
    if names.is_empty() {
        let after = if down.is_empty() { "" } else { ", and " };
        return format!("mxv: {down}{after}nothing of the workspace {workspace} runs.");
    }
    let stops = names.iter().fold(
        Call::new(&["down"]).value("workspace", workspace),
        |call, unit| call.value("processes", *unit),
    );
    let them = if names.len() == 1 { "it" } else { "them" };
    let after = if down.is_empty() { "" } else { ". " };
    format!(
        "mxv: {down}{after}{}, and {} stops {them}.",
        runs(&names),
        crate::calls::ticked(&stops)
    )
}

/// Returns the words that say that the units `names` run.
fn runs(names: &[&str]) -> String {
    let run = if names.len() == 1 { "runs" } else { "run" };
    format!("{} {run}", joined(names))
}

#[cfg(test)]
mod tests;
