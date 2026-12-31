//! Why an archive is refused, and what of a workspace it cannot keep.

use std::fmt;
use std::path::{Path, PathBuf};

use crate::archive::admit::submodule_items;
use crate::archive::first_few;
use crate::archive::{Archive, UnusableReason};
use crate::backend::{Concealed, Files, Operation, Repositories, Unread};

/// How git sees a file of a checkout.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum FileStatus {
    /// Git tracks the file.
    Tracked,
    /// Git neither tracks nor ignores the file.
    Untracked,
    /// Git ignores the file.
    Ignored,
}

/// What a checkout or the workspace's directory holds that an archive
/// cannot represent.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum UnkeptKind {
    /// A git operation stands paused, in the checkout or in a submodule.
    Paused {
        /// The submodule's path with `/` after it, or empty for the
        /// checkout itself.
        at: String,
        /// The operation.
        operation: Operation,
    },
    /// A repository inside the checkout that git does not track.
    Nested {
        /// Its path, relative to the checkout, with `/` after it.
        path: String,
        /// Each of its commits that no remote of it holds, with the reference
        /// that holds the commit.
        held: Vec<String>,
    },
    /// A part of the checkout that mxv cannot read, so it cannot tell which
    /// commits the part holds.
    Unread(Unread),
    /// Work of an initialised submodule, or of the git directory of a
    /// submodule that no folder leads to: a change, an ignored path, a stash
    /// or an unpushed commit.
    Submodule {
        /// The submodule's path, relative to the checkout.
        path: String,
        /// The work, as `git status` prints a change, or a commit.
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
    /// A file marked skip-worktree or assume-unchanged with local edits, or a
    /// submodule with such a mark that has another commit checked out than the
    /// index names.
    Hidden {
        /// The directory whose index marks the file: empty for the checkout
        /// itself, or a submodule's path with `/` after it.
        at: String,
        /// The file, relative to `at`.
        path: String,
        /// Whether it is marked skip-worktree, or else assume-unchanged.
        skip_worktree: bool,
        /// Whether it is a submodule.
        submodule: bool,
    },
    /// A file below the checkout that no listing of git accounts for, such
    /// as a file in a submodule directory that is not initialised.
    Unlisted {
        /// The file, relative to the checkout.
        path: String,
    },
    /// An ignored path outside the disposable set that the archive cannot
    /// keep: one that holds a repository, or that is neither a file, a link
    /// nor a directory, such as a device.
    Ignored {
        /// The path, relative to the checkout.
        path: String,
    },
    /// An entry of the workspace's directory that mxv cannot copy, such as
    /// a socket.
    Root {
        /// The entry, relative to the workspace's directory.
        entry: String,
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
            UnkeptKind::Paused { at, operation } => {
                let what = match operation {
                    Operation::Merge => "a merge",
                    Operation::Rebase => "a rebase",
                    Operation::CherryPick => "a cherry-pick",
                    Operation::Revert => "a revert",
                    Operation::Sequence => "a sequence of cherry-picks or reverts",
                    Operation::Bisect => "a bisect",
                };
                match at.trim_end_matches('/') {
                    "" => write!(formatter, "{what} is paused"),
                    submodule => {
                        write!(formatter, "{what} is paused in the submodule {submodule}")
                    }
                }
            }
            UnkeptKind::Nested { path, held } => {
                write!(formatter, "the repository {path}, which git does not track")?;
                match held.len() {
                    0 => Ok(()),
                    number => write!(
                        formatter,
                        ", holds {number} {} that no remote of it holds: {}",
                        if number == 1 { "commit" } else { "commits" },
                        first_few(held)
                    ),
                }
            }
            UnkeptKind::Unread(unread) => write!(formatter, "{unread}"),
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
            UnkeptKind::Hidden {
                at,
                path,
                skip_worktree,
                submodule,
            } => {
                let flag = if *skip_worktree {
                    "skip-worktree"
                } else {
                    "assume-unchanged"
                };
                if *submodule {
                    return write!(
                        formatter,
                        "the submodule {at}{path} is marked {flag} and has another commit checked out than the index names"
                    );
                }
                write!(
                    formatter,
                    "the file {at}{path} is marked {flag} and has local edits"
                )
            }
            UnkeptKind::Unlisted { path } => {
                write!(formatter, "git does not list the file {path}")
            }
            UnkeptKind::Ignored { path } => write!(formatter, "the ignored path {path}"),
            UnkeptKind::Root { entry } => write!(formatter, "{entry}"),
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

    /// Adds what `found` says about the checkout at `checkout`, in
    /// `folder`.
    pub(crate) fn add_concealed(&mut self, folder: &str, checkout: &Path, found: &Concealed) {
        for path in &found.nested {
            self.push(
                folder,
                checkout,
                UnkeptKind::Nested {
                    path: path.clone(),
                    held: Vec::new(),
                },
            );
        }
        for hidden in &found.hidden {
            self.push(
                folder,
                checkout,
                UnkeptKind::Hidden {
                    at: hidden.at.clone(),
                    path: hidden.path.clone(),
                    skip_worktree: hidden.skip_worktree,
                    submodule: hidden.submodule,
                },
            );
        }
        for (submodule, work) in submodule_items(checkout, found) {
            self.push(
                folder,
                checkout,
                UnkeptKind::Submodule {
                    path: submodule.path.clone(),
                    work,
                    files: submodule.files,
                    dir: submodule.dir.clone(),
                },
            );
        }
        for unread in &found.unread {
            self.push(folder, checkout, UnkeptKind::Unread(unread.clone()));
        }
        for path in &found.unlisted {
            self.push(
                folder,
                checkout,
                UnkeptKind::Unlisted { path: path.clone() },
            );
        }
        for paused in &found.paused {
            self.push(
                folder,
                checkout,
                UnkeptKind::Paused {
                    at: paused.at.clone(),
                    operation: paused.operation,
                },
            );
        }
    }

    /// Adds `found`, the repositories of the checkout at `checkout`, in
    /// `folder`, that git does not track: the commits of each one go to its item,
    /// or to a new one when git's listing leaves the repository out.
    pub(super) fn add_repositories(&mut self, folder: &str, checkout: &Path, found: &Repositories) {
        for repository in &found.held {
            let at = format!("{}/", repository.path);
            let texts = repository.commits.iter().map(ToString::to_string).collect();
            let own = self.items.iter_mut().filter(|item| item.folder == folder);
            let listed = own.map(|item| &mut item.kind).find_map(|kind| {
                if let UnkeptKind::Nested { path, held } = kind
                    && *path == at
                {
                    Some(held)
                } else {
                    None
                }
            });
            match listed {
                Some(held) => *held = texts,
                None => self.push(
                    folder,
                    checkout,
                    UnkeptKind::Nested {
                        path: at,
                        held: texts,
                    },
                ),
            }
        }
        for unread in &found.unread {
            if let Unread::Repository(path) = unread {
                // The repository's own line stands for the files of its git
                // directory.
                let git_dir = format!("{path}/.git/");
                self.items.retain(|item| {
                    item.folder != folder
                        || !matches!(&item.kind, UnkeptKind::Unlisted { path } if path.starts_with(&git_dir))
                });
            }
            // [`Unkeepable::add_concealed`] can name the folder of a submodule already.
            let same = |item: &Unkept| {
                item.folder == folder
                    && matches!(&item.kind, UnkeptKind::Unread(one) if one.stands_for(unread))
            };
            if !self.items.iter().any(same) {
                self.push(folder, checkout, UnkeptKind::Unread(unread.clone()));
            }
        }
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
    /// An archive already holds the name, and it is not one that moves to a
    /// dated name, as [`EarlierArchive`](crate::EarlierArchive) does.
    NameTaken(Box<Archive>),
    /// The archive of the name stopped before it retired every checkout,
    /// and its workspace was removed afterwards, so nothing says that the
    /// archive holds the whole workspace and it is never finished.
    /// `Workspaces::repair` moves it aside.
    WorkspaceRemoved(Box<Archive>),
    /// The archive of the name has not finished, its workspace is gone, and
    /// the pin of a checkout no longer names its commit, so it cannot be
    /// finished. `Workspaces::repair` moves it aside.
    PinsGone(Box<Archive>),
    /// mxv stopped while it moved the archive to its dated name, so
    /// two records hold one archive id and the archive's files are split
    /// between their directories. The archive holds the other record.
    /// `Workspaces::repair` of either name finishes the move.
    RenameUnfinished(Box<Archive>),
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
    /// A checkout differs from what the archive admitted. The checkout is
    /// back in its place and the record stays.
    SourceChanged {
        /// The checkout's folder.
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
