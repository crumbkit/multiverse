//! Compares a path with the directories that a sandbox judges it against.
//!
//! One place has several spellings: macOS's data volume prefix, another
//! letter case, or another path to the same directory. The names decide
//! first, without a look at the disk, so an entry that changes meanwhile
//! cannot change their answer. The device and inode of the directories above
//! the path can then only add a match.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use super::linked::same_entry;
use super::program::without_data_volume;

/// Reports whether `path` is `dir` or lies inside it, by its names or by the
/// directories above it.
pub(super) fn is_inside(path: &Path, dir: &Path) -> bool {
    without_data_volume(path).starts_with(without_data_volume(dir)) || is_below(path, dir)
}

/// Reports whether `path` may be one of `dirs` or lie inside one, as
/// [`is_inside`] does, also when only the letter case of its names differs.
/// On a disk that minds case that matches too much, so a caller uses it only
/// where a match leaves out a grant.
pub(super) fn may_be_inside(path: &Path, dirs: &BTreeSet<PathBuf>) -> bool {
    let folded = folded(path);
    dirs.iter()
        .any(|dir| folded.starts_with(self::folded(dir)) || is_below(path, dir))
}

/// Returns `path` without the data volume prefix and in lower case.
fn folded(path: &Path) -> PathBuf {
    PathBuf::from(without_data_volume(path).to_string_lossy().to_lowercase())
}

/// Reports whether `path` or a directory above it is the same entry of the
/// disk as `dir`.
fn is_below(path: &Path, dir: &Path) -> bool {
    path.ancestors().any(|above| same_entry(above, dir))
}
