//! Finds the place that a path from the caller's `PATH` leads to, for the
//! read grants of a sandbox.
//!
//! A path that passes through a symbolic link inside a path that a sandboxed
//! app of the plan may write adds nothing to what the app that starts may
//! read, also when the path itself is spelled outside every such path.

use std::collections::{BTreeSet, VecDeque};
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use super::inside::{is_inside, may_be_inside};
use super::linked::same_entry;
use super::program::MAX_LINKS;
use super::protected::Protected;

/// What decides which paths from the caller's `PATH` an app may read.
#[derive(Debug)]
pub(super) struct PathJudge<'a> {
    /// The paths that the sandboxed apps of the plan may write, with those of
    /// the app that starts.
    pub(super) writes: &'a BTreeSet<PathBuf>,
    /// The checkout of the app that starts, which it may read.
    pub(super) checkout: &'a Path,
    /// The paths that the app may neither read nor write.
    pub(super) protected: &'a [Protected],
}

impl PathJudge<'_> {
    /// Returns the place that `path` leads to, or `None` when it leads
    /// through a link inside one of `writes` or reaches a protected path.
    pub(super) fn place(&self, path: &Path) -> Option<Place> {
        place(path, self.writes).filter(|place| {
            !self
                .protected
                .iter()
                .any(|found| found.reached_by(&place.path))
        })
    }

    /// Returns the place that the `PATH` entry `entry` leads to when the app
    /// may look a program up in it. A place that does not exist yet and lies
    /// inside one of `writes` is `None`, because an app may still make a link
    /// there.
    pub(super) fn looked_up(&self, entry: &Path) -> Option<PathBuf> {
        self.place(entry)
            .map(|place| place.path)
            .filter(|place| place.exists() || !may_be_inside(place, self.writes))
    }

    /// Reports whether `place` lies inside one of `writes` and the grant of
    /// the checkout already covers it. It then gets no read of its own,
    /// because an app may put a link in its place after the launcher's
    /// checks.
    pub(super) fn is_covered(&self, place: &Path) -> bool {
        is_inside(place, self.checkout) && may_be_inside(place, self.writes)
    }
}

/// Where a path leads.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Place {
    /// The place, with the symbolic links on the way resolved.
    pub(super) path: PathBuf,
    /// The link that the last name of the path is, as its directory resolved
    /// and its own name, or `None` when that name is no link.
    pub(super) link: Option<PathBuf>,
}

/// Returns the place that `path`, an absolute path, leads to, with its
/// symbolic links resolved, or `None` when a link on the way lies inside one
/// of `writes`, the paths that the sandboxed apps of the plan may write.
///
/// The links judged and the place returned come from one walk of the path,
/// so a link that changes afterwards changes neither. The walk also returns
/// `None` when it follows more than [`MAX_LINKS`] links, when a name that was
/// not a link leads elsewhere a moment later, and when a name that exists
/// cannot be resolved. From the first name that does not exist, the place
/// keeps the names as `path` or a link spells them.
///
/// [`may_be_inside`] compares each link with `writes`, so another spelling of
/// a write path hides no link.
fn place(path: &Path, writes: &BTreeSet<PathBuf>) -> Option<Place> {
    let mut last = None;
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
                if followed == MAX_LINKS || may_be_inside(&next, writes) {
                    return None;
                }
                // Nothing is pending only once the last name of `path` is
                // reached, so the first such link is that name.
                if pending.is_empty() && last.is_none() {
                    last = Some(next);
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
                return Some(Place {
                    path: pending.iter().fold(next, |place, name| place.join(name)),
                    link: last,
                });
            }
        }
    }
    Some(Place {
        path: place,
        link: last,
    })
}

/// Returns the names of `path`, with `/` first for an absolute one.
fn names(path: &Path) -> impl DoubleEndedIterator<Item = OsString> {
    path.components()
        .map(|component| component.as_os_str().to_owned())
}
