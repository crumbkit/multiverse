//! The warning of a removal about the archive that it leaves behind.

use multiverse::health;
use multiverse::{ArchiveState, Workspace};

use crate::archive::failure::Finisher;
use crate::calls;
use crate::environment::Environment;

#[cfg(test)]
mod tests;

/// Returns the warning of a removal of `workspace`, which an archive had
/// started to retire, about the archive record of its name that stays, with
/// the command that `mxv list` gives for it: `mxv archive` finishes one that
/// retired every checkout, and `mxv repair` moves any other one, or one
/// whose pins are gone, aside. The archive is the workspace's when
/// `health::same_workspace` says so: the workspace is retiring into it, or
/// the two records hold the same stable id, which covers a record whose
/// state an older mxv dropped. Any other workspace, or an archive record
/// that does not exist or cannot be read, has no warning, and `mxv list
/// --archived` names a record that cannot be read.
pub(super) fn stopped_archive(
    environment: &Environment,
    workspace: &Workspace,
) -> Result<Vec<String>, crumbkit::Error> {
    let name = &workspace.name;
    let archives = crate::archive::archives(environment)?;
    let Ok(records) = archives.list() else {
        return Ok(Vec::new());
    };
    let Some(archive) = (records.archives.iter()).find(|archive| archive.name == *name) else {
        return Ok(Vec::new());
    };
    if archive.state == ArchiveState::Archived || !health::same_workspace(archive, workspace) {
        return Ok(Vec::new());
    }
    Ok(vec![sentence(
        name.as_str(),
        Finisher::without_workspace(&records, name),
        archive.counts_as_retired(),
    )])
}

/// Returns the warning about the archive `name`, which `finisher` ends, and
/// which retired every checkout when `retired`.
fn sentence(name: &str, finisher: Finisher, retired: bool) -> String {
    let repair = calls::ticked(&calls::repair(name));
    match finisher {
        Finisher::Archive => format!(
            "the archive of {name} retired every checkout and did not finish; {} finishes it",
            calls::ticked(&calls::archive(name))
        ),
        Finisher::Repair | Finisher::Abandon if retired => format!(
            "the archive of {name} retired every checkout and did not finish, and its pins are gone; {repair} moves it aside"
        ),
        Finisher::Repair | Finisher::Abandon => format!(
            "the archive of {name} stopped before it retired every checkout, so it can no longer be resumed; {repair} moves it aside"
        ),
    }
}
