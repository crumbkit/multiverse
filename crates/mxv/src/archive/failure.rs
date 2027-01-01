//! The failures of `mxv archive`, `mxv restore` and `mxv remove --archived`,
//! each with a stable code and a next step (KIT-3).

use std::path::PathBuf;

use multiverse::{MirrorLoss, RepoUrlError, Unkept};

mod asked;
mod codes;
mod document;
mod message;
pub(crate) mod remedy;
mod steps;

#[cfg(test)]
pub(crate) use asked::tests::texts as repair_texts;
pub(crate) use asked::{Asked, Given};
pub use codes::{
    ARCHIVE_CHANGED, ARCHIVE_CHECKOUT_UNUSABLE, ARCHIVE_IN_USE, ARCHIVE_MIRROR_MISSING,
    ARCHIVE_NAME_TAKEN, ARCHIVE_NOT_FOUND, ARCHIVE_ORIGIN_REFUSED, ARCHIVE_RECORD_TOO_LARGE,
    ARCHIVE_SOURCE_CHANGED, ARCHIVE_UNKEEPABLE, RESTORE_COMMIT_MISSING, RESTORE_LEGACY_FILES,
    RESTORE_MIRROR_MISSING, RESTORE_NAME_TAKEN, RESTORE_NOT_FOUND, RESTORE_UNFINISHED,
};
pub(crate) use steps::{ARCHIVE_GOES, goes, restore_changed};

/// What archive already holds a workspace's name.
#[derive(Debug)]
pub(crate) enum NameHolder {
    /// An archive of an earlier workspace holds the name.
    Older,
    /// A restore rebuilt this workspace from the archive and stopped before
    /// deleting the stale archive record.
    Rebuilt,
    /// A restore rebuilt this workspace from the archive, and part of the
    /// workspace is gone since.
    Partly(PathBuf),
}

/// What holds the name or directory of a restore.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Occupant {
    /// A directory exists at the workspace's path, with no live record.
    Directory,
    /// A live workspace record holds the name.
    Workspace,
    /// A restore rebuilt the workspace from the archive, and the directory
    /// at the given path is gone since.
    Partly(PathBuf),
}

/// Where an archived checkout's commit was pinned.
#[derive(Debug)]
pub(crate) enum PinHolder {
    /// A bare mirror of a clone.
    Mirror(PathBuf),
}

/// One way to repair an unusable checkout before archiving.
#[derive(Debug)]
pub(crate) enum Repair {
    /// A manual repair instruction.
    Hand(String),
    /// Resuming an unfinished `mxv add`.
    Resume(crate::failures::add::Resume),
}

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
        holder: NameHolder,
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
    /// A legacy archive stopped partway in an earlier version of mxv.
    RestoreUnfinished {
        /// The name.
        name: String,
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
    /// A legacy archive still holds saved `root/` or
    /// `$XDG_DATA_HOME/mxv/archives/<id>` files on disk that this version of
    /// mxv no longer restores.
    RestoreLegacyFiles {
        /// The archive's name.
        name: String,
        /// Each legacy path still present on disk.
        paths: Vec<PathBuf>,
        /// What the caller gave.
        given: Given,
    },
}
