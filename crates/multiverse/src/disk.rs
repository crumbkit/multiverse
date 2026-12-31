//! Measures the disk use of a workspace, finds its disposable paths and
//! when its checkouts last changed. `clean` deletes the disposable paths.
//!
//! [`Workspaces::disk_usage`] walks a workspace's directory once. It counts
//! the bytes that each file takes on disk, which are its allocated blocks
//! and may be fewer or more than its length. It counts a file with several
//! hard links once, and it counts a symbolic link as the link itself and
//! never follows it. An entry that cannot be read, such as a directory
//! without read permission, counts as no bytes, so the sizes can fall
//! short and never fail. APFS clones, such as the `node_modules/` that
//! `mxv new` clones, share their blocks until a file changes, and each
//! clone counts its blocks in full, so the sizes of cloned directories
//! overstate what they free.
//!
//! The same walk finds when the workspace's checkouts last changed: the
//! newest modification or status-change time (`mtime` or `ctime`) of a file
//! or directory outside the disposable paths and `.git`, and of the `HEAD`,
//! index and reflog of each checkout's git directory, which a commit, a
//! checkout or a staged change writes. A directory's times change when an
//! entry in it is created, renamed or deleted, so a deletion counts as a
//! change. The status-change time cannot be set back, so a file whose
//! modification time a tool restored still counts as changed.
//!
//! A disposable directory is kept whole when it holds a nested repository
//! at any depth, which may hold commits that exist nowhere else, when it
//! holds the mount point of another file system, when it is deeper than
//! [`tree::MOST_DEPTH`], or when mxv cannot read all of it.
//! [`DiskUsage::kept`] lists it with the reason. The checks and the
//! deletion work by file descriptor from the checkout's root, as the
//! `tree` module describes.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::backend::Backend;
use crate::disposable::{DisposableSet, DisposableSource};
use crate::error::Error;
use crate::record::{Checkout, Workspace};
use crate::store;
use crate::workspaces::{Entry, Workspaces};

mod clean;
mod repositories;
pub(crate) mod service_data;
#[cfg(test)]
mod tests;
mod tree;
mod volume;
mod walk;

pub use clean::{Cleaned, FailedPath};
pub(crate) use repositories::{FoundRepository, on_disk, repositories};
pub(crate) use tree::{MOST_DEPTH, keep_reason};
use walk::{Walk, git_dir, walk};
pub(crate) use walk::{freeable, links};

/// Deletes the directory `relative`, such as `app/`, of the directory
/// `root` and everything below it by file descriptor, as [`tree`]
/// describes.
pub(crate) fn remove_tree(root: &Path, relative: &str) -> Result<(), tree::Failure> {
    tree::remove(root, relative, &mut |_| {})
}

/// The files of a checkout's git directory that a commit, a checkout or a
/// staged change writes.
const GIT_FILES: &[&str] = &["HEAD", "index", "logs/HEAD"];

/// A workspace's disk use and when its checkouts last changed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct DiskUsage {
    /// The bytes that the workspace's directory takes on disk.
    pub bytes: u64,
    /// The bytes that the disposable paths take on disk.
    pub disposable_bytes: u64,
    /// The newest modification or status-change time of an entry outside
    /// the disposable paths or of a checkout's git `HEAD`, index or reflog,
    /// or `None` when the workspace holds no such entry.
    pub modified: Option<SystemTime>,
    /// Each disposable path, in the order that `git status` reports them,
    /// checkout by checkout.
    pub disposable: Vec<DisposablePath>,
    /// Each path that the disposable set matches and that mxv keeps, with
    /// the reason, such as a directory that holds a nested repository.
    pub kept: Vec<KeptPath>,
    /// Why a checkout's disposable set holds fewer globs than its
    /// `mxv.toml` declares, such as an invalid manifest.
    pub warnings: Vec<String>,
}

/// A disposable path of a checkout.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct DisposablePath {
    /// The checkout's name, such as `app`.
    pub checkout: String,
    /// The path relative to the checkout, as `git status` prints it, such
    /// as `target/` or `web/node_modules/`.
    pub path: String,
    /// The bytes that the path takes on disk. In the result of
    /// [`Workspaces::clean`], the bytes that deleting it freed.
    pub bytes: u64,
    /// What made the path disposable: a built-in name, the config file, or
    /// only the repository's `mxv.toml`.
    pub source: DisposableSource,
}

/// A path that the disposable set matches and that mxv keeps.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct KeptPath {
    /// The checkout's name, such as `app`.
    pub checkout: String,
    /// The path relative to the checkout, as `git status` prints it.
    pub path: String,
    /// Why mxv keeps it.
    pub reason: String,
}

impl KeptPath {
    /// Returns the path `path` of the checkout `checkout`, which mxv keeps
    /// for `reason`.
    #[must_use]
    pub fn new(checkout: String, path: String, reason: String) -> Self {
        Self {
            checkout,
            path,
            reason,
        }
    }
}

/// Returns the path of `path` in the checkout at `checkout`, without the
/// trailing `/` of a directory.
fn absolute(checkout: &Path, path: &str) -> PathBuf {
    checkout.join(path.trim_end_matches('/'))
}

impl<B: Backend> Workspaces<B> {
    /// Returns the disposable paths of each checkout of `workspace` that
    /// exists, as `git status` reports its ignored paths and the
    /// checkout's disposable set matches them, without their sizes, the
    /// matched paths that hold a nested repository, and the warnings of the
    /// disposable sets. `extra` names more disposable paths than that set.
    #[expect(
        clippy::type_complexity,
        reason = "a private helper returns its three lists to one caller"
    )]
    fn disposable_paths(
        &self,
        workspace: &Workspace,
        extra: Option<&DisposableSet>,
    ) -> Result<(Vec<DisposablePath>, Vec<KeptPath>, Vec<String>), Error> {
        let mut found = Vec::new();
        let mut kept = Vec::new();
        let mut warnings = Vec::new();
        for checkout in &workspace.checkouts {
            // An unfinished checkout's directory may be a partial clone,
            // which git cannot read, and nothing in it is disposable yet.
            if Entry::at(&checkout.path)? != Entry::Present
                || !checkout.path.is_dir()
                || workspace.is_unfinished(checkout)
            {
                continue;
            }
            let (mut set, warning) = self.disposable_set(workspace, checkout);
            warnings.extend(warning);
            if let Some(extra) = extra {
                set = set.and(extra.clone());
            }
            let changes = self.backend.changes_outside_submodules(&checkout.path)?;
            for path in changes.ignored {
                let Some(source) = set.source(&path) else {
                    continue;
                };
                if let Some(reason) = keep_reason(&checkout.path, &path) {
                    kept.push(KeptPath {
                        checkout: checkout.name.clone(),
                        reason,
                        path,
                    });
                    continue;
                }
                found.push(DisposablePath {
                    checkout: checkout.name.clone(),
                    path,
                    bytes: 0,
                    source,
                });
            }
        }
        Ok((found, kept, warnings))
    }

    /// Returns the disk use of `workspace` and when its checkouts last
    /// changed, as the module docs describe. A workspace whose directory is
    /// gone uses no bytes.
    ///
    /// # Errors
    ///
    /// Returns the failure of `git status` in a checkout, and
    /// [`Error::Inaccessible`] when mxv cannot tell whether a checkout's
    /// directory exists.
    pub fn disk_usage(&self, workspace: &Workspace) -> Result<DiskUsage, Error> {
        self.disk_usage_and(workspace, None)
    }

    /// Returns what [`Workspaces::disk_usage`] returns, with the paths that
    /// `extra` matches counted as disposable too, for an archive that deletes
    /// more than the disposable set.
    pub(crate) fn disk_usage_and(
        &self,
        workspace: &Workspace,
        extra: Option<&DisposableSet>,
    ) -> Result<DiskUsage, Error> {
        let (mut disposable, kept, warnings) = self.disposable_paths(workspace, extra)?;
        let checkout_of = |found: &DisposablePath| -> Option<&Checkout> {
            workspace
                .checkouts
                .iter()
                .find(|checkout| checkout.name == found.checkout)
        };
        let mut marks: BTreeMap<PathBuf, usize> = disposable
            .iter()
            .enumerate()
            .filter_map(|(index, found)| {
                checkout_of(found).map(|checkout| (absolute(&checkout.path, &found.path), index))
            })
            .collect();
        // A kept path is neither disposable nor a change of the checkout,
        // so it gets a mark past the plan's that no total reads.
        for (offset, path) in kept.iter().enumerate() {
            if let Some(checkout) = workspace
                .checkouts
                .iter()
                .find(|checkout| checkout.name == path.checkout)
            {
                marks.insert(
                    absolute(&checkout.path, &path.path),
                    disposable.len().saturating_add(offset),
                );
            }
        }
        let git: HashSet<PathBuf> = workspace
            .checkouts
            .iter()
            .map(|checkout| checkout.path.join(".git"))
            .collect();
        let mut totals = Walk::default();
        if Entry::at(&workspace.path)? == Entry::Present {
            walk(&workspace.path, &marks, &git, &mut totals, |path| {
                store::read_dir(path)
            })?;
        }
        for checkout in &workspace.checkouts {
            let Some(dir) = git_dir(&checkout.path)? else {
                continue;
            };
            for file in GIT_FILES {
                if let Ok(metadata) = fs::symlink_metadata(dir.join(file)) {
                    totals.touched(&metadata);
                }
            }
        }
        for (index, found) in disposable.iter_mut().enumerate() {
            found.bytes = totals.marked.get(&index).copied().unwrap_or_default();
        }
        Ok(DiskUsage {
            bytes: totals.bytes,
            disposable_bytes: disposable
                .iter()
                .fold(0, |sum, found| sum.saturating_add(found.bytes)),
            modified: totals.modified,
            disposable,
            kept,
            warnings,
        })
    }
}
