//! Which remotes of a repository keep its commits when a workspace goes.

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};

use crate::error::Error;
use crate::git::Reads;
use crate::store;

/// The most bytes of a `.git` file that mxv reads.
pub(in crate::git) const MOST_GIT_FILE: u64 = 64 * 1024;

/// A directory, by its device and inode, which are the same however a path
/// spells it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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

/// The schemes with which git reaches another machine by itself.
const ELSEWHERE: [&str; 8] = [
    "ssh", "git+ssh", "ssh+git", "git", "http", "https", "ftp", "ftps",
];

/// Where an address points.
enum Points {
    /// To another machine.
    Elsewhere,
    /// To a folder of this one.
    To(PathBuf),
    /// To a place that only a program which git starts knows.
    Unknown,
}

/// Returns where `address`, the address of a remote, points, as git reads it.
fn points(address: &str) -> Points {
    if let Some(path) = address.strip_prefix("file://") {
        // Git reads the path on this machine, whatever host stands before it.
        let path = path.find('/').and_then(|at| path.get(at..));
        return Points::To(decoded(path.unwrap_or_default()));
    }
    if let Some((scheme, _)) = address.split_once("://")
        && !scheme.contains(['/', ':'])
    {
        return if ELSEWHERE.contains(&scheme) {
            Points::Elsewhere
        } else {
            Points::Unknown
        };
    }
    let helper = address.split_once("::");
    let named = |name: &str| !name.is_empty() && !name.contains(['/', ':', '[', '@']);
    if helper.is_some_and(|(name, _)| named(name)) {
        return Points::Unknown;
    }
    // As in `git@example.com:library.git`.
    let colon = address.find(':');
    if colon.is_some_and(|colon| address.find('/').is_none_or(|at| colon < at)) {
        return Points::Elsewhere;
    }
    Points::To(PathBuf::from(address))
}

/// Whether what a remote's address names keeps what is pushed to it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Keeps {
    /// It stays when the workspace is deleted.
    Yes,
    /// It goes with the workspace, or mxv cannot tell.
    No,
    /// It is one word that names nothing, such as `no_push`.
    Nothing,
}

/// Returns whether `address`, the address of a remote of the repository in
/// `folder`, keeps what it holds when `workspace` is deleted. Another machine
/// keeps it. A folder of this one keeps it only outside the workspace. mxv knows
/// no place for the address of a program that git starts.
fn keeps(address: &str, folder: &Path, workspace: &Place) -> Keeps {
    let path = match points(address) {
        Points::Elsewhere => return Keeps::Yes,
        Points::Unknown => return Keeps::No,
        Points::To(path) => path,
    };
    if path.as_os_str().is_empty() {
        return Keeps::No;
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
        // A path with a slash can name a folder that is gone, or one that git
        // finds from another folder than this one.
        return if address.contains('/') {
            Keeps::No
        } else {
            Keeps::Nothing
        };
    }
    let outside = places.iter().all(|place| {
        let real = resolved(place);
        let named = store::read_regular(&real, MOST_GIT_FILE)
            .and_then(|bytes| String::from_utf8(bytes).ok())
            .and_then(|text| Some(text.strip_prefix("gitdir:")?.trim().to_owned()));
        let named = named.map(|named| {
            let beside = real.parent().unwrap_or(&real);
            resolved(&beside.join(named))
        });
        !workspace.holds(&real) && named.is_none_or(|named| !workspace.holds(&named))
    });
    if outside { Keeps::Yes } else { Keeps::No }
}

/// Returns the name of each remote of the repository of `reads`, whose files are
/// in `folder`, that keeps the commits which it holds when `workspace` is
/// deleted: a push and a fetch both go to a place outside it. A push address that
/// is one word and names nothing takes no push, so the fetch address decides. Any
/// other relative address must name something that exists, because it can mean
/// another folder than mxv takes it for. `origin` comes first.
pub(super) fn lasting_remotes(
    reads: Reads<'_>,
    folder: &Path,
    workspace: &Place,
) -> Result<Vec<String>, Error> {
    let listed = reads.run_ok(&["remote", "--verbose"], "remote")?;
    let mut remotes: BTreeMap<&str, bool> = BTreeMap::new();
    for line in listed.lines() {
        let Some((name, rest)) = line.split_once('\t') else {
            continue;
        };
        // A partial clone prints its filter after the direction.
        let fetched = rest.rfind(" (fetch)");
        let end = fetched.or_else(|| rest.rfind(" (push)"));
        let address = end.and_then(|end| rest.get(..end)).unwrap_or_default();
        // git reads such a name as a pattern of other names.
        let plain = !name.contains(['*', '?', '[', '\\']);
        let stays = plain
            && match keeps(address, folder, workspace) {
                Keeps::Yes => true,
                Keeps::No => false,
                Keeps::Nothing => fetched.is_none(),
            };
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

    use super::{Keeps, Place, keeps};

    #[test]
    fn another_machine_and_a_folder_outside_the_workspace_keep_what_is_pushed() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        for folder in ["workspace/app/library", "workspace/a b.git", "outside.git"] {
            std::fs::create_dir_all(root.join(folder)).unwrap();
        }
        let workspace = Place::of(&root.join("workspace")).unwrap();
        let library = root.join("workspace/app/library");
        let kept = |address: &str| keeps(address, Path::new(&library), &workspace);
        let shown = root.display();
        for address in [
            "git@example.com:o/library.git",
            "ssh://git@example.com/o/library.git",
            "https://example.com/o/library.git",
            &format!("{shown}/outside.git"),
            &format!("{shown}/outside"),
            &format!("{shown}/unmounted/library.git"),
            &format!("file://{shown}/outside.git"),
            &format!("file://localhost{shown}/outside.git"),
            "../../../outside.git",
            "[::1]:o/library.git",
        ] {
            assert_eq!(kept(address), Keeps::Yes, "{address}");
        }
        for address in [
            "",
            "ext::sh -c true",
            "../../../unknown.git",
            "./no_push",
            "gcrypt::rsync://example.com/library",
            "vault://example.com/library",
            "../../a b",
            "../../a b.git",
            &format!("{shown}/workspace/a b.git"),
            &format!("{shown}/workspace/unknown.git"),
            &format!("file://{shown}/workspace/a%20b.git"),
            &format!("file://localhost{shown}/workspace/a%20b.git"),
        ] {
            assert_eq!(kept(address), Keeps::No, "{address}");
        }
        assert_eq!(kept("no_push"), Keeps::Nothing);
    }
}
