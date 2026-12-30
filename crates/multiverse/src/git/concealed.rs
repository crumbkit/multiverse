//! What `git status` does not show about a checkout, and the size of the
//! files of its uncommitted work. `mxv archive` and `mxv remove` delete the
//! checkout, so they read what git does not show first.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use super::{
    CHECKOUT_DEADLINE, Git, LOCAL_DEADLINE, MOST_LISTING_BYTES, lines, module_dirs, run,
    run_keeping, run_ok, trimmed,
};
use crate::backend::{Backend, Concealed, LargeFile, SubmoduleWork};
use crate::error::Error;
use crate::host::Host;
use crate::overlap::{both, each};

mod clone_state;
mod index;
mod rewritten;
mod submodules;
mod unchanged;

pub(super) use clone_state::{CLONE_OPTIONS, local_names, worktree_names};
pub(super) use index::nested;
use index::{GITLINK, index};
pub(super) use rewritten::rewritten;
use submodules::read_checkout;

/// Returns the absolute path of the git directory of the checkout at `dir`,
/// which holds the state of a paused operation and the submodules' git
/// directories.
fn git_dir(dir: &Path) -> Result<PathBuf, Error> {
    let printed = run_ok(
        dir,
        ["rev-parse", "--absolute-git-dir"],
        "rev-parse",
        LOCAL_DEADLINE,
    )?;
    Ok(PathBuf::from(trimmed(&printed)))
}

/// Returns the stashes and commits of each git directory below `top`, the
/// git directory of a checkout, that `read` does not name. Git keeps a
/// submodule's git directory after `git submodule deinit` takes its files.
fn orphaned(
    top: &Path,
    read: &BTreeSet<PathBuf>,
    host: &Host,
) -> Result<Vec<SubmoduleWork>, Error> {
    let modules = top.join("modules");
    let mut found = Vec::new();
    for dir in module_dirs(&modules)? {
        if read.contains(&dir) {
            continue;
        }
        let work = SubmoduleWork {
            path: dir
                .strip_prefix(&modules)
                .unwrap_or(&dir)
                .to_string_lossy()
                .into_owned(),
            stashes: Git.stashes(&dir)?,
            commits: Git.unpushed_commits(&dir, host)?,
            ..SubmoduleWork::default()
        };
        if !work.stashes.is_empty() || !work.commits.is_empty() {
            found.push(work);
        }
    }
    Ok(found)
}

/// Returns each commit in the git directory `dir` that only a reference
/// outside the branches, tags, notes and remote branches keeps, each with
/// that reference, leaving out what `HEAD` reaches, which the pin keeps. A
/// stash has its own report, and mxv's own references copy what `origin`
/// holds. `refs/prefetch` holds git's copies of remote branches.
fn kept_by_other_references(dir: &Path, host: &Host) -> Result<Vec<String>, Error> {
    let own = format!("--exclude={}*", host.ref_namespace());
    let origin = super::origin_refs(host);
    let listed = run_ok(
        dir,
        [
            "log",
            "--no-show-signature",
            "--source",
            "--format=%H (%S)",
            "--exclude=refs/heads/*",
            "--exclude=refs/tags/*",
            "--exclude=refs/notes/*",
            "--exclude=refs/remotes/*",
            "--exclude=refs/prefetch/*",
            &own,
            "--exclude=refs/stash",
            "--all",
            "--not",
            "HEAD",
            "--branches",
            "--tags",
            "--glob=refs/notes/*",
            "--remotes=origin",
            &origin,
            "--",
        ],
        "log",
        LOCAL_DEADLINE,
    )?;
    Ok(lines(&listed))
}

/// Returns what `git status` does not show about the checkout at
/// `checkout`.
pub(super) fn concealed(checkout: &Path, host: &Host) -> Result<Concealed, Error> {
    let top = git_dir(checkout)?;
    let modules = module_dirs(&top.join("modules"))?;
    // The reads that overlap write nothing.
    let ((found, referenced), nested) = both(
        || {
            both(
                || read_checkout(checkout, &top, "", 0, host),
                // The checkout's own other references are read by `orphans`,
                // whose commits the archive keeps, and a worktree's stay in
                // its repository. A submodule's commits live in its own git
                // directory, which the archive deletes with the checkout and
                // cannot pin.
                || each(&modules, |_, dir| kept_by_other_references(dir, host)),
            )
        },
        || nested(checkout),
    );
    let found = found?;
    Ok(Concealed {
        module_referenced: referenced?.into_iter().flatten().collect(),
        nested: nested?,
        hidden: found.hidden,
        orphaned: orphaned(&top, &found.dirs, host)?,
        submodules: found.submodules,
        unlisted: found.unlisted,
        paused: found.paused,
    })
}

/// Returns the configuration that gives a commit in the checkout at
/// `checkout` an identity: nothing when git has one, or else `host`'s
/// [`Host::wip_author`], such as `mxv <mxv@localhost.invalid>`, as on a
/// machine or in a CI runner where nobody set `user.name`.
pub(super) fn identity(checkout: &Path, host: &Host) -> Result<Vec<String>, Error> {
    for variable in ["GIT_AUTHOR_IDENT", "GIT_COMMITTER_IDENT"] {
        if !run(checkout, ["var", variable], "var", LOCAL_DEADLINE)?
            .status
            .success()
        {
            let (name, email) = host.wip_author();
            return Ok(vec![
                "-c".to_owned(),
                format!("user.name={name}"),
                "-c".to_owned(),
                format!("user.email={email}"),
            ]);
        }
    }
    Ok(Vec::new())
}

/// Returns each path that `args`, a listing of `git ls-files` or `git diff`
/// with `-z`, prints in the checkout at `checkout`.
fn listed_paths(checkout: &Path, args: &[&str]) -> Result<Vec<String>, Error> {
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

/// Returns each file of the uncommitted work of the checkout at
/// `checkout` that is larger than `most` bytes: a changed or staged
/// tracked file, or an untracked file that no ignore rule matches. A file
/// that is gone holds nothing to keep, and a nested repository has its own
/// report.
pub(super) fn large_files(checkout: &Path, most: u64) -> Result<Vec<LargeFile>, Error> {
    let mut found = Vec::new();
    for (path, untracked) in uncommitted_paths(checkout)? {
        let file = checkout.join(&path);
        let metadata = match fs::symlink_metadata(&file) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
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

/// Returns each changed, staged or untracked path of the checkout at
/// `checkout` that git does not ignore, in path order, with whether it is
/// untracked. A path can be gone from the disk. A repository inside the
/// checkout is left out.
fn uncommitted_paths(checkout: &Path) -> Result<Vec<(String, bool)>, Error> {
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

/// Returns the path of each submodule that the index of the checkout at
/// `checkout` names.
pub(super) fn submodule_paths(checkout: &Path) -> Result<Vec<String>, Error> {
    Ok(index(checkout)?
        .into_iter()
        .filter(|entry| entry.mode == GITLINK)
        .map(|entry| entry.path)
        .collect())
}
