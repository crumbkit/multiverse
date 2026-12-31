//! Compares git's index and its listings with the files on disk.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::os::unix::fs::FileTypeExt as _;
use std::path::Path;

use super::known::Initialised;
use crate::backend::Hidden;
use crate::error::Error;
use crate::git::{
    CHECKOUT_DEADLINE, LOCAL_DEADLINE, MOST_LISTING_BYTES, Place, run, run_fed, run_keeping,
    run_ok, trimmed,
};
use crate::overlap::both;
use crate::store;

/// The file mode that git gives a gitlink, an entry that names a commit of
/// a submodule.
pub(super) const GITLINK: &str = "160000";

/// The file mode that git gives a symbolic link.
const SYMLINK: &str = "120000";

/// One entry of git's index.
pub(super) struct IndexEntry {
    /// The status letter that `git ls-files -v` prints.
    tag: String,
    /// The file mode.
    pub(super) mode: String,
    /// The object that the index holds.
    object: String,
    /// The path.
    pub(super) path: String,
}

impl IndexEntry {
    /// Reports whether `git status` does not compare the file with the
    /// index: skip-worktree has the tag `S`, and assume-unchanged has a
    /// lowercase tag.
    pub(super) fn is_hidden(&self) -> bool {
        self.tag == "S" || self.tag.chars().all(|letter| letter.is_ascii_lowercase())
    }
}

/// Returns each entry of the index of the checkout of `at`.
pub(super) fn index<'a>(at: impl Into<Place<'a>>) -> Result<Vec<IndexEntry>, Error> {
    let at = at.into();
    let listed = run_keeping(
        at,
        ["ls-files", "-z", "-v", "-s"],
        "ls-files",
        CHECKOUT_DEADLINE,
        MOST_LISTING_BYTES,
    )?
    .ok("ls-files", at.dir())?;
    Ok(listed
        .split('\0')
        .filter_map(|entry| {
            let (fields, path) = entry.split_once('\t')?;
            let mut fields = fields.split(' ');
            Some(IndexEntry {
                tag: fields.next()?.to_owned(),
                mode: fields.next()?.to_owned(),
                object: fields.next()?.to_owned(),
                path: path.to_owned(),
            })
        })
        .collect())
}

/// Returns each repository inside the checkout at `checkout` that git does
/// not track. `git ls-files` ends the name of such a directory with `/`,
/// and lists every other untracked path as a file.
pub(in crate::git) fn nested(checkout: &Path) -> Result<Vec<String>, Error> {
    let listed = run_keeping(
        checkout,
        ["ls-files", "-z", "-o", "--exclude-standard"],
        "ls-files",
        CHECKOUT_DEADLINE,
        MOST_LISTING_BYTES,
    )?
    .ok("ls-files", checkout)?;
    Ok(listed
        .split('\0')
        .filter(|path| path.ends_with('/'))
        .map(str::to_owned)
        .collect())
}

/// Reports whether the file at `path` in the checkout, which `entry`
/// describes, holds what the index holds.
fn matches_index(at: Place<'_>, entry: &IndexEntry) -> Result<bool, Error> {
    if entry.mode == SYMLINK {
        let target = run_ok(
            at,
            ["cat-file", "blob", entry.object.as_str()],
            "cat-file",
            LOCAL_DEADLINE,
        )?;
        return Ok(fs::read_link(at.dir().join(&entry.path))
            .is_ok_and(|found| found.as_os_str() == OsStr::new(&target)));
    }
    let named = format!("--path={}", entry.path);
    let written = run(
        at,
        ["hash-object", named.as_str(), "--", entry.path.as_str()],
        "hash-object",
        CHECKOUT_DEADLINE,
    )?;
    Ok(written.status.success() && trimmed(&written.stdout) == entry.object)
}

/// Reports whether `error`, from reading a path, says that nothing is there: a
/// part of the path is absent, or is a file where the path needs a directory.
pub(super) fn is_absent(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
    )
}

/// Reports whether the submodule of `at` has another commit checked out
/// than `entry` holds.
fn moved(at: Place<'_>, entry: &IndexEntry) -> Result<bool, Error> {
    let head = ["rev-parse", "--verify", "--quiet", "HEAD"];
    let head = run(at, head, "rev-parse", LOCAL_DEADLINE)?;
    Ok(!head.status.success() || trimmed(&head.stdout) != entry.object)
}

/// Returns each path among `entries`, the index of the checkout of
/// `at`, that the index hides from `git status` and that differs from
/// the index: a file, or one of `submodules`, those that the walk enters, by
/// its commit. `prefix` is the checkout's path below the top checkout.
///
/// A path that is absent from the disk, as in a sparse checkout, holds no
/// work. A path of another kind than the index holds, such as a link in place
/// of a file, differs, and nothing reads it. So does a name that is not UTF-8,
/// which holds U+FFFD here, so mxv cannot find it on the disk.
pub(super) fn hidden(
    at: Place<'_>,
    entries: &[IndexEntry],
    submodules: &[Initialised<'_>],
    prefix: &str,
) -> Result<Vec<Hidden>, Error> {
    let mut present = Vec::new();
    let mut different = Vec::new();
    for entry in entries.iter().filter(|entry| entry.is_hidden()) {
        if entry.mode == GITLINK {
            let submodule = submodules.iter().find(|one| one.path == entry.path);
            if let Some(submodule) = submodule
                && moved(submodule.place(), entry)?
            {
                different.push(entry);
            }
            continue;
        }
        let path = at.dir().join(&entry.path);
        match fs::symlink_metadata(&path) {
            Ok(metadata) if entry.mode == SYMLINK && metadata.is_symlink() => present.push(entry),
            Ok(metadata) if entry.mode != SYMLINK && metadata.is_file() => present.push(entry),
            Ok(_) => different.push(entry),
            Err(error) if is_absent(&error) => {
                if entry.path.contains(char::REPLACEMENT_CHARACTER) {
                    different.push(entry);
                }
            }
            Err(source) => return Err(Error::Inaccessible { path, source }),
        }
    }
    let together = match_index_together(at, &present)?;
    for entry in present {
        let unchanged = match together.get(entry.path.as_str()) {
            Some(unchanged) => *unchanged,
            None => matches_index(at, entry)?,
        };
        if !unchanged {
            different.push(entry);
        }
    }
    Ok(different
        .into_iter()
        .map(|entry| Hidden {
            at: prefix.to_owned(),
            path: entry.path.clone(),
            skip_worktree: entry.tag == "S",
            submodule: entry.mode == GITLINK,
        })
        .collect())
}

/// Returns, by path, whether each file among `present` holds what the index of
/// the checkout of `at` holds, as [`matches_index`] reports it. One git
/// process reads all of them, so many marked files cost no process each.
///
/// A path that this leaves out needs [`matches_index`]: a symbolic link, a name
/// that a line of git's input cannot hold as it is, and every file when git
/// could not read one of them.
fn match_index_together<'a>(
    at: Place<'_>,
    present: &[&'a IndexEntry],
) -> Result<HashMap<&'a str, bool>, Error> {
    let plain: Vec<&IndexEntry> = present
        .iter()
        .copied()
        .filter(|entry| {
            entry.mode != SYMLINK
                && !entry.path.contains(['\n', '\r'])
                && !entry.path.starts_with('"')
        })
        .collect();
    if plain.len() < 2 {
        return Ok(HashMap::new());
    }
    let mut input = String::new();
    for entry in &plain {
        input.push_str(&entry.path);
        input.push('\n');
    }
    let written = run_fed(
        at,
        ["hash-object", "--stdin-paths"],
        &[],
        Some(input.into_bytes()),
        "hash-object",
        CHECKOUT_DEADLINE,
        MOST_LISTING_BYTES,
    )?;
    let objects: Vec<&str> = written.stdout.lines().collect();
    if !written.status.success() || objects.len() != plain.len() {
        return Ok(HashMap::new());
    }
    Ok(plain
        .into_iter()
        .zip(objects)
        .map(|(entry, object)| (entry.path.as_str(), entry.object == object))
        .collect())
}

/// Returns each name that git accounts for below the checkout of `at`,
/// whose index holds `entries`: tracked files, untracked files and ignored
/// paths. A directory that git reports as a whole, an ignored one or a
/// nested repository, ends with `/`.
///
/// Git runs with `core.precomposeunicode` off, so on macOS it prints a
/// name as the disk holds it. Each name is folded with
/// [`listing_key`].
pub(super) fn accounted(at: Place<'_>, entries: &[IndexEntry]) -> Result<HashSet<String>, Error> {
    const RAW_NAMES: &str = "core.precomposeunicode=false";
    let listing = |args: &[&str], operation, deadline| {
        let raw = ["-c", RAW_NAMES].iter().chain(args);
        run_keeping(at, raw, operation, deadline, MOST_LISTING_BYTES)?.ok(operation, at.dir())
    };
    let (untracked, status) = both(
        || {
            listing(
                &["ls-files", "-z", "-o", "--exclude-standard"],
                "ls-files",
                CHECKOUT_DEADLINE,
            )
        },
        || {
            listing(
                &[
                    "--no-optional-locks",
                    "status",
                    "--porcelain=v1",
                    "--untracked-files=normal",
                    "--ignored=matching",
                    // Only the ignored paths of this checkout count here.
                    "--ignore-submodules=all",
                    "-z",
                ],
                "status",
                LOCAL_DEADLINE,
            )
        },
    );
    let (untracked, status) = (untracked?, status?);
    let tracked = entries
        .iter()
        .filter(|entry| entry.mode != GITLINK)
        .map(|entry| entry.path.as_str());
    Ok(tracked
        .chain(untracked.split('\0'))
        .chain(
            status
                .split('\0')
                .filter_map(|entry| entry.strip_prefix("!! ")),
        )
        .map(listing_key)
        .collect())
}

/// Returns the form of `path` that the comparison of the disk with git's
/// listings uses. Letters are folded to lowercase because a case-insensitive
/// file system can hold a tracked file under another case than the index,
/// and git counts that as the same file. The folding stops at ASCII, and
/// a file that differs from a listed one only in case would count as
/// listed. Nothing is tracked below a submodule directory that is not
/// initialised, so that file cannot be one this comparison exists to find.
fn listing_key(path: &str) -> String {
    path.to_ascii_lowercase()
}

/// Adds to `found` each file below `dir` that is not in `listed`. A
/// directory in `listed`, or a path of `left`, is left alone, because
/// git reported it as a whole or another reading covers it. An empty
/// directory, a socket and a named pipe hold no work and are not reported.
/// `root` is the checkout.
pub(super) fn walk(
    root: &Path,
    dir: &Path,
    listed: &HashSet<String>,
    left: &BTreeSet<String>,
    found: &mut Vec<String>,
) -> Result<(), Error> {
    let unreadable = |source| Error::Inaccessible {
        path: dir.to_path_buf(),
        source,
    };
    for entry in store::read_dir(dir).map_err(unreadable)? {
        let entry = entry.map_err(unreadable)?;
        let path = entry.path();
        let Some(relative) = store::relative_entry(root, &path) else {
            continue;
        };
        let key = listing_key(&relative);
        let kind = entry.file_type().map_err(unreadable)?;
        if kind.is_dir() {
            if !listed.contains(&format!("{key}/")) && !left.contains(&relative) {
                walk(root, &path, listed, left, found)?;
            }
        } else if !listed.contains(&key)
            && !left.contains(&relative)
            && !kind.is_socket()
            && !kind.is_fifo()
        {
            found.push(relative);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{IndexEntry, hidden};

    #[test]
    fn a_marked_name_that_is_not_utf_8_never_counts_as_absent() {
        let dir = tempfile::tempdir().unwrap();
        // A name reaches mxv with U+FFFD in place of each byte that is not
        // UTF-8, so no path on the disk has it.
        let entry = |path: &str| IndexEntry {
            tag: "S".to_owned(),
            mode: "100644".to_owned(),
            object: "e69de29bb2d1d6434b8b29ae775ad8c2e48c5391".to_owned(),
            path: path.to_owned(),
        };
        let entries = [entry("caf\u{fffd}.txt"), entry("absent.txt")];
        let found = hidden(dir.path().into(), &entries, &[], "").unwrap();
        let paths: Vec<&str> = found.iter().map(|one| one.path.as_str()).collect();
        assert_eq!(paths, ["caf\u{fffd}.txt"]);
    }
}
