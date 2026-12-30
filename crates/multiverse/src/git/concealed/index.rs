//! Compares git's index and its listings with the files on disk.

use std::collections::{BTreeSet, HashSet};
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::Path;

use crate::backend::Hidden;
use crate::error::Error;
use crate::git::{
    CHECKOUT_DEADLINE, LOCAL_DEADLINE, MOST_LISTING_BYTES, run, run_keeping, run_ok, trimmed,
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
    fn is_hidden(&self) -> bool {
        self.tag == "S" || self.tag.chars().all(|letter| letter.is_ascii_lowercase())
    }
}

/// Returns each entry of the index of the checkout at `checkout`.
pub(super) fn index(checkout: &Path) -> Result<Vec<IndexEntry>, Error> {
    let listed = run_keeping(
        checkout,
        ["ls-files", "-z", "-v", "-s"],
        "ls-files",
        CHECKOUT_DEADLINE,
        MOST_LISTING_BYTES,
    )?
    .ok("ls-files", checkout)?;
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
fn matches_index(checkout: &Path, entry: &IndexEntry) -> Result<bool, Error> {
    if entry.mode == SYMLINK {
        let target = run_ok(
            checkout,
            ["cat-file", "blob", entry.object.as_str()],
            "cat-file",
            LOCAL_DEADLINE,
        )?;
        return Ok(fs::read_link(checkout.join(&entry.path))
            .is_ok_and(|found| found.as_os_str() == OsStr::new(&target)));
    }
    let named = format!("--path={}", entry.path);
    let written = run(
        checkout,
        ["hash-object", named.as_str(), "--", entry.path.as_str()],
        "hash-object",
        CHECKOUT_DEADLINE,
    )?;
    Ok(written.status.success() && trimmed(&written.stdout) == entry.object)
}

/// Returns each path among `entries`, the index of the checkout at
/// `checkout`, that the index hides from `git status` and whose file differs
/// from the index. `at` is the checkout's path below the top checkout. A file
/// that is absent from the disk, as in a sparse checkout, holds no work.
pub(super) fn hidden(
    checkout: &Path,
    entries: &[IndexEntry],
    at: &str,
) -> Result<Vec<Hidden>, Error> {
    let mut found = Vec::new();
    for entry in entries.iter().filter(|entry| entry.is_hidden()) {
        if entry.mode == GITLINK {
            continue;
        }
        let path = checkout.join(&entry.path);
        match fs::symlink_metadata(&path) {
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(source) => return Err(Error::Inaccessible { path, source }),
        }
        if !matches_index(checkout, entry)? {
            found.push(Hidden {
                at: at.to_owned(),
                path: entry.path.clone(),
                skip_worktree: entry.tag == "S",
            });
        }
    }
    Ok(found)
}

/// Returns each name that git accounts for below the checkout at `checkout`,
/// whose index holds `entries`: tracked files, untracked files and ignored
/// paths. A directory that git reports as a whole, an ignored one or a
/// nested repository, ends with `/`.
///
/// Git runs with `core.precomposeunicode` off, so on macOS it prints a
/// name as the disk holds it. Each name is folded with
/// [`listing_key`].
pub(super) fn accounted(checkout: &Path, entries: &[IndexEntry]) -> Result<HashSet<String>, Error> {
    const RAW_NAMES: &str = "core.precomposeunicode=false";
    let listing = |args: &[&str], operation, deadline| {
        let raw = ["-c", RAW_NAMES].iter().chain(args);
        run_keeping(checkout, raw, operation, deadline, MOST_LISTING_BYTES)?.ok(operation, checkout)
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
/// directory in `listed`, or one of `submodules`, is left alone, because
/// git reported it as a whole or its own reading covers it. An empty
/// directory holds no work and is not reported. `root` is the checkout.
pub(super) fn walk(
    root: &Path,
    dir: &Path,
    listed: &HashSet<String>,
    submodules: &BTreeSet<String>,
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
        if entry.file_type().map_err(unreadable)?.is_dir() {
            if !listed.contains(&format!("{key}/")) && !submodules.contains(&relative) {
                walk(root, &path, listed, submodules, found)?;
            }
        } else if !listed.contains(&key) {
            found.push(relative);
        }
    }
    Ok(())
}
