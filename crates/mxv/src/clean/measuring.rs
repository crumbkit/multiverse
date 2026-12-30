//! Measures several workspaces at the same time, as many as the process's
//! limit of open files allows.

use multiverse::Workspace;
use rustix::process::{Resource, getrlimit};

use super::selected::Selected;
use crate::failures::MxvFailure;
use crate::together::together;

#[cfg(test)]
mod tests;

/// How many workspaces one run measures at the same time at most. Each one
/// runs one git command or reads one directory tree at a time, and more of
/// them would compete for the disk.
const MOST_AT_ONCE: u64 = 4;

/// The open files that one measurement needs at most: the search for a
/// repository inside a disposable directory holds one for each level that it
/// is below that directory, up to 100.
const FILES_EACH: u64 = 100;

/// The open files that the rest of the process needs, such as its records, its
/// output and the pipes of git.
const FILES_BESIDE: u64 = 56;

/// Returns how many workspaces a run may measure at the same time under the
/// limit of open files that this process has. mxv never raises the limit,
/// because every program that it starts would inherit the new one.
pub(super) fn at_once() -> usize {
    at_once_under(getrlimit(Resource::Nofile).current)
}

/// Returns how many measurements fit below `limit` open files, from 1 to
/// [`MOST_AT_ONCE`]. No limit fits them all.
fn at_once_under(limit: Option<u64>) -> usize {
    let fit = limit.map_or(MOST_AT_ONCE, |limit| {
        limit.saturating_sub(FILES_BESIDE) / FILES_EACH
    });
    usize::try_from(fit.clamp(1, MOST_AT_ONCE)).unwrap_or(1)
}

/// Returns the key of each workspace of `found`, and what `measure` returns
/// for it or the failure to find it, both in the order of `found`. Up to
/// `most` workspaces are measured at the same time.
pub(super) fn measured<M: Send>(
    found: Vec<Selected>,
    most: usize,
    measure: impl Fn(Workspace) -> Result<M, MxvFailure> + Sync,
) -> (Vec<String>, Vec<Result<M, MxvFailure>>) {
    together(found, most, |(key, workspace)| {
        (key, workspace.and_then(&measure))
    })
    .into_iter()
    .unzip()
}
