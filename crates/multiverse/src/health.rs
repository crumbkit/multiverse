//! The health of the records that multiverse keeps.
//!
//! [`classify`] compares each workspace record and each archive record with
//! the state on disk that it should match, and returns a [`Broken`] for
//! each one that does not, with the [`Repair`] that brings it back. It
//! stores nothing and changes nothing, so a listing can call it on every
//! run. [`Workspaces::orphans`](crate::Workspaces::orphans) finds what no
//! record names.

use std::ffi::OsStr;
use std::io;
use std::path::{Path, PathBuf};

use crate::archive::{Archive, ArchiveRecords, ArchiveState};
use crate::backend::Backend;
use crate::error::Error;
use crate::name::WorkspaceName;
use crate::record::{Workspace, WorkspaceState};
use crate::store::Records;

mod orphans;

pub use orphans::{Orphan, OrphanKind, RUN_RECORD_REMAINS, Swept, UNRECORDED};

#[cfg(test)]
mod tests;

/// Whether a live workspace is the one that a finished archive rebuilt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rebuilt {
    /// The workspace holds another stable id (or neither holds one).
    Unrelated,
    /// Both records hold the same stable id, and the workspace's directory
    /// and every checkout's directory exist.
    Whole,
    /// Both records hold the same stable id, and at least one directory is
    /// gone.
    Partly,
}

/// Reports whether `workspace` is the workspace that `archive` rebuilt.
#[must_use]
pub fn rebuilt(archive: &Archive, workspace: &Workspace) -> Rebuilt {
    if archive.state != ArchiveState::Archived
        || workspace.id.is_none()
        || archive.workspace_id != workspace.id
    {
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

/// Reports whether `archive` and `workspace` refer to the same workspace.
#[must_use]
pub fn same_workspace(archive: &Archive, workspace: &Workspace) -> bool {
    workspace.id.is_some() && archive.workspace_id == workspace.id
}

/// The broken records that [`classify`] found, by the listing that shows
/// them.
#[derive(Debug, Default)]
#[non_exhaustive]
pub struct Health {
    /// The broken records that a listing of the workspaces shows: unreadable
    /// workspace records, unfinished `mxv new` records, and workspaces whose
    /// checkout directories are all gone.
    pub workspaces: Vec<Broken>,
    /// The broken records that a listing of the archives shows: unreadable
    /// archive records.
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
    /// Removing the workspace of this name, which deletes its record and
    /// what is left of it.
    Remove(WorkspaceName),
    /// Moving the record file at this path aside by hand. multiverse never
    /// deletes a record that it cannot read.
    MoveAside(PathBuf),
}

/// Returns each record of `records` and `archives` that does not match the
/// state it should be in, with its repair.
#[must_use]
pub fn classify<B: Backend>(_backend: &B, records: &Records, archives: &ArchiveRecords) -> Health {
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
    let mut own: Vec<Broken> = records
        .workspaces
        .iter()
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
                repair: Some(Repair::Remove(workspace.name.clone())),
                problem,
            })
        })
        .collect();
    own.sort_by(|left, right| left.name.cmp(&right.name));
    health.workspaces.extend(own);
    health
}

/// Returns whether `workspace` has checkouts, every checkout's directory is
/// gone, and the directory that holds the workspace's directory is there.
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
        | Error::WrongLock { .. }
        | Error::ProcessUnstartable { .. }
        | Error::ProcessTable { .. }
        | Error::UnsupportedOs { .. }
        | Error::Busy { .. }
        | Error::GrantsBusy { .. }
        | Error::KeychainRefused { .. }
        | Error::MirrorBusy { .. }
        | Error::MirrorFetchFailed { .. }
        | Error::SshRefused { .. }
        | Error::TemplateInvalid { .. }
        | Error::TemplateAmbiguous { .. }
        | Error::ManifestUntrusted { .. }
        | Error::NoFreePort { .. }
        | Error::Phase { .. } => None,
    }
}

/// Returns the name of the archive whose record is at `path`, which is the
/// name of the record's directory.
pub(crate) fn archive_name(path: &Path) -> Option<&OsStr> {
    path.parent().and_then(Path::file_name)
}
