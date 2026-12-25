//! Walks a directory for the bytes that it takes on disk, the bytes that
//! its deletion frees and the time of its newest change.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, Metadata};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::store;

/// What one walk of a workspace's directory adds up.
#[derive(Default)]
pub(super) struct Walk {
    /// The device and inode of each file with several hard links that the
    /// walk counted.
    linked: HashSet<(u64, u64)>,
    /// The bytes of every entry.
    pub(super) bytes: u64,
    /// The bytes of each disposable path, by its index in the plan.
    pub(super) marked: BTreeMap<usize, u64>,
    /// The newest modification or status-change time of an entry outside
    /// the disposable paths.
    pub(super) modified: Option<SystemTime>,
}

impl Walk {
    /// Notes the modification and status-change times of `metadata`.
    pub(super) fn touched(&mut self, metadata: &Metadata) {
        if let Some(time) = changed(metadata) {
            self.modified = Some(self.modified.map_or(time, |newest| newest.max(time)));
        }
    }

    /// Adds the entry `metadata`, inside the disposable path `mark` or
    /// outside every one, and returns whether it is a directory to descend
    /// into.
    fn add(&mut self, metadata: &Metadata, mark: Option<usize>, git: bool) -> bool {
        let is_directory = metadata.is_dir();
        if !is_directory && links(metadata) > 1 && !self.linked.insert(inode(metadata)) {
            return false;
        }
        let bytes = on_disk(metadata);
        self.bytes = self.bytes.saturating_add(bytes);
        match mark {
            Some(index) => {
                let total = self.marked.entry(index).or_default();
                *total = total.saturating_add(bytes);
            }
            None if !git => self.touched(metadata),
            None => {}
        }
        is_directory
    }
}

/// Returns the later of the modification and status-change times of
/// `metadata`.
#[cfg(unix)]
fn changed(metadata: &Metadata) -> Option<SystemTime> {
    use std::os::unix::fs::MetadataExt as _;
    use std::time::Duration;
    let status = u64::try_from(metadata.ctime()).ok().and_then(|seconds| {
        let nanos = u32::try_from(metadata.ctime_nsec()).unwrap_or_default();
        SystemTime::UNIX_EPOCH.checked_add(Duration::new(seconds, nanos))
    });
    match (metadata.modified().ok(), status) {
        (Some(modified), Some(status)) => Some(modified.max(status)),
        (modified, status) => modified.or(status),
    }
}

/// Returns the modification time of `metadata`, where no status-change
/// time is known.
#[cfg(not(unix))]
fn changed(metadata: &Metadata) -> Option<SystemTime> {
    metadata.modified().ok()
}

/// Returns the bytes that the entry of `metadata` takes on disk: its
/// allocated 512-byte blocks.
#[cfg(unix)]
fn on_disk(metadata: &Metadata) -> u64 {
    use std::os::unix::fs::MetadataExt as _;
    metadata.blocks().saturating_mul(512)
}

/// Returns the length of the entry of `metadata`, where no block count is
/// known.
#[cfg(not(unix))]
fn on_disk(metadata: &Metadata) -> u64 {
    metadata.len()
}

/// Returns the number of hard links of the entry of `metadata`.
#[cfg(unix)]
pub(crate) fn links(metadata: &Metadata) -> u64 {
    use std::os::unix::fs::MetadataExt as _;
    metadata.nlink()
}

/// Returns 1, where hard links are not counted.
#[cfg(not(unix))]
pub(crate) fn links(_metadata: &Metadata) -> u64 {
    1
}

/// Returns the device and inode of the entry of `metadata`.
#[cfg(unix)]
fn inode(metadata: &Metadata) -> (u64, u64) {
    use std::os::unix::fs::MetadataExt as _;
    (metadata.dev(), metadata.ino())
}

/// Returns nothing that tells two entries apart, where hard links are not
/// counted.
#[cfg(not(unix))]
fn inode(_metadata: &Metadata) -> (u64, u64) {
    (0, 0)
}

/// Walks `root` without following symbolic links. `marks` maps the
/// absolute path of each disposable path to its index, and `git` holds the
/// `.git` entry of each checkout, whose times, and the times of the files
/// below it, do not count.
pub(super) fn walk(
    root: &Path,
    marks: &BTreeMap<PathBuf, usize>,
    git: &HashSet<PathBuf>,
    totals: &mut Walk,
) {
    let mut stack = vec![(root.to_path_buf(), None, false)];
    while let Some((path, mark, in_git)) = stack.pop() {
        let Ok(metadata) = fs::symlink_metadata(&path) else {
            continue;
        };
        let mark = mark.or_else(|| marks.get(&path).copied());
        let in_git = in_git || git.contains(&path);
        if !totals.add(&metadata, mark, in_git) {
            continue;
        }
        let Ok(entries) = store::read_dir(&path) else {
            continue;
        };
        for entry in entries.flatten() {
            stack.push((entry.path(), mark, in_git));
        }
    }
}

/// Returns the git directory of the checkout at `checkout`: the directory
/// that its `.git` file names, or its `.git` directory.
pub(super) fn git_dir(checkout: &Path) -> Option<PathBuf> {
    let dot_git = checkout.join(".git");
    let metadata = fs::symlink_metadata(&dot_git).ok()?;
    if metadata.is_dir() {
        return Some(dot_git);
    }
    let text = store::read_to_string(&dot_git).ok()?;
    let named = text.lines().next()?.strip_prefix("gitdir:")?.trim();
    Some(checkout.join(named))
}

/// Returns the bytes that deleting the tree at `root` frees: the blocks of
/// each directory, and of each file whose every hard link lies inside the
/// tree. A file with a hard link elsewhere, such as in a package store,
/// frees nothing.
pub(crate) fn freeable(root: &Path) -> u64 {
    let mut files: HashMap<(u64, u64), (u64, u64, u64)> = HashMap::new();
    let mut total: u64 = 0;
    let mut stack = vec![root.to_path_buf()];
    while let Some(path) = stack.pop() {
        let Ok(metadata) = fs::symlink_metadata(&path) else {
            continue;
        };
        if metadata.is_dir() {
            total = total.saturating_add(on_disk(&metadata));
            if let Ok(entries) = store::read_dir(&path) {
                stack.extend(entries.flatten().map(|entry| entry.path()));
            }
            continue;
        }
        if links(&metadata) <= 1 {
            total = total.saturating_add(on_disk(&metadata));
            continue;
        }
        let seen =
            files
                .entry(inode(&metadata))
                .or_insert((on_disk(&metadata), links(&metadata), 0));
        seen.2 = seen.2.saturating_add(1);
    }
    files
        .values()
        .filter(|(_, links, seen)| seen >= links)
        .fold(total, |sum, (bytes, _, _)| sum.saturating_add(*bytes))
}
