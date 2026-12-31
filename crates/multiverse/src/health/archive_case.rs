//! Which state an archive and the workspace of its name are in: the one rule
//! for an unfinished archive, a stopped rename and a stopped restore.

use std::convert::Infallible;

#[cfg(doc)]
use super::classify;
use super::{Problem, Repair, repair, repair_of, untouched};
use crate::archive::{Archive, ArchiveState};
use crate::backend::Backend;
use crate::error::Error;
use crate::name::WorkspaceName;
use crate::record::Workspace;

/// What one archive record and the workspace record of its name are,
/// as [`archive_case`] decides it.
#[derive(Clone, Copy, Debug)]
pub(crate) enum ArchiveCase<'a> {
    /// The archive counts as retired, no workspace has its name, and every
    /// checkout's pin is there, so `mxv archive -w` finishes it.
    Finishable,
    /// The archive is still retiring at this version, and no workspace has
    /// its name, so nothing says that every checkout was retired.
    WorkspaceRemoved,
    /// The archive counts as retired, no workspace has its name, and the
    /// pin of a checkout no longer names its commit, so finishing it would
    /// claim that a restore brings back what is gone.
    PinsGone,
    /// The archive has not finished, no workspace has its name, and it is
    /// one of the two records of a rename that a repair stopped, older
    /// name first.
    Renaming(&'a Archive, &'a Archive),
    /// The archive has not finished, and this workspace of its name is the
    /// one it archives, as [`same_workspace`] decides, so `mxv archive`
    /// resumes it.
    Resumable(&'a Workspace),
    /// The archive has not finished, and another workspace has its name.
    BesideNewerWorkspace,
    /// The archive is archived, and the workspace of its name is the one a
    /// restore rebuilt from it, whole, as [`Rebuilt::Whole`] says.
    RestoreUnfinished,
    /// The archive is archived, no workspace has its name, and its record
    /// holds the mark of a restore that began and did not finish.
    RestoreStopped,
    /// The archive is archived, and a workspace that is another one, or
    /// that a restore rebuilt and is partly gone, has its name.
    ArchivedBesideWorkspace(&'a Workspace),
    /// The archive is archived, and no workspace has its name.
    Archived,
}

/// What [`archive_case`] read about one archive record.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ArchiveReading<'a> {
    /// What the archive and the workspace of its name are.
    pub(crate) case: ArchiveCase<'a>,
    /// The two records of a rename that a repair started and did not
    /// finish, older name first, when the archive is one of them, whatever
    /// the case.
    pub(crate) rename: Option<(&'a Archive, &'a Archive)>,
    /// The state of the archive record.
    pub(crate) state: ArchiveState,
}

impl ArchiveReading<'_> {
    /// Returns what is wrong with the archive of `name`, which `host`
    /// started, and its repair, or `None` when nothing is. A stopped rename comes first, whatever
    /// state each of its records says, and both of its rows name the
    /// repair of the older name.
    pub(super) fn broken(
        &self,
        name: &WorkspaceName,
        host: &crate::Host,
    ) -> Option<(Problem, Repair)> {
        if let Some((old, _)) = self.rename {
            return Some((Problem::RenameUnfinished, Repair::Repair(old.name.clone())));
        }
        let problem = match self.case {
            ArchiveCase::Resumable(workspace)
                if self.state == ArchiveState::Retiring && untouched(workspace, host) =>
            {
                Problem::ArchiveNotStarted
            }
            ArchiveCase::Finishable | ArchiveCase::Resumable(_) => Problem::ArchiveUnfinished,
            ArchiveCase::WorkspaceRemoved => Problem::ArchiveWorkspaceRemoved,
            ArchiveCase::PinsGone => Problem::ArchivePinsGone,
            ArchiveCase::Renaming(..) => Problem::RenameUnfinished,
            ArchiveCase::BesideNewerWorkspace => Problem::ArchiveBesideNewerWorkspace,
            ArchiveCase::RestoreUnfinished => Problem::RestoreUnfinished,
            ArchiveCase::RestoreStopped => Problem::RestoreStopped,
            ArchiveCase::ArchivedBesideWorkspace(_) | ArchiveCase::Archived => return None,
        };
        let repair = repair_of(&problem, name);
        Some((problem, repair))
    }
}

/// Returns the reading of the pins for [`archive_case`] that counts a pin
/// that cannot be read as there, so a listing names `mxv archive -w` as the
/// repair and the reading never fails.
pub(crate) fn count_as_there<B: Backend>(
    backend: &B,
) -> impl FnOnce(&Archive) -> Result<bool, Infallible> {
    |archive| Ok(pins_gone(backend, archive).unwrap_or(false))
}

/// What [`archive_case`] does, when the caller already grouped archives by id
/// into `same_id`, avoiding a linear scan across every archive.
pub(crate) fn archive_case_indexed<'a, E>(
    archive: &'a Archive,
    live: Option<&'a Workspace>,
    same_id: &[&'a Archive],
    read_pins: impl FnOnce(&Archive) -> Result<bool, E>,
) -> Result<ArchiveReading<'a>, E> {
    let rename = rename_pair_in(archive, same_id);
    archive_case_with_rename(archive, live, rename, read_pins)
}

/// Returns what `archive` and `live`, the workspace record of its name,
/// are. `all` holds every archive record, so a rename that a repair
/// stopped is found. This is the one rule for an unfinished archive:
/// [`classify`], `Workspaces::subject` (`archive/admit.rs`) and
/// [`Workspaces::repair`](crate::Workspaces::repair) each take their
/// answer from it.
///
/// It calls `read_pins`, which reports whether [`pins_gone`] holds, only
/// for an archive that counts as retired, that no workspace has the name
/// of and that is no rename's. `mxv archive -w` passes [`pins_gone`]
/// itself, so a pin that cannot be read fails it before it finishes an
/// archive, and a listing passes [`count_as_there`].
///
/// # Errors
///
/// Returns the error of `read_pins`.
pub(crate) fn archive_case<'a, E>(
    archive: &'a Archive,
    live: Option<&'a Workspace>,
    all: &'a [Archive],
    read_pins: impl FnOnce(&Archive) -> Result<bool, E>,
) -> Result<ArchiveReading<'a>, E> {
    let rename = rename_pair(archive, all);
    archive_case_with_rename(archive, live, rename, read_pins)
}

/// Shared body of [`archive_case`] and [`archive_case_indexed`].
fn archive_case_with_rename<'a, E>(
    archive: &'a Archive,
    live: Option<&'a Workspace>,
    rename: Option<(&'a Archive, &'a Archive)>,
    read_pins: impl FnOnce(&Archive) -> Result<bool, E>,
) -> Result<ArchiveReading<'a>, E> {
    let case = match (archive.state, live) {
        (ArchiveState::Retiring | ArchiveState::Retired, Some(workspace))
            if !same_workspace(archive, workspace) =>
        {
            ArchiveCase::BesideNewerWorkspace
        }
        (ArchiveState::Retiring | ArchiveState::Retired, Some(workspace)) => {
            ArchiveCase::Resumable(workspace)
        }
        // Finishing one record of a rename that stopped would mark an
        // archive whose files are split between two directories.
        (ArchiveState::Retiring | ArchiveState::Retired, None) => match rename {
            Some((old, dated)) => ArchiveCase::Renaming(old, dated),
            // The workspace was removed after the archive stopped, before
            // it retired every checkout, so nothing says that its pins
            // hold every commit.
            None if !archive.counts_as_retired() => ArchiveCase::WorkspaceRemoved,
            None if read_pins(archive)? => ArchiveCase::PinsGone,
            None => ArchiveCase::Finishable,
        },
        // A workspace of the archive's id whose directories are partly
        // gone keeps its row from `checkouts_gone`, and the archive stays,
        // because it may hold the only copies of the workspace's files.
        (ArchiveState::Archived, Some(workspace))
            if rebuilt(archive, workspace) == Rebuilt::Whole =>
        {
            ArchiveCase::RestoreUnfinished
        }
        (ArchiveState::Archived, Some(workspace)) => {
            ArchiveCase::ArchivedBesideWorkspace(workspace)
        }
        (ArchiveState::Archived, None) if archive.restoring.is_some() => {
            ArchiveCase::RestoreStopped
        }
        (ArchiveState::Archived, None) => ArchiveCase::Archived,
    };
    Ok(ArchiveReading {
        case,
        rename,
        state: archive.state,
    })
}

/// Reports whether `workspace` is the workspace that `archive` archives:
/// the workspace is retiring into the archive's id, both records hold the
/// same stable id, or an older multiverse wrote the archive and neither
/// record holds one. An archive at this version is always written with
/// the workspace's id, so two records of this version without one are two
/// workspaces.
#[must_use]
pub fn same_workspace(archive: &Archive, workspace: &Workspace) -> bool {
    if workspace.state().archive() == Some(&archive.id) {
        return true;
    }
    match (&workspace.id, &archive.workspace_id) {
        (Some(held), Some(archived)) => held == archived,
        (None, None) => archive.is_older(),
        _ => false,
    }
}

/// How a workspace record stands to an archive: whether a restore rebuilt
/// the workspace from the archive, and whether all of it is still there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rebuilt {
    /// The workspace is another one: the two stable ids differ, or the
    /// records lack one, as an older multiverse wrote them, so they may be
    /// unrelated.
    Unrelated,
    /// The workspace has the archive's stable id, and its directory and
    /// every checkout's directory are there, so a restore rebuilt it and it
    /// holds every commit again. The archive is then stale.
    Whole,
    /// The workspace has the archive's stable id, and its directory or a
    /// checkout's directory is gone or cannot be read, so the archive may
    /// hold the only copies of the workspace's files.
    Partly,
}

/// Returns how `workspace` stands to `archive`. A restore writes the
/// workspace's record, with the archive's stable id, before it deletes
/// the archive, so only this rule decides whether that archive is stale.
/// `Workspaces::plan_restore`, [`classify`] and the volume guard of
/// `mxv remove --archived` all call it.
#[must_use]
pub fn rebuilt(archive: &Archive, workspace: &Workspace) -> Rebuilt {
    if archive.workspace_id.is_none() || workspace.id != archive.workspace_id {
        return Rebuilt::Unrelated;
    }
    let whole = workspace.path.is_dir()
        && workspace
            .checkouts
            .iter()
            .all(|checkout| checkout.path.is_dir());
    if whole {
        Rebuilt::Whole
    } else {
        Rebuilt::Partly
    }
}

/// Returns the two records of a rename that a repair started and did not
/// finish, older name first, searching only `same_id` (archives that share
/// `archive.id`).
fn rename_pair_in<'a>(
    archive: &'a Archive,
    same_id: &[&'a Archive],
) -> Option<(&'a Archive, &'a Archive)> {
    if same_id.len() < 2 {
        return None;
    }
    same_id
        .iter()
        .copied()
        .filter(|other| other.id == archive.id && other.name != archive.name)
        .find_map(|other| {
            if repair::dated_candidates(archive).any(|name| name == other.name) {
                Some((archive, other))
            } else if repair::dated_candidates(other).any(|name| name == archive.name) {
                Some((other, archive))
            } else {
                None
            }
        })
}

/// Returns the two records of a rename that a repair started and did not
/// finish, older name first, when `archive` is one of them: another record
/// of `all` holds the same archive id, and one of the two names is a dated
/// name of the other, as `Workspaces::repair` chooses one.
pub(crate) fn rename_pair<'a>(
    archive: &'a Archive,
    all: &'a [Archive],
) -> Option<(&'a Archive, &'a Archive)> {
    all.iter()
        .filter(|other| other.id == archive.id && other.name != archive.name)
        .find_map(|other| {
            if repair::dated_candidates(archive).any(|name| name == other.name) {
                Some((archive, other))
            } else if repair::dated_candidates(other).any(|name| name == archive.name) {
                Some((other, archive))
            } else {
                None
            }
        })
}

/// Reports whether the record of `name`, which cannot be read, could be the
/// other half of the move of `archive` to a dated name: one of the two names
/// is a dated name of the other. Both records of a move hold the same time.
pub(crate) fn could_be_half(archive: &Archive, name: &WorkspaceName) -> bool {
    let mut other = archive.clone();
    other.name = name.clone();
    repair::dated_candidates(archive).any(|dated| dated == *name)
        || repair::dated_candidates(&other).any(|dated| dated == archive.name)
}

/// Reports whether the pin of any checkout's `HEAD` in `archive` no longer
/// names its commit, as when the mirror that held the pins is gone, so
/// finishing the archive would claim that a restore brings back a commit
/// that is gone. An archive without checkouts needs no pin.
///
/// It reads only the pin of each `HEAD`. The pins of the work and state
/// that [`Kept`](crate::archive::Kept) lists are not checked, so an archive
/// that lost only those is still finished.
///
/// # Errors
///
/// Returns the failure to run git.
pub(crate) fn pins_gone<B: Backend>(backend: &B, archive: &Archive) -> Result<bool, Error> {
    for checkout in &archive.checkouts {
        let named = backend.resolve_commit(checkout.pin_holder(), &checkout.pin)?;
        if named.as_deref() != Some(checkout.commit.as_str()) {
            return Ok(true);
        }
    }
    Ok(false)
}
