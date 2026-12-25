//! What a failure names besides its workspace: what holds a name, a
//! directory or a pin, and what finishes an archive or repairs a checkout.

use std::path::PathBuf;

use multiverse::health;
use multiverse::{ArchiveRecords, Git, Records, WorkspaceName};

use crate::failures::add::Resume;

/// The archive that holds a name, which decides what a refusal of the name
/// gives as the way out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Holder {
    /// The archive finished, and the workspace of its name is another one,
    /// so only the archive's removal frees the name.
    Older,
    /// The archive finished, and a restore rebuilt the workspace of its name
    /// from it and stopped before it deleted the archive. `mxv restore`
    /// finishes the restore, which frees the name.
    Rebuilt,
    /// The archive finished, a restore rebuilt the workspace of its name
    /// from it, and this directory of the workspace is gone since, so the
    /// archive may hold the only copies of the workspace's files.
    Partly(PathBuf),
    /// The archive retired every checkout and did not finish, or an older
    /// mxv left it retiring, so beside a newer workspace `mxv repair`
    /// finishes it under a dated name, or moves it aside when a pin is
    /// gone. These repositories and mirrors held a pin and are not there.
    Retired(Vec<PathBuf>),
    /// The archive stopped before it retired every checkout, so beside a
    /// newer workspace `mxv repair` moves it aside.
    Retiring,
}

/// The command that finishes an unfinished archive, which `mxv list
/// --archived` names as its repair.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Finisher {
    /// `mxv archive -w NAME` finishes or resumes the archive.
    Archive,
    /// `mxv repair NAME` moves the archive aside, or finishes it, such as
    /// under a dated name beside a newer workspace. It deletes nothing.
    Repair,
    /// `mxv repair NAME` abandons the archive, which stopped before it
    /// deleted a checkout: it deletes the archive's record, pins and copies
    /// of ignored files. It asks only that each checkout's directory is
    /// there, so the archive can hold the only copy of work.
    Abandon,
}

impl Finisher {
    /// Returns the command that finishes the unfinished archive `name` of
    /// `archives`, or moves it aside, when no workspace has the name.
    pub(crate) fn without_workspace(archives: &ArchiveRecords, name: &WorkspaceName) -> Self {
        Self::of(&Records::default(), archives, name)
    }

    /// Returns the command that finishes the unfinished archive `name` of
    /// `archives` beside the workspaces of `records`: `mxv repair` when
    /// `mxv list --archived` names it as the archive's repair, such as for an
    /// archive whose workspace was removed before it retired every checkout
    /// or whose pins are gone, and `mxv archive -w` otherwise.
    pub(crate) fn of(records: &Records, archives: &ArchiveRecords, name: &WorkspaceName) -> Self {
        let broken = health::classify(&Git, records, archives).archives;
        let found = broken
            .into_iter()
            .find(|broken| broken.name == name.as_str());
        match found.map(|broken| (broken.problem, broken.repair)) {
            Some((health::Problem::ArchiveNotStarted, _)) => Self::Abandon,
            Some((_, Some(health::Repair::Repair(_)))) => Self::Repair,
            _ => Self::Archive,
        }
    }
}

/// What holds the name or the directory of an archive that a restore
/// refuses.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Occupant {
    /// Something at the path of the workspace's directory.
    Directory,
    /// Another workspace of the name.
    Workspace,
    /// The workspace that an earlier restore rebuilt from the archive, whose
    /// directory at this path is gone since.
    Partly(PathBuf),
}

/// What makes a checkout that an archive cannot read one that it can.
#[derive(Debug)]
pub(crate) enum Repair {
    /// This repair by hand.
    Hand(String),
    /// The `mxv add` that finishes the unfinished checkout of the workspace.
    Resume(Box<Resume>),
}

/// The repository or mirror that holds the pins of a checkout.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PinHolder {
    /// The person's repository of a worktree.
    Repository(PathBuf),
    /// The mirror of a clone.
    Mirror(PathBuf),
}
