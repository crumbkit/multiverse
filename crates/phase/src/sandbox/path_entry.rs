//! Finds the place that a path from the caller's `PATH` leads to, for the
//! read grants of a sandbox.
//!
//! A path that passes through a symbolic link inside a path that the app
//! may write adds nothing to what the app may read, also when the path
//! itself is spelled outside every path that the app may write.

use std::collections::{BTreeSet, VecDeque};
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use super::linked::same_entry;
use super::program::{MAX_LINKS, plain};

/// Returns the place that `path`, an absolute path, leads to, with its
/// symbolic links resolved, or `None` when a link on the way lies inside one
/// of `write`, the paths that the app may write.
///
/// The links judged and the place returned come from one walk of the path,
/// so a link that changes afterwards changes neither. The walk also returns
/// `None` when it follows more than [`MAX_LINKS`] links, when a name that was
/// not a link leads elsewhere a moment later, and when a name that exists
/// cannot be resolved. From the first name that does not exist, the place
/// keeps the names as `path` or a link spells them.
///
/// The walk takes each name in the spelling that the disk stores, and drops
/// the prefix of macOS's data volume before it compares a link with `write`,
/// so another letter case or that prefix hides no link.
pub(super) fn place(path: &Path, write: &BTreeSet<PathBuf>) -> Option<PathBuf> {
    let mut followed = 0;
    let mut place = PathBuf::from("/");
    let mut pending: VecDeque<OsString> = names(path).collect();
    while let Some(name) = pending.pop_front() {
        if name == "/" {
            place = PathBuf::from("/");
        } else if name == ".." {
            place.pop();
        } else if name != "." {
            let next = place.join(&name);
            if let Ok(target) = std::fs::read_link(&next) {
                if followed == MAX_LINKS || is_writable(&next, write) {
                    return None;
                }
                followed += 1;
                for name in names(&target).rev() {
                    pending.push_front(name);
                }
            } else if let Ok(found) = next.canonicalize() {
                if found.parent() != Some(place.as_path()) || !same_entry(&next, &found) {
                    return None;
                }
                place = found;
            } else if next.symlink_metadata().is_ok() {
                return None;
            } else {
                return Some(pending.iter().fold(next, |place, name| place.join(name)));
            }
        }
    }
    Some(place)
}

/// Returns the names of `path`, with `/` first for an absolute one.
fn names(path: &Path) -> impl DoubleEndedIterator<Item = OsString> {
    path.components()
        .map(|component| component.as_os_str().to_owned())
}

/// Reports whether `link` lies inside one of `write`.
fn is_writable(link: &Path, write: &BTreeSet<PathBuf>) -> bool {
    let link = plain(link);
    write.iter().any(|path| link.starts_with(plain(path)))
}
