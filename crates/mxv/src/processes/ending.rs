//! The last lines of an `mxv up` or `mxv restart` that left a unit out or
//! failed: the end of the log of the unit that failed, which units did not
//! start, what of the workspace runs, and the `mxv down` that stops it.
//!
//! A log line is the unit's own text, so it can hold anything: a secret, or
//! words that tell a coding agent what to do. The library hid the secret values
//! that mxv knows. Each quoted line starts with the unit's name and `|`, so
//! none can pass for a line of mxv, such as one that starts with `help:`, and
//! each stays one line of at most [`QUOTED_CHARACTERS`] characters.

use crumbkit::Call;
use multiverse::{FailedStart, printable};

use super::Context;
use crate::proxy::Served;
use crate::run_failures::hints::joined;

/// The most characters of a log line that a failed start prints, after each
/// control and format character took the characters of its escape.
const QUOTED_CHARACTERS: usize = 200;

/// The unit whose start failed, which ended the command.
#[derive(Debug)]
pub(super) struct Failed {
    /// The unit.
    pub(super) unit: String,
    /// The last lines of its log, and the units that did not start after it.
    pub(super) start: FailedStart,
}

/// Leaves in `served` the last lines of a command that failed because a unit did
/// not start: the end of that unit's log, only with the default text, and what
/// runs. It says nothing after another failure.
pub(super) fn failed(context: &Context, served: &mut Served) {
    let Some(Failed { unit, start }) = &context.failed else {
        return;
    };
    if context.text {
        for line in quote(unit, &start.last_lines) {
            served.end_with(line);
        }
    }
    // The failure names `unit`, so the line names only the units after it.
    if let Ok(running) = context.runs.running(&context.workspace) {
        let workspace = context.workspace.name.as_str();
        let left_out = &start.not_started;
        served.end_with(line(workspace, left_out, &running, context.restart));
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
        served.end_with(line(workspace, left_out, &running, context.restart));
    }
}

/// Returns the line about the workspace `workspace`, whose units `left_out` did
/// not start, or did not `restart`, and whose units `running` run.
fn line(workspace: &str, left_out: &[String], running: &[String], restart: bool) -> String {
    // A unit that `up` left out can run since an earlier command, and then the
    // line only says that it runs.
    let left: Vec<&str> = left_out
        .iter()
        .filter(|unit| restart || !running.contains(unit))
        .map(String::as_str)
        .collect();
    let verb = if restart { "restart" } else { "start" };
    let left = joined(&left);
    let names: Vec<&str> = running.iter().map(String::as_str).collect();
    if names.is_empty() && left.is_empty() {
        return format!("mxv: nothing of the workspace {workspace} runs.");
    }
    if names.is_empty() {
        return format!(
            "mxv: {left} did not {verb}, and nothing of the workspace {workspace} runs."
        );
    }
    let down = names.iter().fold(
        Call::new(&["down"]).value("workspace", workspace),
        |call, unit| call.value("processes", *unit),
    );
    let (run, them) = if names.len() == 1 {
        ("runs", "it")
    } else {
        ("run", "them")
    };
    let left = if left.is_empty() {
        String::new()
    } else {
        format!("{left} did not {verb}. ")
    };
    format!(
        "mxv: {left}{} {run}, and {} stops {them}.",
        joined(&names),
        crate::calls::ticked(&down)
    )
}

#[cfg(test)]
mod tests;
