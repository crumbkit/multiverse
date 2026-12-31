//! The folders of a checkout that can hold a repository which `git status` does
//! not show, and the submodules whose names mxv cannot use.

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use super::index::{GITLINK, IndexEntry};
use super::submodules::Initialised;
use crate::backend::Unread;
use crate::disk::on_disk;

/// Reports whether something is at one of the places that `path`, a path of the
/// index of the checkout at `checkout`, can stand for, with `below` after it.
fn exists(checkout: &Path, path: &str, below: &str) -> bool {
    let places = on_disk(checkout, path);
    places
        .iter()
        .any(|place| fs::symlink_metadata(checkout.join(place).join(below)).is_ok())
}

/// Reports whether `entry`, a submodule of the checkout at `checkout`, has a name
/// that is not UTF-8 and a folder that holds a repository. A name reaches mxv
/// with U+FFFD in place of each byte that is not UTF-8, so mxv cannot run git in
/// the folder.
fn is_odd(checkout: &Path, entry: &IndexEntry) -> bool {
    entry.path.contains(char::REPLACEMENT_CHARACTER)
        && fs::symlink_metadata(checkout.join(&entry.path)).is_err()
        && exists(checkout, &entry.path, ".git")
}

/// Returns each folder of the checkout at `checkout`, whose index holds
/// `entries`, that can hold a repository which `git status` does not show, below
/// the top checkout, where the checkout is at `prefix`. Git says nothing about a
/// `.git` in a folder whose files it tracks, and nothing about what is in the
/// folder of a submodule that is not one of `submodules`, the initialised ones.
pub(super) fn unseen_folders(
    checkout: &Path,
    entries: &[IndexEntry],
    submodules: &[Initialised<'_>],
    prefix: &str,
) -> Vec<String> {
    let mut folders = BTreeSet::new();
    let mut found = Vec::new();
    for entry in entries {
        // git sorts its index, so the files of a folder mostly follow each other.
        let mut path = entry.path.as_str();
        while let Some((folder, _)) = path.rsplit_once('/') {
            if !folders.insert(folder) {
                break;
            }
            path = folder;
        }
        let entered = || submodules.iter().any(|one| one.path == entry.path);
        if entry.mode == GITLINK
            && !entered()
            && !is_odd(checkout, entry)
            && exists(checkout, &entry.path, "")
        {
            found.push(format!("{prefix}{}/", entry.path));
        }
    }
    let repositories = folders
        .into_iter()
        .filter(|folder| exists(checkout, folder, ".git"));
    found.extend(repositories.map(|folder| format!("{prefix}{folder}/")));
    found
}

/// Returns each submodule in `entries`, the index of the checkout at `checkout`,
/// that [`is_odd`]. `prefix` is the checkout's path below the top checkout.
pub(super) fn odd_names(checkout: &Path, entries: &[IndexEntry], prefix: &str) -> Vec<Unread> {
    let mut found: Vec<Unread> = entries
        .iter()
        .filter(|entry| entry.mode == GITLINK)
        .filter(|entry| is_odd(checkout, entry))
        .map(|entry| Unread::SubmoduleName(format!("{prefix}{}", entry.path)))
        .collect();
    // A conflict gives one submodule several entries.
    found.dedup();
    found
}
