//! What a restore plans, puts back and reports.

use crate::archive::{Archive, LostPin, RestoreRefusal, StoppedRestore};
use crate::record::Workspace;

/// What a restore may do beyond rebuilding from local state.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct RestoreOptions {
    /// Whether the restore goes ahead without an ignored entry that is
    /// missing from the tar or differs from its digest, and lists it as
    /// lost.
    pub force: bool,
    /// Whether the restore may open a network connection to each clone's
    /// origin. Without it, a restore reads only local state and refuses
    /// when a clone's mirror is gone. With it, a mirror that is gone is
    /// made again from the origin, and the restore keeps only what the
    /// origin holds.
    pub from_origin: bool,
}

impl RestoreOptions {
    /// Returns the options with `force` and `from_origin` as given.
    #[must_use]
    pub const fn new(force: bool, from_origin: bool) -> Self {
        Self { force, from_origin }
    }
}

/// A restore that [`Workspaces::plan_restore`](crate::Workspaces::plan_restore) found nothing in the way of.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct RestorePlan {
    /// The archive.
    pub archive: Archive,
    /// The folder of each clone whose mirror is gone, so the restore, which
    /// the caller asked to fetch, clones the mirror again from the recorded
    /// origin.
    pub missing_mirrors: Vec<String>,
    /// What the restore may do beyond rebuilding from local state.
    pub options: RestoreOptions,
    /// What the restore first deletes of an earlier restore that stopped.
    pub stopped: StoppedRestore,
}

/// The outcome of [`Workspaces::plan_restore`](crate::Workspaces::plan_restore).
#[derive(Debug)]
pub enum RestorePlanned {
    /// Nothing is in the way.
    Ready(Box<RestorePlan>),
    /// A workspace record holds the name and no archive needs restoring,
    /// so there is nothing to do. `stale` is the archive that an earlier
    /// restore rebuilt and stopped before it deleted, which has the
    /// workspace's stable id while the workspace's directory and every
    /// checkout's directory are there, as [`Rebuilt::Whole`](crate::health::Rebuilt::Whole) says;
    /// [`Workspaces::remove_archive`](crate::Workspaces::remove_archive) deletes it.
    Unchanged {
        /// The archive that an earlier restore left, or `None`.
        stale: Option<Box<Archive>>,
    },
    /// The restore cannot go ahead.
    Refused(RestoreRefusal),
}

/// A host port that a restored workspace could not keep.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct PortChange {
    /// The port's name in the manifest.
    pub name: String,
    /// The port that the workspace held.
    pub from: u16,
    /// The port that it holds now.
    pub to: u16,
}

impl PortChange {
    /// Returns the change of the port `name` from `from` to `to`.
    #[must_use]
    pub const fn new(name: String, from: u16, to: u16) -> Self {
        Self { name, from, to }
    }
}

/// The git state besides `HEAD` that a restore put back into one checkout.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct PutBack {
    /// The checkout's folder.
    pub folder: String,
    /// The number of files with staged changes.
    pub staged: usize,
    /// The number of files with unstaged changes.
    pub unstaged: usize,
    /// The number of untracked paths.
    pub untracked: usize,
    /// The number of stash entries.
    pub stashes: usize,
    /// Each local branch besides the checkout's own.
    pub branches: Vec<String>,
    /// Each tag that `origin` does not hold.
    pub tags: Vec<String>,
    /// Each per-worktree reference, by its name below `refs/worktree/`.
    pub worktree: Vec<String>,
    /// Each reference below [`KEPT_NAMESPACE`](crate::archive::KEPT_NAMESPACE) that keeps a commit no other
    /// reference reaches.
    pub kept: Vec<String>,
    /// Each submodule that the checkout's index names, which the restore
    /// leaves uninitialised.
    pub submodules: Vec<String>,
    /// Each ignored file or link written back into the checkout from the
    /// archive's tar, as its archived path, such as `app/.env`.
    pub ignored: Vec<String>,
}

impl PutBack {
    /// Reports whether the restore put back nothing besides `HEAD` and
    /// found no submodule.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        *self
            == Self {
                folder: self.folder.clone(),
                ..Self::default()
            }
    }
}

/// What [`Workspaces::restore`](crate::Workspaces::restore) rebuilt.
#[derive(Debug)]
#[non_exhaustive]
pub struct Restored {
    /// The workspace's record.
    pub workspace: Workspace,
    /// The ports that changed.
    pub ports: Vec<PortChange>,
    /// What the restore put back into each checkout, in the record's
    /// order.
    pub put_back: Vec<PutBack>,
    /// Each ignored entry, as its archived path, that a forced restore left
    /// out because the tar lacked it or it differed from its digest.
    pub lost: Vec<String>,
    /// Each pin of a lost mirror that origin did not hold, so the restore
    /// could not put it back.
    pub lost_pins: Vec<LostPin>,
    /// What the restore could not finish after it wrote the record, such
    /// as a pin that it could not delete.
    pub warnings: Vec<String>,
    /// What the restore deleted of an earlier restore that stopped, before
    /// it rebuilt the workspace. It makes each deleted branch again, at the
    /// same commit.
    pub stopped: StoppedRestore,
}

/// The outcome of [`Workspaces::restore`](crate::Workspaces::restore).
#[derive(Debug)]
pub enum RestoreOutcome {
    /// The workspace is back.
    Restored(Box<Restored>),
    /// Nothing was built, and the archive is whole.
    Refused(RestoreRefusal),
}

/// What [`Workspaces::remove_archive`](crate::Workspaces::remove_archive) did.
#[derive(Debug)]
#[non_exhaustive]
pub struct ArchivedRemoval {
    /// The archive that it deleted.
    pub archive: Archive,
    /// Why a pin could not be deleted, for each one.
    pub warnings: Vec<String>,
    /// The directory of the archived workspace's service data, which
    /// [`crate::Lifecycle::delete_archive`] deleted, or `None` when it had
    /// none or a live workspace has the archive's stable id.
    pub services: Option<std::path::PathBuf>,
    /// How many Keychain items of the workspace's secrets it deleted.
    pub secrets: usize,
    /// What [`crate::Lifecycle::delete_archive`] deleted of a restore of the
    /// archive that stopped.
    pub stopped: StoppedRestore,
}
