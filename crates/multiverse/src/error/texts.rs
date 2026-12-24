//! The texts of failures that take several values, apart from the `Display`
//! of [`super::Error`].

use std::fmt;
use std::path::Path;
use std::time::Duration;

use crate::printable::{path_in_quotes, printable};

/// Writes the message of [`super::Error::ArchiveUnfinished`], apart from
/// [`super::Error`]'s `fmt`, which would otherwise pass clippy's line limit.
pub(super) fn archive_unfinished(
    formatter: &mut fmt::Formatter<'_>,
    name: &crate::name::WorkspaceName,
    readable: bool,
) -> fmt::Result {
    if readable {
        write!(
            formatter,
            "the workspace {name} has no stable id beside an archive of it that an older mxv did not finish, so mxv cannot name its containers and started nothing"
        )
    } else {
        write!(
            formatter,
            "the workspace {name} has no stable id, and mxv cannot read the archive record of its name, so mxv cannot name its containers and started nothing"
        )
    }
}

/// Writes the message of [`super::Error::HostMismatch`], apart from
/// [`super::Error`]'s `fmt`, which would otherwise pass clippy's line limit.
pub(super) fn host_mismatch(
    formatter: &mut fmt::Formatter<'_>,
    workspaces: &crate::host::HostName,
    archives: &crate::host::HostName,
) -> fmt::Result {
    write!(
        formatter,
        "the workspaces belong to the host {workspaces} and the archives to the host {archives}, so nothing was done"
    )
}

/// Writes the text of [`super::Error::TimedOut`] for git's `operation` in `dir`,
/// which did not finish within `deadline`.
pub(super) fn fmt_timed_out(
    formatter: &mut fmt::Formatter<'_>,
    operation: &str,
    dir: &std::path::Path,
    deadline: Duration,
) -> fmt::Result {
    write!(
        formatter,
        "git {operation} in {} did not finish within {} seconds, so mxv stopped it",
        path_in_quotes(dir),
        deadline.as_secs()
    )
}

/// Writes the text of [`super::Error::Busy`] or [`super::Error::GrantsBusy`] for the
/// lock file `path`, which `lock` names, such as `grant lock`.
pub(super) fn fmt_busy(
    formatter: &mut fmt::Formatter<'_>,
    lock: &str,
    path: &std::path::Path,
) -> fmt::Result {
    write!(
        formatter,
        "another mxv command holds the {lock} {} and has not released it",
        path_in_quotes(path)
    )
}

/// Writes the text of [`super::Error::KeychainRefused`] for the Keychain service
/// `service`, which refused for `reason`.
pub(super) fn fmt_keychain(
    formatter: &mut fmt::Formatter<'_>,
    service: &str,
    reason: &str,
) -> fmt::Result {
    write!(
        formatter,
        "the Keychain refused to delete the secrets of the service {service}, so mxv kept the workspace's record: {}",
        printable(reason)
    )
}

/// Writes that git's `operation` in `dir` failed with `code` and what git
/// wrote, which `message` holds.
pub(super) fn command_failed(
    formatter: &mut fmt::Formatter<'_>,
    operation: &str,
    dir: &Path,
    code: Option<i32>,
    message: &str,
) -> fmt::Result {
    write!(
        formatter,
        "git {operation} failed in {}",
        path_in_quotes(dir)
    )?;
    if let Some(code) = code {
        write!(formatter, " with exit code {code}")?;
    }
    if !message.is_empty() {
        write!(formatter, ": {}", printable(message))?;
    }
    Ok(())
}
