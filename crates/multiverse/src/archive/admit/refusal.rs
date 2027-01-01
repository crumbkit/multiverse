//! Why an archive is refused, and what of a workspace it cannot keep.

use std::fmt;
use std::path::{Path, PathBuf};

use crate::archive::{Archive, UnusableReason};
use crate::backend::{Files, Operation};

/// How git sees a file of a checkout.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum FileStatus {
    /// Git tracks the file.
    Tracked,
    /// Git neither tracks nor ignores the file.
    Untracked,
}

/// What a checkout or the workspace's directory holds that an archive
/// cannot represent.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum UnkeptKind {
    /// A git operation stands paused in the checkout.
    Paused {
        /// The operation.
        operation: Operation,
    },
    /// A repository inside the checkout that git does not track.
    Nested {
        /// Its path, relative to the checkout, with `/` after it.
        path: String,
    },
    /// Work of a submodule kept under `.git/modules` that an archive does not
    /// pin: unpushed commits or stash entries.
    Submodule {
        /// The submodule's path, relative to the checkout, or module name.
        path: String,
        /// The work (e.g. an unpushed commit or stash entries).
        work: String,
        /// What the submodule's folder holds.
        files: Files,
        /// A directory in which git answers for the submodule: its folder, or
        /// its git directory when `files` is not [`Files::Present`].
        dir: PathBuf,
    },
    /// A file of the uncommitted work that is larger than the limit.
    TooLarge {
        /// The file, relative to the checkout.
        path: String,
        /// Its size in bytes.
        bytes: u64,
        /// The limit in bytes.
        most: u64,
        /// How git sees the file.
        status: FileStatus,
    },
}

/// One thing that an archive cannot keep.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Unkept {
    /// The checkout's folder, or `root` for the workspace's directory.
    pub folder: String,
    /// The checkout's directory, or the workspace's directory for `root`.
    pub dir: PathBuf,
    /// What it is.
    pub kind: UnkeptKind,
}

impl fmt::Display for Unkept {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}: ", self.folder)?;
        match &self.kind {
            UnkeptKind::Paused { operation } => {
                let what = match operation {
                    Operation::Merge => "a merge",
                    Operation::Rebase => "a rebase",
                    Operation::CherryPick => "a cherry-pick",
                    Operation::Revert => "a revert",
                    Operation::Sequence => "a sequence of cherry-picks or reverts",
                    Operation::Bisect => "a bisect",
                };
                write!(formatter, "{what} is paused")
            }
            UnkeptKind::Nested { path } => {
                write!(formatter, "the repository {path}, which git does not track")
            }
            UnkeptKind::Submodule {
                path, work, files, ..
            } => {
                let clause = match files.clause() {
                    "" => String::new(),
                    clause => format!("{clause},"),
                };
                write!(formatter, "the submodule {path}{clause} holds {work}")
            }
            UnkeptKind::TooLarge {
                path, bytes, most, ..
            } => write!(
                formatter,
                "the file {path} is {bytes} bytes, over the limit of {most} bytes"
            ),
        }
    }
}

/// Everything in a workspace that an archive cannot represent, which
/// refuses the archive unless the person passes `--force` to lose it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Unkeepable {
    /// Each thing, in the order of the checkouts.
    pub items: Vec<Unkept>,
    /// Each path that only a repository's own `mxv.toml` declares
    /// disposable, with its folder in front, which `--force` deletes too.
    pub manifest: Vec<String>,
}

impl Unkeepable {
    /// Adds `kind` of the checkout in `folder` at `dir`.
    pub(super) fn push(&mut self, folder: &str, dir: &Path, kind: UnkeptKind) {
        self.items.push(Unkept {
            folder: folder.to_owned(),
            dir: dir.to_path_buf(),
            kind,
        });
    }

    /// Reports whether nothing is listed.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
}

/// Why `mxv archive` left a workspace as it was.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ArchiveRefusal {
    /// No workspace has the name.
    NotFound,
    /// `mxv new` has not finished the workspace, so its record names
    /// checkouts that may be missing or partial.
    Creating,
    /// An archive already holds the name.
    NameTaken(Box<Archive>),
    /// A clone's mirror is gone, so nothing could hold its pin.
    MirrorMissing {
        /// The checkout's folder.
        folder: String,
        /// The mirror that the record names.
        mirror: PathBuf,
    },
    /// A checkout is not in a state that an archive can read, such as one
    /// that is gone or that git has locked.
    Unusable {
        /// The checkout's folder.
        folder: String,
        /// Why, which prints as a clause.
        reason: UnusableReason,
    },
    /// The workspace holds work that the archive cannot represent.
    Unkeepable(Box<Unkeepable>),
    /// The workspace changed after it was admitted, so `--force` would lose
    /// more than confirmed.
    SourceChanged {
        /// The checkout's folder or workspace name.
        folder: String,
        /// What differs, one sentence for each difference.
        differences: Vec<String>,
    },
    /// The archive's record would be larger than a record may be.
    RecordTooLarge {
        /// The size that the record would have, in bytes.
        bytes: u64,
        /// The largest record that mxv writes and reads, in bytes.
        most: u64,
        /// The directory that holds the most of the files that the record
        /// lists, relative to the workspace's directory, such as
        /// `app/.venv/`, or `None` when the record lists no file of a
        /// directory.
        largest: Option<String>,
    },
}
