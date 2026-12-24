//! What mxv does once a command of `mxv exec` or a task of `mxv run` has
//! ended: it says which processes it stopped, notes an interruption in the
//! usage log, and returns the exit code.

use std::process::ExitCode;

use multiverse::CommandEnd;
use multiverse::phase::ChildStatus;

/// Returns the exit number that mxv ends with after a command that ended
/// with `status`: 128 plus the number of the signal that ended it, as a
/// shell reports it, and otherwise its exit code. A number that does not
/// fit an exit code, which no Unix status gives, is 1.
pub(super) fn exit_number(status: ChildStatus) -> u8 {
    u8::try_from(status.shell_code()).unwrap_or(1)
}

/// Returns the line that says mxv stopped the processes that `what`, such as
/// `task`, left running when it ended as `end`, or `None` when mxv stopped
/// none.
pub(super) fn stopped_line(what: &'static str, end: CommandEnd) -> Option<String> {
    end.survivors.then(|| {
        format!(
            "mxv stopped processes that the {what} left running. A process that must keep running belongs in mxv.toml."
        )
    })
}

/// Ends the run of `what`, the `command` of `mxv exec` or the `task` of `mxv
/// run`, which ended as `end`, and returns mxv's exit code. `caught` says
/// whether a signal reached mxv while it ran.
pub(crate) fn finish(what: &'static str, end: CommandEnd, caught: bool) -> ExitCode {
    crate::say(stopped_line(what, end).as_slice());
    // Only a signal that mxv caught counts as an interruption, so a command
    // that crashed with a signal of its own does not.
    if caught {
        crumbkit::events::interrupted();
    }
    crumbkit::events::ended(exit_number(end.status), None)
}
