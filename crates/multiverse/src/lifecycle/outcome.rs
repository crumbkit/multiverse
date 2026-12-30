//! What the person's answer allows a destructive command of [`Lifecycle`],
//! and what each command reports when it ended without an error.

use std::path::PathBuf;

#[cfg(doc)]
use super::Lifecycle;
use super::UnfinishedRemoval;
use crate::archive::{
    Archive, ArchiveRefusal, ArchivedRemoval, RestoreRefusal, Restored, StoppedRestore, Unrestored,
};
use crate::disk::DisposablePath;
use crate::health::Repaired;
use crate::merged::MergeTips;
use crate::name::WorkspaceName;
use crate::runs::Unstoppable;
#[cfg(doc)]
use crate::workspaces::Workspaces;
use crate::workspaces::{Removal, RemovalPlan};

/// What the person's answer to the question of a removal allowed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RemoveAsked {
    /// Whether `--force` allowed the removal to stop the running units.
    pub(super) force: bool,
    /// The docker volumes that the question named, which the removal may
    /// delete.
    pub(super) volumes: Vec<String>,
}

impl RemoveAsked {
    /// Returns what a question allowed: stopping the running units when
    /// `force` is set, and deleting the docker volumes `volumes`.
    #[must_use]
    pub const fn new(force: bool, volumes: Vec<String>) -> Self {
        Self { force, volumes }
    }
}

/// A removal that ran.
#[derive(Debug)]
#[non_exhaustive]
pub struct RemovalDone {
    /// What the removal did to the checkouts and the record.
    pub removal: Removal,
    /// The sentences that say why phase kept the workspace's run record,
    /// which is empty when phase deleted it.
    pub held: Vec<String>,
    /// The directory of the workspace's service data, such as its
    /// PostgreSQL cluster and secret, which the removal deleted, or `None`
    /// when it had none.
    pub services: Option<PathBuf>,
    /// How many Keychain items of the workspace's secrets it deleted.
    pub secrets: usize,
}

/// How [`Lifecycle::remove`] ended without an error.
#[derive(Debug)]
pub enum Removed {
    /// The workspace, its record, its run files, its volumes and its
    /// service data are gone.
    Done(RemovalDone),
    /// The checkouts and the record are gone, and a later step failed, so
    /// what it names remains for `mxv repair --orphans`.
    Unfinished(Box<UnfinishedRemoval>),
    /// No record has the name, so nothing was stopped or deleted.
    Unchanged,
    /// A new plan refuses the removal, or would lose more than the
    /// confirmed plan showed, and nothing was stopped or deleted before it.
    Refused(RemovalPlan),
    /// The record differs from the confirmed one, or docker holds a volume
    /// that the question did not name, and nothing was stopped or deleted.
    Changed,
    /// Units run that the question did not allow the removal to stop, and
    /// nothing was stopped or deleted.
    Running(Vec<String>),
    /// A process outside phase works in the workspace and `--force` did not
    /// allow the removal, so nothing was stopped or deleted. It holds the
    /// in-use check's reason.
    InUse(String),
    /// A process outlived the stop, so the workspace and its record stay.
    Unstoppable(Unstoppable),
}

/// The docker volumes, for an archive the running units, and for the
/// deletion of an archive what a stopped restore left, that the question
/// named, which the command may delete and stop.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VolumesAsked {
    /// The volumes' docker names, or none when the question named none.
    pub(super) volumes: Vec<String>,
    /// The units that the question of an archive said it stops.
    pub(super) units: Vec<String>,
    /// Whether an archive may only do what the confirmed plan holds, as
    /// [`VolumesAsked::as_planned`] says.
    pub(super) planned_only: bool,
    /// Whether the caller asked for every docker volume to go, so one that
    /// the caller did not see ends the archive, also when none was named.
    pub(super) every_volume: bool,
    /// What the question of an archive's deletion said it deletes of a
    /// stopped restore.
    pub(super) stopped: StoppedRestore,
    /// What the workspace held when the check that found its change merged
    /// began, or `None` for an archive that no such check decided.
    pub(super) merged: Option<MergeTips>,
}

impl VolumesAsked {
    /// Returns what a question that named the docker volumes `volumes`
    /// allowed. With none, the command reads and deletes no volume.
    #[must_use]
    pub const fn new(volumes: Vec<String>) -> Self {
        Self {
            volumes,
            units: Vec::new(),
            planned_only: false,
            every_volume: false,
            stopped: StoppedRestore::nothing(),
            merged: None,
        }
    }

    /// Returns what the question allowed, and also that the archive stops
    /// the running units `units`. A unit that runs later and that the
    /// question did not name stops nothing and archives nothing.
    #[must_use]
    pub fn with_units(mut self, units: Vec<String>) -> Self {
        self.units = units;
        self
    }

    /// Returns what the caller allowed, and also that an archive does only
    /// what the confirmed plan holds, because a person read that plan in a
    /// question, or the caller asked nothing because the plan held nothing
    /// to ask about. A path that only a repository's `mxv.toml` declares
    /// disposable, an item that `force` loses and a warning that the plan
    /// under the lock holds and the confirmed one does not each end the
    /// archive with [`Archived::Changed`]. With `every_volume`, which says
    /// that the caller asked for the docker volumes to go, a volume that was
    /// not named does too, also when none was.
    #[must_use]
    pub const fn as_planned(mut self, every_volume: bool) -> Self {
        self.planned_only = true;
        self.every_volume = every_volume;
        self
    }

    /// Returns what the caller allowed, and also that an archive goes ahead
    /// only while the workspace holds what it held when the check that found
    /// its change merged began, which `tips` says. A checkout with another
    /// commit or branch checked out, with uncommitted changes or with
    /// stashes ends the archive with [`Archived::ChangedSinceMerged`].
    #[must_use]
    pub fn while_merged(mut self, tips: MergeTips) -> Self {
        self.merged = Some(tips);
        self
    }

    /// Returns what the question allowed, and also that the deletion of an
    /// archive deletes `stopped`, which [`Workspaces::stopped_restore`]
    /// returned. A directory or a branch that the deletion would also delete
    /// and that the question did not name ends it with
    /// [`ArchiveDeleted::Changed`].
    #[must_use]
    pub fn with_stopped(mut self, stopped: StoppedRestore) -> Self {
        self.stopped = stopped;
        self
    }
}

/// How [`Lifecycle::delete_archive`] ended without an error.
#[derive(Debug)]
pub enum ArchiveDeleted {
    /// The archive, its pins and the volumes that the question named are
    /// gone.
    Done(Box<ArchivedRemoval>),
    /// No archive has the name, so nothing was deleted.
    Unchanged,
    /// The archive of the name is another one than the question was about,
    /// is no longer finished, or docker holds a volume or a stopped restore
    /// left a directory or a branch that the question did not name, and
    /// nothing was deleted.
    Changed,
    /// The move of the archive to a dated name stopped, and this other
    /// record names the same pins and tar, so nothing was deleted.
    /// [`Workspaces::repair`] of either name finishes the move.
    HalfMoved(Box<Archive>),
    /// The live workspace of this name has the stable id of the archive, so
    /// the docker volumes are its own, and nothing was deleted.
    VolumesInUse(WorkspaceName),
}

/// What the finish of an archive did.
#[derive(Debug)]
pub struct Finish {
    /// The names of the docker volumes that the finish deleted.
    pub volumes: Vec<String>,
    /// The sentences that say why phase kept the workspace's run record,
    /// which is empty when phase deleted it.
    pub held: Vec<String>,
}

/// An archive that [`Lifecycle::finish`] marked finished.
#[derive(Debug)]
pub struct FinishDone {
    /// The archive record as the finish wrote it.
    pub archive: Archive,
    /// What the finish deleted.
    pub finish: Finish,
}

/// How [`Lifecycle::finish`] ended without an error.
#[derive(Debug)]
pub enum Finished {
    /// The archive's run files and the volumes that the question named are
    /// gone, and the archive is marked finished.
    Done(Box<FinishDone>),
    /// The archive of the name has finished already, so there is nothing to
    /// do.
    Unchanged(Box<Archive>),
    /// The archive of the name is another one than the question was about,
    /// the name has a workspace again, or docker holds a volume that the
    /// question did not name, and nothing was deleted.
    Changed,
    /// The archive cannot be finished, and nothing was deleted.
    Refused(ArchiveRefusal),
}

/// An archive that [`Lifecycle::archive`] retired and finished.
#[derive(Debug)]
pub struct RetireDone {
    /// What the removal of the workspace did.
    pub removal: Removal,
    /// Each disposable directory that the archive deleted.
    pub disposable: Vec<DisposablePath>,
    /// Each entry that appeared in a disposable directory after the
    /// measurement and that the archive deleted with it.
    pub late: Vec<String>,
    /// The dated name that the finished archive of an earlier workspace of
    /// this name took, or `None` when no such archive held the name.
    pub earlier: Option<WorkspaceName>,
    /// The finished archive and what its finish deleted.
    pub finished: FinishDone,
}

/// How [`Lifecycle::archive`] ended without an error.
#[derive(Debug)]
pub enum Archived {
    /// The workspace is retired, its run files and the volumes that the
    /// question named are gone, and the archive is finished.
    Done(Box<RetireDone>),
    /// An earlier run retired the workspace's checkouts and stopped, and
    /// this run finished that archive.
    Finished(Box<FinishDone>),
    /// The archive of the name has finished already, so there is nothing to
    /// do.
    Unchanged(Box<Archive>),
    /// The new plan refuses the archive, and nothing was stopped or
    /// deleted.
    Refused(ArchiveRefusal),
    /// A unit runs that the question did not name, docker holds a volume
    /// that it did not name, the plan holds more than the caller saw, as
    /// [`VolumesAsked::as_planned`] says, or the archive of the name belongs
    /// to another workspace, and nothing was stopped or deleted.
    Changed,
    /// The workspace changed after the check that found its change merged
    /// began, as [`VolumesAsked::while_merged`] says. No checkout was
    /// deleted. The archive compares twice. When the first comparison finds
    /// the change, nothing was stopped or moved. When only the second one
    /// does, the units are stopped, and the finished archive of an earlier
    /// workspace of the name may already have its dated name, which it keeps.
    ChangedSinceMerged {
        /// What changed, such as that a checkout has uncommitted changes.
        change: String,
        /// The units that the archive stopped before it found the change.
        stopped: Vec<String>,
    },
    /// A process outside phase works in the workspace for the reason given,
    /// so the archive stopped after it stopped the units.
    InUse(String),
    /// A process outlived the stop, so the workspace stays.
    Unstoppable(Unstoppable),
}

/// How [`Lifecycle::restore`] ended without an error.
#[derive(Debug)]
pub enum Restoration {
    /// The workspace is back, and the archive is deleted.
    Done(Box<Restored>),
    /// A workspace of the archive's stable id holds the name already, or no
    /// archive of the name needs restoring, so there is nothing to do. An
    /// archive that an earlier restore left stays until `mxv restore` or
    /// `mxv repair` deletes it.
    Unchanged,
    /// The archive of the name is another one than the confirmed plan was
    /// about, or a stopped restore left a directory that the plan does not
    /// name, and nothing was deleted or built.
    Changed,
    /// The restore cannot go ahead, and nothing was deleted or built.
    Refused(RestoreRefusal),
    /// The restore deleted the directory that an earlier restore left, which
    /// `stopped` names, and then ended without the workspace. The archive
    /// stays.
    Unrestored {
        /// What the restore deleted of the earlier one.
        stopped: StoppedRestore,
        /// Why it ended.
        why: Box<Unrestored>,
    },
}

/// What [`Lifecycle::repair`] did.
#[derive(Debug)]
#[non_exhaustive]
pub struct RepairDone {
    /// What the repair did.
    pub repaired: Repaired,
    /// What the finish of a renamed archive deleted, or `None` when the
    /// repair renamed no archive.
    pub finish: Option<Finish>,
}

/// How [`Lifecycle::repair`] ended without an error.
#[derive(Debug)]
pub enum Repairing {
    /// The repair ran.
    Done(Box<RepairDone>),
    /// The records plan another repair than the confirmed one, and nothing
    /// was changed. It also ends a rename that chose another dated name
    /// than the second plan, after the rename and before the finish.
    Changed,
}
