//! Which remotes of a repository keep its commits when a workspace goes.

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};

use crate::error::Error;
use crate::git::{LOCAL_DEADLINE, run_ok};
use crate::store;

/// The most bytes of a `.git` file that mxv reads.
const MOST_GIT_FILE: u64 = 64 * 1024;

/// A directory, by its device and inode, which are the same however a path
/// spells it.
pub(super) struct Place(u64, u64);

impl Place {
    /// Returns the directory at `path`.
    pub(super) fn of(path: &Path) -> Result<Self, Error> {
        let metadata = fs::metadata(path).map_err(|source| Error::Inaccessible {
            path: path.to_path_buf(),
            source,
        })?;
        Ok(Self(metadata.dev(), metadata.ino()))
    }

    /// Reports whether `path`, which holds no symbolic link, is the directory
    /// or lies in it.
    pub(super) fn holds(&self, path: &Path) -> bool {
        path.ancestors()
            .filter_map(|ancestor| fs::metadata(ancestor).ok())
            .any(|metadata| metadata.dev() == self.0 && metadata.ino() == self.1)
    }
}

/// Returns `path` without symbolic links, as far as it exists.
fn resolved(path: &Path) -> PathBuf {
    path.ancestors()
        .find_map(|ancestor| {
            let real = ancestor.canonicalize().ok()?;
            let rest = path.strip_prefix(ancestor).ok()?;
            Some(real.join(rest))
        })
        .unwrap_or_else(|| path.to_path_buf())
}

/// Returns `text` with each `%` and its two digits as the byte that they name.
fn decoded(text: &str) -> PathBuf {
    use std::os::unix::ffi::OsStringExt as _;
    let mut bytes = Vec::with_capacity(text.len());
    let mut rest = text.as_bytes();
    while let [first, after @ ..] = rest {
        let digits = after.get(..2).and_then(|two| std::str::from_utf8(two).ok());
        let byte = digits.and_then(|two| u8::from_str_radix(two, 16).ok());
        match byte {
            Some(byte) if *first == b'%' => {
                bytes.push(byte);
                rest = after.get(2..).unwrap_or_default();
            }
            _ => {
                bytes.push(*first);
                rest = after;
            }
        }
    }
    PathBuf::from(std::ffi::OsString::from_vec(bytes))
}

/// Reports whether what is pushed to `address`, the address of a remote of the
/// repository in `folder`, stays when `workspace` is deleted. Another machine
/// keeps it. A folder of this one keeps it only outside the workspace, and a
/// relative address must name something that exists, because it can mean
/// another folder than mxv takes it for. mxv knows no place for the address of
/// a program that git starts.
fn stays(address: &str, folder: &Path, workspace: &Place) -> bool {
    let path = if let Some(path) = address.strip_prefix("file:") {
        decoded(path)
    } else {
        let colon = address.find(':');
        let elsewhere = colon.is_some_and(|colon| address.find('/').is_none_or(|at| colon < at));
        if elsewhere {
            return !address.starts_with("ext::") && !address.starts_with("fd::");
        }
        PathBuf::from(address)
    };
    if path.as_os_str().is_empty() {
        return false;
    }
    let absolute = path.is_absolute();
    let path = folder.join(path);
    let suffixed = |suffix: &str| {
        let mut name = path.clone().into_os_string();
        name.push(suffix);
        PathBuf::from(name)
    };
    // git looks for a repository at each of these.
    let places = ["", "/.git", ".git", ".git/.git"].map(suffixed);
    if !absolute && !places.iter().any(|place| place.exists()) {
        return false;
    }
    places.iter().all(|place| {
        let real = resolved(place);
        let named = store::read_regular(&real, MOST_GIT_FILE)
            .and_then(|bytes| String::from_utf8(bytes).ok())
            .and_then(|text| Some(text.strip_prefix("gitdir:")?.trim().to_owned()));
        let named = named.map(|named| {
            let beside = real.parent().unwrap_or(&real);
            resolved(&beside.join(named))
        });
        !workspace.holds(&real) && named.is_none_or(|named| !workspace.holds(&named))
    })
}

/// Returns the name of each remote of the repository with the git directory
/// `dir`, whose files are in `folder`, that keeps the commits which it holds
/// when `workspace` is deleted: a push and a fetch both go to a place outside
/// it. `origin` comes first.
pub(super) fn lasting_remotes(
    dir: &Path,
    folder: &Path,
    workspace: &Place,
) -> Result<Vec<String>, Error> {
    let listed = run_ok(dir, ["remote", "--verbose"], "remote", LOCAL_DEADLINE)?;
    let mut remotes: BTreeMap<&str, bool> = BTreeMap::new();
    for line in listed.lines() {
        let Some((name, rest)) = line.split_once('\t') else {
            continue;
        };
        // A partial clone prints its filter after the direction.
        let end = rest.rfind(" (fetch)").or_else(|| rest.rfind(" (push)"));
        let address = end.and_then(|end| rest.get(..end)).unwrap_or_default();
        // git reads such a name as a pattern of other names.
        let plain = !name.contains(['*', '?', '[', '\\']);
        let stays = plain && stays(address, folder, workspace);
        let every = remotes.entry(name).or_insert(true);
        *every = *every && stays;
    }
    let mut names: Vec<String> = remotes
        .into_iter()
        .filter(|(_, stays)| *stays)
        .map(|(name, _)| name.to_owned())
        .collect();
    names.sort_by_key(|name| name != "origin");
    Ok(names)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{Place, stays};

    #[test]
    fn another_machine_and_a_folder_outside_the_workspace_keep_what_is_pushed() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        for folder in ["workspace/app/library", "workspace/a b.git", "outside.git"] {
            std::fs::create_dir_all(root.join(folder)).unwrap();
        }
        let workspace = Place::of(&root.join("workspace")).unwrap();
        let library = root.join("workspace/app/library");
        let kept = |address: &str| stays(address, Path::new(&library), &workspace);
        let shown = root.display();
        for address in [
            "git@example.com:o/library.git",
            "ssh://git@example.com/o/library.git",
            "https://example.com/o/library.git",
            &format!("{shown}/outside.git"),
            &format!("{shown}/outside"),
            &format!("{shown}/unmounted/library.git"),
            &format!("file://{shown}/outside.git"),
            "../../../outside.git",
        ] {
            assert!(kept(address), "{address}");
        }
        for address in [
            "",
            "ext::sh -c true",
            "../../../unknown.git",
            "../../a b",
            "../../a b.git",
            &format!("{shown}/workspace/a b.git"),
            &format!("{shown}/workspace/unknown.git"),
            &format!("file://{shown}/workspace/a%20b.git"),
        ] {
            assert!(!kept(address), "{address}");
        }
    }
}
