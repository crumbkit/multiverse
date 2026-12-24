//! The words of git's standard error that a failure quotes, and the signal
//! that ended a command.

use std::process::ExitStatus;

use crate::mirror::redacted;
use crate::printable::in_quotes;

/// The most lines of standard error that a failure quotes when git printed
/// no `fatal:` or `error:` line.
const MOST_QUOTED_LINES: usize = 5;

/// Returns the part of git's standard error that explains a failure: the
/// last line that starts with `fatal:` or `error:`, or else the last
/// [`MOST_QUOTED_LINES`] lines that are not empty and are not `hint:`
/// lines, joined with ` / `.
pub(super) fn message(stderr: &str) -> String {
    let lines: Vec<&str> = stderr
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    if let Some(line) = lines
        .iter()
        .rev()
        .find(|line| line.starts_with("fatal:") || line.starts_with("error:"))
    {
        return (*line).to_owned();
    }
    let kept: Vec<&str> = lines
        .iter()
        .copied()
        .filter(|line| !line.starts_with("hint:"))
        .collect();
    let start = kept.len().saturating_sub(MOST_QUOTED_LINES);
    kept.get(start..).unwrap_or_default().join(" / ")
}

/// Returns why a command with exit status `status` failed: [`message`]
/// of its standard error, in quotation marks because git, a hook or a server
/// wrote it, followed by the signal that ended it, if a signal
/// did. A command that a signal ended may print nothing, so naming the
/// signal keeps the failure from reading as empty.
pub(crate) fn explanation(status: ExitStatus, stderr: &str) -> String {
    let said = redacted(&message(stderr));
    let explained = if said.is_empty() {
        said
    } else {
        in_quotes(&said)
    };
    match signal(status) {
        None => explained,
        Some(signal) if explained.is_empty() => format!("git was ended by signal {signal}"),
        Some(signal) => format!("{explained} (git was ended by signal {signal})"),
    }
}

/// Returns the signal that ended a command, or `None` when it exited.
#[cfg(unix)]
pub(super) fn signal(status: ExitStatus) -> Option<i32> {
    use std::os::unix::process::ExitStatusExt as _;
    status.signal()
}

/// Returns `None`, because only Unix ends a command with a signal.
#[cfg(not(unix))]
pub(super) fn signal(_status: ExitStatus) -> Option<i32> {
    None
}
