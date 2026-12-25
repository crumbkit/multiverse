//! The last line of an `mxv up` or `mxv restart` that left a unit out: which
//! units did not start, what of the workspace runs, and the `mxv down` that
//! stops it.

use crumbkit::Call;

use super::Context;
use crate::proxy::Served;
use crate::run_failures::hints::joined;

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
