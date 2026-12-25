//! Finds a process outside phase that stands in the workspace, and refuses
//! an archive for it.

use std::collections::BTreeSet;

use multiverse::Workspace;
use multiverse::phase::host::TableEntry;

use super::ArchiveFailure;
use super::failure::Given;
use crate::failures::MxvFailure;
use crate::reclaim::{user_reason, users};

/// Returns the pids of the ancestors of `own` in `table`, which walks the
/// parents with the stop rules of [`crate::reclaim::idle::owned`]: a parent of 1
/// or 0 belongs to the system, and a walk longer than the table has met a
/// loop.
pub(crate) fn ancestors(table: &[TableEntry], own: u32) -> BTreeSet<u32> {
    let parents: std::collections::BTreeMap<u32, u32> = table
        .iter()
        .map(|entry| (entry.pid, entry.parent))
        .collect();
    let mut found = BTreeSet::new();
    let mut pid = own;
    for _ in 0..=parents.len() {
        match parents.get(&pid) {
            Some(parent) if *parent > 1 && *parent != pid => {
                found.insert(*parent);
                pid = *parent;
            }
            _ => break,
        }
    }
    found
}

/// Returns why a process outside phase keeps `workspace` from being
/// archived, or `None`. The shell or agent that started this command may
/// stand in the workspace, so the ancestors of this process do not count.
/// A background job of that shell is no ancestor, and it counts.
fn outside_user(workspace: &Workspace) -> Result<Option<String>, MxvFailure> {
    outside_reason(workspace).map_err(MxvFailure::from)
}

/// Returns what [`outside_user`] returns, as the library's check for an
/// archive that holds the workspace's lock.
pub(crate) fn outside_reason(workspace: &Workspace) -> Result<Option<String>, multiverse::Error> {
    let table = multiverse::process_table()?;
    let own = std::process::id();
    let ancestors = ancestors(&table, own);
    let mut found = users(&table, &workspace.path, &[], own);
    found.retain(|(pid, _)| !ancestors.contains(pid));
    Ok(user_reason(&found))
}

/// Returns the failure when a process outside phase uses `workspace`.
pub(super) fn refuse_outsider(workspace: &Workspace, given: Given) -> Result<(), crumbkit::Error> {
    match outside_user(workspace)? {
        Some(reason) => Err(ArchiveFailure::InUse {
            name: workspace.name.to_string(),
            reason,
            given,
        }
        .into()),
        None => Ok(()),
    }
}
