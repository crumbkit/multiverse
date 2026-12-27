//! Refuses a write path of an app that a symbolic link below the app's
//! checkout leads to another place than the path's own name says.
//!
//! A person reads the names in `write`, so each entry grants the place that
//! it names and no other. The check judges the resolved path that the spec
//! holds, not a second resolution, so a link that changes afterwards cannot
//! make the spec grant a path that this check did not see. The launcher
//! refuses a path that the sandbox grants, for reading, for writing or as
//! the program to start, when it resolves elsewhere as the launcher checks
//! the spec again, and the rules that phase adds to the macOS profile name the
//! paths as the spec holds them.

use std::ffi::OsStr;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Component, Path, PathBuf};

use super::{SandboxError, canonical};

/// Checks that no part of `entry` below `checkout`, a canonical path, is a
/// symbolic link. `resolved` is the path that `entry` resolved to when phase
/// put it in the spec, and must be the place that `entry` names. A link in
/// the path of the checkout itself passes, and so does a name spelled in
/// another case than the disk stores on a file system that ignores case.
///
/// # Errors
///
/// Returns [`SandboxError::Linked`] when a link leads `entry` elsewhere,
/// also when nothing exists there.
pub(super) fn check_links(
    checkout: &Path,
    entry: &str,
    resolved: &Path,
) -> Result<(), SandboxError> {
    match elsewhere(checkout, Path::new(entry), resolved) {
        None => Ok(()),
        Some(now) => Err(SandboxError::Linked {
            entry: entry.to_owned(),
            now,
        }),
    }
}

/// Returns the place that a symbolic link leads `entry` to, or `None` when
/// `resolved` is the place that `entry` names.
fn elsewhere(checkout: &Path, entry: &Path, resolved: &Path) -> Option<PathBuf> {
    let found = || Some(resolved.to_path_buf());
    let (Some(names), Ok(rest)) = (
        names_below(checkout, entry),
        resolved.strip_prefix(checkout),
    ) else {
        return found();
    };
    let mut parts = rest.components();
    let mut named = checkout.to_path_buf();
    let mut now = checkout.to_path_buf();
    for (index, name) in names.iter().enumerate() {
        let Some(part) = parts.next() else {
            return found();
        };
        named.push(name);
        now.push(part);
        if std::fs::read_link(&named).is_ok() {
            // A resolved path holds a link only when that link leads
            // nowhere, so the failure names the link's target in its place.
            return match (std::fs::read_link(&now), now.parent()) {
                (Ok(target), Some(parent)) => Some(
                    names
                        .iter()
                        .skip(index + 1)
                        .fold(canonical(&parent.join(target)), |path, name| {
                            path.join(name)
                        }),
                ),
                _ => found(),
            };
        }
        // The two names lie in one directory, so equal names are one place.
        // Names that differ are one place only as two spellings of one entry.
        if part.as_os_str() != *name && !same_entry(&named, &now) {
            return found();
        }
    }
    parts.next().and_then(|_| found())
}

/// Returns the names of `entry` below `checkout`, a canonical path. A
/// relative entry lies below it. An absolute one may name the checkout
/// through a link, so its names start after the first of its directories,
/// from the root down, that resolves to the checkout. Returns `None` when no
/// directory of an absolute entry does.
fn names_below<'a>(checkout: &Path, entry: &'a Path) -> Option<Vec<&'a OsStr>> {
    let below = if entry.is_absolute() {
        let root = entry
            .ancestors()
            .filter(|dir| canonical(dir) == checkout)
            .last()?;
        entry.strip_prefix(root).ok()?
    } else {
        entry
    };
    Some(
        below
            .components()
            .filter(|component| *component != Component::CurDir)
            .map(Component::as_os_str)
            .collect(),
    )
}

/// Reports whether `one` and `other` are the same entry of the disk, without
/// following a link at either.
pub(super) fn same_entry(one: &Path, other: &Path) -> bool {
    std::fs::symlink_metadata(one)
        .ok()
        .zip(std::fs::symlink_metadata(other).ok())
        .is_some_and(|(one, other)| one.dev() == other.dev() && one.ino() == other.ino())
}
