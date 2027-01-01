//! The health of the records that multiverse keeps.
//!
//! [`classify`] compares each workspace record and each archive record with
//! the state on disk that it should match, and returns a [`Broken`] for
//! each one that does not, with the [`Repair`] that brings it back. It
//! stores nothing and changes nothing, so a listing can call it on every
//! run. [`Workspaces::repair`](crate::Workspaces::repair) performs the
//! repairs that [`Repair::Repair`] names, and
//! [`Workspaces::orphans`](crate::Workspaces::orphans) finds what no record
//! names.

use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::io;
use std::path::{Path, PathBuf};

#[cfg(doc)]
use crate::archive::ArchiveState;
use crate::archive::{Archive, ArchiveRecords, Archives};
use crate::backend::Backend;
use crate::error::Error;
use crate::name::WorkspaceName;
use crate::record::{Workspace, WorkspaceState};
use crate::store::Records;

mod archive_case;
mod orphans;
mod repair;

pub(crate) use archive_case::{
    ArchiveCase, ArchiveReading, archive_case, archive_case_indexed, could_be_half, count_as_there,
    pins_gone, rename_pair,
};
pub use archive_case::{Rebuilt, rebuilt, same_workspace};
pub use orphans::{Orphan, OrphanKind, RUN_RECORD_REMAINS, Swept, UNRECORDED};
pub use repair::Repaired;

#[cfg(test)]
mod tests;

/// The broken records that [`classify`] found, by the listing that shows
/// them.
#[derive(Debug, Default)]
#[non_exhaustive]
pub struct Health {
    /// The broken records that a listing of the workspaces shows: each
    /// workspace record that cannot be read or does not match its
    /// directory, each archive that has not finished, and each archive
    /// that a restore left beside the workspace it rebuilt. The records
    /// that cannot be read come first, and then the others in name order.
    pub workspaces: Vec<Broken>,
    /// The broken records that a listing of the archives shows: each
    /// archive record that cannot be read, that has not finished, or that
    /// a restore left behind, in the same order.
    pub archives: Vec<Broken>,
}

/// One record that does not match the state it should be in.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Broken {
    /// The workspace's name, or the name of the record that cannot be
    /// read: a workspace record's file name without `.json`, or an archive
    /// record's directory.
    pub name: String,
    /// What is wrong.
    pub problem: Problem,
    /// What brings the record back, or `None` when no command can.
    pub repair: Option<Repair>,
}

/// What is wrong with a [`Broken`] record. The enum is exhaustive, so a
/// caller that prints each problem must handle a new one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Problem {
    /// The record cannot be read, such as a record that is not JSON or
    /// that a newer multiverse wrote.
    Unreadable {
        /// The error's text, which names the record's file.
        reason: String,
    },
    /// The archive has not finished, and either no workspace has its name,
    /// it counts as retired and every checkout's pin is there, or the
    /// workspace of that name is the one it archives and the archive has
    /// retired or quarantined a checkout, or counts as retired.
    ArchiveUnfinished,
    /// The archive is [`ArchiveState::Retiring`], the workspace of its name
    /// is the one it archives, and the workspace is untouched: it has at
    /// least one checkout, its directory and every checkout's directory are
    /// there, and no checkout is at its quarantine name. So the archive
    /// stopped before it deleted any checkout. A repair abandons it: it deletes the archive's pins, tar
    /// and record and moves the workspace back to live. `mxv archive -w`
    /// carries it on instead.
    ArchiveNotStarted,
    /// The archive is still [`ArchiveState::Retiring`], at this version,
    /// and no workspace has its name, because the workspace was removed
    /// after its archive stopped. Nothing says that every checkout was
    /// retired, so the archive is never finished.
    ArchiveWorkspaceRemoved,
    /// The archive counts as retired, no workspace has its name, and the
    /// pin of a checkout no longer names its commit, so finishing it would
    /// claim that a restore brings back what is gone.
    ArchivePinsGone,
    /// The archive has not finished, and another workspace has its name,
    /// so archiving the name again refuses.
    ArchiveBesideNewerWorkspace,
    /// A repair, or an archive of a newer workspace of the name, stopped
    /// while it moved an older archive to its dated name, so this record and
    /// another one hold the same archive id, and the archive's files are
    /// split between their two directories. Both rows name the repair of the
    /// older name, and a repair of either name finishes the move.
    RenameUnfinished,
    /// The archive is [`ArchiveState::Archived`], and the workspace of its
    /// name has its stable id with its directory and every checkout's
    /// directory there, as [`Rebuilt::Whole`] says, so a restore rebuilt
    /// the workspace and stopped before it deleted the archive.
    RestoreUnfinished,
    /// The archive is [`ArchiveState::Archived`], no workspace has its
    /// name, and the archive holds a mark that a restore wrote, so a
    /// restore died, or is still running, after it began to make the
    /// workspace. The next restore of the name, or a repair, undoes what
    /// the mark lists.
    RestoreStopped,
    /// The workspace has checkouts, and every checkout's directory is gone,
    /// while the directory that holds the workspace's directory is there.
    CheckoutsGone,
    /// The workspace record is [`WorkspaceState::Creating`], which `mxv new`
    /// leaves when it stops before it finishes the checkouts. The record
    /// comes before any directory, so removing the workspace deletes what
    /// is left. A creating workspace whose checkouts are all gone is named
    /// with this problem.
    CreateUnfinished,
}

/// What brings a [`Broken`] record back. The enum is exhaustive, so a
/// caller that prints each repair must handle a new one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Repair {
    /// Archiving the workspace of this name again, which finishes the
    /// archive from the state it left.
    Archive(WorkspaceName),
    /// Removing the workspace of this name, which deletes its record and
    /// what is left of it.
    Remove(WorkspaceName),
    /// Repairing the records of this name with
    /// [`Workspaces::repair`](crate::Workspaces::repair).
    Repair(WorkspaceName),
    /// Moving the record file at this path aside by hand. multiverse never
    /// deletes a record that it cannot read.
    MoveAside(PathBuf),
}

/// Returns each record of `records` and `archives` that does not match the
/// state it should be in, with its repair.
///
/// It reads whether each checkout's directory exists, and, through
/// `backend`, whether the pins of each archive that has not finished and
/// whose workspace is gone are still there. A pin that cannot be read
/// counts as there, so the repair stays `mxv archive -w`.
#[must_use]
pub fn classify<B: Backend>(backend: &B, records: &Records, archives: &ArchiveRecords) -> Health {
    classify_for(backend, records, archives, &crate::Host::mxv())
}

/// Returns each live workspace record of `records` that does not match the
/// state it should be in, without scanning unrelated archive records.
///
/// It reads an archive record only when one exists under a live workspace's
/// own name, so `mxv list` stays proportional to the number of live workspaces
/// rather than total archive history.
#[must_use]
pub fn classify_live<B: Backend>(
    backend: &B,
    records: &Records,
    archives: &Archives,
) -> Vec<Broken> {
    classify_live_for(backend, records, archives, &crate::Host::mxv())
}

/// Returns what [`classify_live`] returns, for the records of `host`.
#[must_use]
pub fn classify_live_for<B: Backend>(
    backend: &B,
    records: &Records,
    archives: &Archives,
    host: &crate::Host,
) -> Vec<Broken> {
    let mut broken: Vec<Broken> = records
        .problems
        .iter()
        .map(|error| unreadable(error, Path::file_stem))
        .collect();
    let mut named = Vec::new();
    for workspace in &records.workspaces {
        if let Ok(Some(archive)) = archives.read(&workspace.name) {
            let Ok(reading) =
                archive_case_indexed(&archive, Some(workspace), &[], count_as_there(backend));
            if let Some((problem, repair)) = reading.broken(&archive.name, host)
                && same_workspace(&archive, workspace)
            {
                named.push(Broken {
                    name: workspace.name.to_string(),
                    repair: Some(repair),
                    problem,
                });
                continue;
            }
        }
        let problem = if workspace.state() == WorkspaceState::Creating {
            Problem::CreateUnfinished
        } else if checkouts_gone(workspace) {
            Problem::CheckoutsGone
        } else {
            continue;
        };
        named.push(Broken {
            name: workspace.name.to_string(),
            repair: Some(repair_of(&problem, &workspace.name)),
            problem,
        });
    }
    named.sort_by(|left, right| left.name.cmp(&right.name));
    broken.extend(named);
    broken
}

/// Returns what [`classify`] returns, for the records of `host`, so an
/// archive that `host` started reads under `host`'s quarantine suffix.
#[must_use]
pub fn classify_for<B: Backend>(
    backend: &B,
    records: &Records,
    archives: &ArchiveRecords,
    host: &crate::Host,
) -> Health {
    let mut health = Health {
        workspaces: records
            .problems
            .iter()
            .map(|error| unreadable(error, Path::file_stem))
            .collect(),
        archives: archives
            .problems
            .iter()
            .map(|error| unreadable(error, archive_name))
            .collect(),
    };
    let live_by_name: HashMap<&WorkspaceName, &Workspace> = records
        .workspaces
        .iter()
        .map(|workspace| (&workspace.name, workspace))
        .collect();
    let mut archives_by_id: HashMap<&str, Vec<&Archive>> =
        HashMap::with_capacity(archives.archives.len());
    for archive in &archives.archives {
        archives_by_id
            .entry(archive.id.as_str())
            .or_default()
            .push(archive);
    }
    let mut named = Vec::new();
    let mut named_names: HashSet<&str> = HashSet::new();
    for archive in &archives.archives {
        let live = live_by_name.get(&archive.name).copied();
        let same_id = archives_by_id
            .get(archive.id.as_str())
            .map_or(&[][..], Vec::as_slice);
        let Ok(reading) = archive_case_indexed(archive, live, same_id, count_as_there(backend));
        let Some((problem, repair)) = reading.broken(&archive.name, host) else {
            continue;
        };
        // A newer workspace of the name is whole, so its row stays as it is.
        let newer = live.is_some_and(|workspace| !same_workspace(archive, workspace));
        let broken = Broken {
            name: archive.name.to_string(),
            repair: Some(repair),
            problem,
        };
        health.archives.push(broken.clone());
        if !newer {
            named_names.insert(archive.name.as_str());
            named.push(broken);
        }
    }
    // A workspace whose archive has not finished is the archive's to
    // repair, even when the archive already deleted every checkout. Each
    // other workspace is named when `mxv new` did not finish it or every
    // checkout is gone.
    let own: Vec<Broken> = records
        .workspaces
        .iter()
        .filter(|workspace| !named_names.contains(workspace.name.as_str()))
        .filter_map(|workspace| {
            let problem = if workspace.state() == WorkspaceState::Creating {
                Problem::CreateUnfinished
            } else if checkouts_gone(workspace) {
                Problem::CheckoutsGone
            } else {
                return None;
            };
            Some(Broken {
                name: workspace.name.to_string(),
                repair: Some(repair_of(&problem, &workspace.name)),
                problem,
            })
        })
        .collect();
    named.extend(own);
    named.sort_by(|left, right| left.name.cmp(&right.name));
    health.workspaces.extend(named);
    health
}

/// Returns the repair of `problem` for the records of `name`.
fn repair_of(problem: &Problem, name: &WorkspaceName) -> Repair {
    match problem {
        Problem::ArchiveUnfinished => Repair::Archive(name.clone()),
        Problem::CheckoutsGone | Problem::CreateUnfinished => Repair::Remove(name.clone()),
        Problem::Unreadable { .. }
        | Problem::ArchiveWorkspaceRemoved
        | Problem::ArchivePinsGone
        | Problem::ArchiveBesideNewerWorkspace
        | Problem::RenameUnfinished
        | Problem::RestoreUnfinished
        | Problem::RestoreStopped
        | Problem::ArchiveNotStarted => Repair::Repair(name.clone()),
    }
}

/// Returns whether `workspace` has checkouts, every checkout's directory is
/// gone, and the directory that holds the workspace's directory is there.
/// A directory that cannot be read counts as present. When the directory
/// that holds the workspace is gone too, the whole workspace root may lie
/// on a disk that is not mounted, so removing the record is not suggested.
/// The guard assumes that the root lies below the mount point: a workspace
/// directly at an unmounted mount point, which stays as an empty
/// directory, is still named for removal.
pub(crate) fn checkouts_gone(workspace: &Workspace) -> bool {
    let gone = |path: &Path| {
        matches!(
            path.symlink_metadata(),
            Err(error) if error.kind() == io::ErrorKind::NotFound
        )
    };
    !workspace.checkouts.is_empty()
        && workspace.path.parent().is_some_and(|holder| !gone(holder))
        && workspace
            .checkouts
            .iter()
            .all(|checkout| gone(&checkout.path))
}

/// Reports whether an archive of `workspace` has deleted nothing of it:
/// the workspace has at least one checkout, the workspace's directory and
/// every checkout's directory are directories, and no checkout lies at, or
/// has a directory at, its quarantine name. An archive deletes the root
/// files only after the last checkout retires, so while this holds the
/// archive has deleted nothing, and abandoning it loses nothing. A
/// workspace without checkouts is never untouched, because nothing on
/// disk says whether its archive already deleted the root files, whose
/// only copies the archive then holds.
pub(crate) fn untouched(workspace: &Workspace, host: &crate::Host) -> bool {
    !workspace.checkouts.is_empty()
        && workspace.path.is_dir()
        && workspace.checkouts.iter().all(|checkout| {
            checkout.path.is_dir()
                && crate::workspaces::beside(&checkout.path, &host.quarantine_suffix())
                    .is_some_and(|held| held.symlink_metadata().is_err())
        })
}

/// Returns the broken record of `error`, the error of a record that cannot
/// be read, named by `name` from the record's path.
fn unreadable(error: &Error, name: fn(&Path) -> Option<&OsStr>) -> Broken {
    let path = record_path(error);
    Broken {
        name: path
            .and_then(name)
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default(),
        problem: Problem::Unreadable {
            reason: error.to_string(),
        },
        repair: path.map(|path| Repair::MoveAside(path.to_path_buf())),
    }
}

/// Returns the path of the record that `error` names.
pub(crate) fn record_path(error: &Error) -> Option<&Path> {
    match error {
        Error::CorruptRecord { path, .. }
        | Error::NewerRecord { path, .. }
        | Error::MismatchedRecord { path, .. }
        | Error::StateUnreadable { path, .. } => Some(path.as_path()),
        Error::RepositoryNotFound { .. }
        | Error::NoOrigin { .. }
        | Error::OriginRefused { .. }
        | Error::EmptyOrigin { .. }
        | Error::NoDefaultBranch { .. }
        | Error::OriginNoBranch { .. }
        | Error::AddressUnknown { .. }
        | Error::ProgramMissing { .. }
        | Error::CommandFailed { .. }
        | Error::TimedOut { .. }
        | Error::Unwritable { .. }
        | Error::Inaccessible { .. }
        | Error::RecordMissing { .. }
        | Error::StateChanged { .. }
        | Error::TransitionRefused { .. }
        | Error::MismatchedCheckout { .. }
        | Error::WrongLock { .. }
        | Error::HostMismatch { .. }
        | Error::OtherHost { .. }
        | Error::HostDataTooLarge { .. }
        | Error::HostHookFailed { .. }
        | Error::HostFileUnkeepable { .. }
        | Error::HostFilesTooMany { .. }
        | Error::HostFileTooLarge { .. }
        | Error::HostFilesTooLarge { .. }
        | Error::ArchiveUnfinished { .. }
        | Error::ProcessUnstartable { .. }
        | Error::ProcessTable { .. }
        | Error::UnsupportedOs { .. }
        | Error::Busy { .. }
        | Error::GrantsBusy { .. }
        | Error::KeychainRefused { .. }
        | Error::DatedNamesTaken { .. }
        | Error::StoppedRestoreHoldsOtherFiles { .. }
        | Error::MirrorBusy { .. }
        | Error::MirrorFetchFailed { .. }
        | Error::SshRefused { .. }
        | Error::TemplateInvalid { .. }
        | Error::TemplateAmbiguous { .. }
        | Error::ManifestUntrusted { .. }
        | Error::NoFreePort { .. }
        | Error::DockerMissing { .. }
        | Error::DockerComposeMissing { .. }
        | Error::DockerNoAddressPool { .. }
        | Error::DockerUnavailable { .. }
        | Error::DockerFailed { .. }
        | Error::DockerForeign { .. }
        | Error::Phase { .. } => None,
    }
}

/// Returns the name of the archive whose record is at `path`, which is the
/// name of the record's directory.
pub(crate) fn archive_name(path: &Path) -> Option<&OsStr> {
    path.parent().and_then(Path::file_name)
}
