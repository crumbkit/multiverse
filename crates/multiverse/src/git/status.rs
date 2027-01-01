//! Checkout status, paused git operations, nested repositories, submodule
//! paths, large uncommitted files, and commit identity helpers.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::backend::{Changes, LargeFile, Operation};
use crate::error::Error;
use crate::git::{
    CHECKOUT_DEADLINE, LOCAL_DEADLINE, MOST_LISTING_BYTES, Place, run, run_keeping, run_ok, trimmed,
};

/// The file mode that git gives a gitlink, an entry that names a commit of
/// a submodule.
pub(super) const GITLINK: &str = "160000";

/// The operation that each file or directory of a git directory says stands
/// paused. A cherry-pick or a revert of one commit writes its own file beside
/// `sequencer`, so the sequence counts only without one.
const PAUSED: [(&str, Operation); 7] = [
    ("rebase-merge", Operation::Rebase),
    ("rebase-apply", Operation::Rebase),
    ("MERGE_HEAD", Operation::Merge),
    ("CHERRY_PICK_HEAD", Operation::CherryPick),
    ("REVERT_HEAD", Operation::Revert),
    ("sequencer", Operation::Sequence),
    ("BISECT_LOG", Operation::Bisect),
];

/// Returns `path`, which exists, without symbolic links.
pub(super) fn canonical(path: &Path) -> Result<PathBuf, Error> {
    path.canonicalize().map_err(|source| Error::Inaccessible {
        path: path.to_path_buf(),
        source,
    })
}

/// Returns the absolute path of the git directory of the checkout of `at`,
/// without symbolic links.
pub(super) fn git_dir<'a>(at: impl Into<Place<'a>>) -> Result<PathBuf, Error> {
    let printed = run_ok(
        at,
        ["rev-parse", "--absolute-git-dir"],
        "rev-parse",
        LOCAL_DEADLINE,
    )?;
    canonical(Path::new(&trimmed(&printed)))
}

/// Returns the git directory of the checkout of `at`.
pub(super) fn own_git_dir(at: Place<'_>) -> Result<PathBuf, Error> {
    match at.git_dir() {
        Some(dir) => Ok(dir.to_path_buf()),
        None => git_dir(at),
    }
}

/// Returns the changes of the checkout of `at` from `git status --porcelain`.
/// Compares submodules by commit without entering submodule git directories.
pub(in crate::git) fn changes<'a>(at: impl Into<Place<'a>>) -> Result<Changes, Error> {
    own_changes(at, "--ignore-submodules=dirty")
}

/// Returns the changes that `git status` prints for the checkout of `at`, with
/// `submodules`, the option that says which changes of a submodule count.
pub(in crate::git) fn own_changes<'a>(
    at: impl Into<Place<'a>>,
    submodules: &str,
) -> Result<Changes, Error> {
    let at = at.into();
    // `--ignored=matching` names each path that an ignore rule
    // matches, and names a matched directory once, such as
    // `web/node_modules/`, so a large build directory costs one line
    // and keeps the name that marks it disposable.
    let status = run_keeping(
        at,
        [
            // A status refreshes the index when it can, which would
            // count as a change of the checkout. `--no-optional-locks`
            // keeps it from writing anything.
            "--no-optional-locks",
            "status",
            "--porcelain=v1",
            "--untracked-files=normal",
            "--ignored=matching",
            // The caller's choice counts whatever the configuration says.
            submodules,
            // `-z` ends each entry with NUL and never quotes a path,
            // so a path with a space or a non-ASCII character keeps
            // its name.
            "-z",
        ],
        "status",
        LOCAL_DEADLINE,
        MOST_LISTING_BYTES,
    )?
    .ok("status", at.dir())?;
    let mut changes = Changes::default();
    let mut entries = status.split('\0').filter(|entry| !entry.is_empty());
    while let Some(entry) = entries.next() {
        if let Some(path) = entry.strip_prefix("!! ") {
            changes.ignored.push(path.to_owned());
            continue;
        }
        // A rename or a copy names its source in the next entry.
        if entry.starts_with(['R', 'C']) {
            entries.next();
        }
        changes.changed.push(entry.to_owned());
    }
    Ok(changes)
}

/// Returns the git operations that stand paused in the checkout at `checkout`,
/// each once.
pub(in crate::git) fn paused_operations(checkout: &Path) -> Result<Vec<Operation>, Error> {
    let dir = git_dir(checkout)?;
    let mut found: Vec<Operation> = Vec::new();
    for (marker, operation) in PAUSED {
        if fs::symlink_metadata(dir.join(marker)).is_ok() && !found.contains(&operation) {
            found.push(operation);
        }
    }
    let single = found.contains(&Operation::CherryPick) || found.contains(&Operation::Revert);
    if single {
        found.retain(|operation| *operation != Operation::Sequence);
    }
    Ok(found)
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

/// Returns the path of each submodule that the index of the checkout of `at`
/// names.
pub(in crate::git) fn submodule_paths<'a>(at: impl Into<Place<'a>>) -> Result<Vec<String>, Error> {
    let at = at.into();
    let listed = run_keeping(
        at,
        ["ls-files", "-z", "-s"],
        "ls-files",
        CHECKOUT_DEADLINE,
        MOST_LISTING_BYTES,
    )?
    .ok("ls-files", at.dir())?;
    let mut paths = Vec::new();
    for entry in listed.split('\0') {
        let Some((fields, path)) = entry.split_once('\t') else {
            continue;
        };
        if fields.split(' ').next() == Some(GITLINK) {
            paths.push(path.to_owned());
        }
    }
    Ok(paths)
}

/// Returns the configuration that gives a commit in the checkout at
/// `checkout` an identity: nothing when git has one, or else
/// `mxv <mxv@localhost.invalid>`, as on a machine or in a CI runner where
/// nobody set `user.name`.
pub(in crate::git) fn identity(checkout: &Path) -> Result<Vec<String>, Error> {
    for variable in ["GIT_AUTHOR_IDENT", "GIT_COMMITTER_IDENT"] {
        if !run(checkout, ["var", variable], "var", LOCAL_DEADLINE)?
            .status
            .success()
        {
            return Ok(vec![
                "-c".to_owned(),
                "user.name=mxv".to_owned(),
                "-c".to_owned(),
                "user.email=mxv@localhost.invalid".to_owned(),
            ]);
        }
    }
    Ok(Vec::new())
}

/// Returns each path that `args`, a listing of `git ls-files` or `git diff`
/// with `-z`, prints in the checkout at `checkout`.
pub(super) fn listed_paths(checkout: &Path, args: &[&str]) -> Result<Vec<String>, Error> {
    let listed = run_keeping(
        checkout,
        args,
        "ls-files",
        CHECKOUT_DEADLINE,
        MOST_LISTING_BYTES,
    )?
    .ok("ls-files", checkout)?;
    Ok(listed
        .split('\0')
        .filter(|path| !path.is_empty())
        .map(str::to_owned)
        .collect())
}

/// Returns each changed, staged or untracked path of the checkout at
/// `checkout` that git does not ignore, in path order, with whether it is
/// untracked. A path can be gone from the disk. A repository inside the
/// checkout is left out.
pub(super) fn uncommitted_paths(checkout: &Path) -> Result<Vec<(String, bool)>, Error> {
    let mut paths: BTreeMap<String, bool> = BTreeMap::new();
    for path in listed_paths(checkout, &["ls-files", "-z", "--modified"])? {
        paths.insert(path, false);
    }
    for path in listed_paths(
        checkout,
        &[
            "diff",
            "--cached",
            "--name-only",
            "--no-renames",
            "-z",
            "HEAD",
            "--",
        ],
    )? {
        paths.insert(path, false);
    }
    for path in listed_paths(
        checkout,
        &["ls-files", "-z", "--others", "--exclude-standard"],
    )? {
        paths.entry(path).or_insert(true);
    }
    paths.retain(|path, _| !path.ends_with('/'));
    Ok(paths.into_iter().collect())
}

/// Returns each file of the uncommitted work of the checkout at `checkout`
/// that is larger than `most` bytes: a changed or staged tracked file, or an
/// untracked file that no ignore rule matches.
pub(in crate::git) fn large_files(checkout: &Path, most: u64) -> Result<Vec<LargeFile>, Error> {
    let mut found = Vec::new();
    for (path, untracked) in uncommitted_paths(checkout)? {
        let file = checkout.join(&path);
        let metadata = match fs::symlink_metadata(&file) {
            Ok(metadata) => metadata,
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                ) =>
            {
                continue;
            }
            Err(source) => return Err(Error::Inaccessible { path: file, source }),
        };
        if metadata.is_file() && metadata.len() > most {
            found.push(LargeFile {
                path,
                bytes: metadata.len(),
                untracked,
            });
        }
    }
    Ok(found)
}
