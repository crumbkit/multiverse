//! The failures of `mxv archive`, `mxv restore` and `mxv remove --archived`,
//! each with a stable code and a next step (KIT-3).

use std::path::PathBuf;

use multiverse::{MirrorLoss, RepoUrlError, Unkept};

mod asked;
mod codes;
mod document;
mod holders;
mod message;
pub(crate) mod remedy;
mod steps;

#[cfg(test)]
pub(crate) use asked::tests::texts as repair_texts;
pub(crate) use asked::{Asked, Given, lost as lost_holders};
pub use codes::{
    ARCHIVE_CHANGED, ARCHIVE_CHECKOUT_UNUSABLE, ARCHIVE_IN_USE, ARCHIVE_MIRROR_MISSING,
    ARCHIVE_NAME_TAKEN, ARCHIVE_NOT_FOUND, ARCHIVE_ORIGIN_REFUSED, ARCHIVE_PINS_GONE,
    ARCHIVE_RECORD_TOO_LARGE, ARCHIVE_RENAME_UNFINISHED, ARCHIVE_SOURCE_CHANGED,
    ARCHIVE_UNFINISHED, ARCHIVE_UNKEEPABLE, ARCHIVE_VOLUMES_IN_USE, ARCHIVE_WORKSPACE_REMOVED,
    RESTORE_BRANCH_MOVED, RESTORE_COMMIT_MISSING, RESTORE_HOST_HOOK_MISSING,
    RESTORE_IGNORED_DAMAGED, RESTORE_IGNORED_TAKEN, RESTORE_MIRROR_MISSING, RESTORE_NAME_TAKEN,
    RESTORE_NOT_FOUND, RESTORE_ROOT_FILE_CHANGED, RESTORE_UNFINISHED,
};
pub(crate) use holders::{Finisher, Holder, Occupant, PinHolder, Repair};
pub(crate) use steps::{ARCHIVE_GOES, abandoned, goes, put_back, repaired, restore_changed};

/// Why an archive or a restore stopped.
#[derive(Debug)]
pub(crate) enum ArchiveFailure {
    /// No workspace or archive has the name.
    NotFound {
        /// The name.
        name: String,
    },
    /// An archive holds the name.
    NameTaken {
        /// The name.
        name: String,
        /// The archive that holds the name.
        holder: Holder,
    },
    /// A checkout differs from what the archive admitted.
    SourceChanged {
        /// The workspace's name.
        name: String,
        /// The checkout's folder.
        folder: String,
        /// What differs.
        differences: Vec<String>,
        /// What the caller gave.
        given: Given,
    },
    /// The mirrors of an archive's clones are gone, and the restore may not
    /// fetch.
    RestoreMirrorMissing {
        /// The archive's name.
        name: String,
        /// Each checkout whose mirror is gone.
        checkouts: Vec<MirrorLoss>,
        /// What the caller gave.
        given: Given,
    },
    /// A clone's mirror is gone.
    MirrorMissing {
        /// The checkout's folder.
        folder: String,
        /// The mirror.
        mirror: String,
        /// The path of the repository, or of the clone, whose `mxv new` makes
        /// the mirror again, or `None` when mxv knows neither.
        repo: Option<PathBuf>,
        /// What the caller gave.
        given: Given,
        /// The workspace's name.
        name: String,
    },
    /// The workspace holds work that the archive cannot keep.
    Unkeepable {
        /// The workspace's name.
        name: String,
        /// Each thing that the archive cannot keep.
        items: Vec<Unkept>,
        /// What the caller gave.
        given: Given,
        /// Each path that only a repository's `mxv.toml` declares disposable,
        /// which `--force` deletes too.
        manifest: Vec<String>,
    },
    /// A process outside phase works in the workspace.
    InUse {
        /// The workspace's name.
        name: String,
        /// Which process, in a clause.
        reason: String,
        /// What the caller gave.
        given: Given,
    },
    /// A checkout cannot be read.
    Unusable {
        /// The checkout's folder.
        folder: String,
        /// Why, in a clause.
        reason: String,
        /// The workspace's name.
        name: String,
        /// The repairs, the one that loses nothing first.
        repairs: Vec<Repair>,
        /// What the caller gave.
        given: Given,
    },
    /// The archive has not finished.
    Unfinished {
        /// The name.
        name: String,
        /// The command that finishes the archive.
        finisher: Finisher,
        /// Each repository and mirror that held a pin and is not there.
        lost: Vec<PathBuf>,
    },
    /// The archive has not finished, and the pin of no checkout names its
    /// commit any more.
    PinsGone {
        /// The name.
        name: String,
        /// What the caller gave.
        given: Given,
        /// Each repository and mirror that held a pin and is not there.
        lost: Vec<PathBuf>,
    },
    /// The archive stopped before it retired every checkout, and its
    /// workspace was removed.
    WorkspaceRemoved {
        /// The name.
        name: String,
    },
    /// mxv started to move the archive to a dated name and did not
    /// finish, so another record holds the same archive.
    RenameUnfinished {
        /// The name.
        name: String,
        /// The name of the other record.
        other: String,
    },
    /// The record would be larger than a record may be.
    RecordTooLarge {
        /// The workspace's name.
        name: String,
        /// The size that the record would have, in bytes.
        bytes: u64,
        /// The largest record, in bytes.
        most: u64,
        /// The directory that holds the most of the files that the record
        /// lists, relative to the workspace's directory.
        largest: Option<String>,
        /// What the caller gave.
        given: Given,
    },
    /// A live workspace has the stable id of the archive's volumes.
    VolumesInUse {
        /// The archive's name.
        name: String,
        /// The live workspace.
        workspace: String,
        /// What the caller gave.
        given: Given,
    },
    /// The archive of the name is not the one that the question was about.
    Changed {
        /// The archive's name.
        name: String,
        /// What the caller gave.
        given: Given,
    },
    /// The archive is not the one that the question of `mxv clean --expire`
    /// was about.
    ExpiryChanged {
        /// The archive's name.
        name: String,
    },
    /// The workspace or its archive is not what the question of `mxv
    /// archive` was about.
    WorkspaceChanged {
        /// The workspace's name.
        name: String,
        /// What the caller gave.
        given: Given,
    },
    /// No archive has the name.
    RestoreNotFound {
        /// The name.
        name: String,
    },
    /// The archive has not finished.
    RestoreUnfinished {
        /// The name.
        name: String,
        /// The command that finishes the archive.
        finisher: Finisher,
        /// Each repository and mirror that held a pin and is not there.
        lost: Vec<PathBuf>,
    },
    /// Something holds the name or the directory.
    RestoreNameTaken {
        /// The name.
        name: String,
        /// The directory.
        path: String,
        /// What holds the name or the directory.
        occupant: Occupant,
        /// What the caller gave.
        given: Given,
    },
    /// A worktree's branch moved.
    BranchMoved {
        /// The archive's name.
        name: String,
        /// The checkout's folder.
        folder: String,
        /// The branch.
        branch: String,
        /// The pinned commit.
        pinned: String,
        /// The branch's commit now.
        tip: String,
        /// The repository that holds the branch.
        repository: PathBuf,
        /// What the caller gave.
        given: Given,
    },
    /// The archived commit is gone.
    CommitMissing {
        /// The archive's name.
        name: String,
        /// The checkout's folder.
        folder: String,
        /// The commit.
        commit: String,
        /// What held the commit.
        holder: PinHolder,
        /// What the caller gave.
        given: Given,
    },
    /// A file of the archive changed.
    RootFileChanged {
        /// The archive's name.
        name: String,
        /// The file.
        path: String,
        /// The archive's copy of the file.
        copy: PathBuf,
        /// What the caller gave.
        given: Given,
    },
    /// The archive's copy of an ignored file is missing or differs from
    /// its digest.
    IgnoredDamaged {
        /// The archive's name.
        name: String,
        /// Each archived path, such as `app/.env`.
        paths: Vec<String>,
        /// What the caller gave.
        given: Given,
        /// The archive's tar of the ignored files.
        tar: PathBuf,
    },
    /// The rebuilt workspace already holds something at an ignored file's
    /// path.
    IgnoredTaken {
        /// The archive's name.
        name: String,
        /// Each archived path, such as `app/.env`.
        paths: Vec<String>,
        /// What the caller gave.
        given: Given,
    },
    /// The archive holds files that another program's archive hook kept.
    HostHookMissing {
        /// The archive's name.
        name: String,
        /// The name of the host profile that owned the workspace, or
        /// `unknown`.
        owner: String,
    },
    /// The repository of an archived worktree is not where it was.
    RepositoryGone {
        /// The archive's name.
        name: String,
        /// The repository.
        path: PathBuf,
        /// What the caller gave.
        given: Given,
    },
    /// The archive records an origin of a clone that mxv does not fetch
    /// from, which only an archive written by an older mxv can hold.
    OriginRefused {
        /// The archive's name.
        name: String,
        /// The folder of the clone whose origin it is.
        folder: String,
        /// Why the origin is refused. It holds no part of the origin.
        refusal: RepoUrlError,
        /// The file of the archive's record.
        record: PathBuf,
        /// What the caller gave.
        given: Given,
    },
}
