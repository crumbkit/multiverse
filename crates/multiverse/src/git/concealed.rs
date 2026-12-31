//! What `git status` does not show about a checkout, and the size of the
//! files of its uncommitted work. `mxv archive` and `mxv remove` delete the
//! checkout, so they read what git does not show first.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use super::modules::git_dirs;
use super::unpushed::{stashes, unpushed_in};
use super::{
    CHECKOUT_DEADLINE, Git, LOCAL_DEADLINE, MOST_LISTING_BYTES, Place, module_dirs, run,
    run_keeping, run_ok, trimmed,
};
use crate::backend::{Backend, Concealed, Files, LargeFile, SubmoduleWork, Unread};
use crate::error::Error;
use crate::host::Host;
use crate::overlap::both;

mod addresses;
mod changes;
mod clone_state;
mod index;
mod inner;
mod known;
mod repositories;
mod rewritten;
mod submodules;
mod unchanged;
mod unseen;

pub(super) use addresses::MOST_GIT_FILE;
pub(super) use changes::{changes, own_changes};
pub(super) use clone_state::{CLONE_OPTIONS, linked_worktrees, local_names, worktree_names};
pub(super) use index::nested;
use index::{GITLINK, index, is_absent};
pub use inner::InnerRepository;
use repositories::common_dir;
pub(super) use repositories::untracked_repositories;
pub(super) use rewritten::rewritten;
use submodules::{Found, Reading, read_checkout, read_commits};

/// Returns the absolute path of the git directory of the checkout of `at`,
/// without symbolic links. It holds the state of a paused operation and the
/// submodules' git directories.
fn git_dir<'a>(at: impl Into<Place<'a>>) -> Result<PathBuf, Error> {
    let printed = run_ok(
        at,
        ["rev-parse", "--absolute-git-dir"],
        "rev-parse",
        LOCAL_DEADLINE,
    )?;
    canonical(Path::new(&trimmed(&printed)))
}

/// Returns `path`, which exists, without symbolic links.
fn canonical(path: &Path) -> Result<PathBuf, Error> {
    path.canonicalize().map_err(|source| Error::Inaccessible {
        path: path.to_path_buf(),
        source,
    })
}

/// Returns the stashes and commits of each git directory of a submodule below
/// one of `entered`, the git directories of the checkout at `checkout` and of
/// its submodules, that is not one of them. Git keeps a submodule's git
/// directory after `git submodule deinit` takes its files, and when another
/// repository is in its folder, which `unread` then names. `top` is the
/// checkout's own git directory.
fn orphaned(
    checkout: &Path,
    top: &Path,
    entered: &BTreeSet<PathBuf>,
    unread: &[Unread],
    reading: &Reading<'_>,
) -> Result<Vec<SubmoduleWork>, Error> {
    let mut left = BTreeSet::new();
    for dir in entered {
        for module in module_dirs(&dir.join("modules"))? {
            let module = canonical(&module)?;
            if !entered.contains(&module) {
                left.insert(module);
            }
        }
    }
    let (modules, root) = (top.join("modules"), canonical(checkout)?);
    let mut found = Vec::new();
    for dir in left {
        let name = dir
            .strip_prefix(&modules)
            .or_else(|_| dir.strip_prefix(&root))
            .unwrap_or(&dir);
        let replaced = unread.iter().find_map(|one| one.replaced(&dir));
        let work = SubmoduleWork {
            path: replaced.map_or_else(|| name.to_string_lossy().into_owned(), str::to_owned),
            stashes: Git.stashes(&dir)?,
            commits: unpushed_in(&dir, reading.host)?,
            apart: !reading.counted.contains(&dir),
            files: replaced.map_or(Files::Gone, |_| Files::Replaced),
            dir,
            ..SubmoduleWork::default()
        };
        if !work.stashes.is_empty() || !work.commits.is_empty() {
            found.push(work);
        }
    }
    Ok(found)
}

/// Returns the stash entries of each submodule of `unread` whose changes mxv does
/// not read, when its repository lies in the checkout at `checkout` and so goes with
/// it. The commands read only references and objects. A repository that git cannot
/// read is left out here, because the search for repositories names it.
fn unread_stashes(checkout: &Path, unread: &[Unread]) -> Result<Vec<SubmoduleWork>, Error> {
    let root = canonical(checkout)?;
    let hidden = unread.iter().filter(|one| one.hides_changes());
    let read = |path: &String| {
        let dir = common_dir(&root.join(path).join(".git")).ok()?;
        let own = dir.starts_with(&root);
        let stashes = own.then(|| stashes(Place::submodule(&dir, &dir)))?.ok()?;
        (!stashes.is_empty()).then(|| SubmoduleWork {
            path: path.clone(),
            stashes,
            dir: dir.clone(),
            ..SubmoduleWork::default()
        })
    };
    Ok(hidden
        .filter_map(Unread::submodule_path)
        .filter_map(read)
        .collect())
}

/// Returns what the reading of the checkout at `checkout` needs to know.
fn reading<'a>(checkout: &Path, host: &'a Host) -> Result<Reading<'a>, Error> {
    let counted: Result<BTreeSet<PathBuf>, Error> = git_dirs(checkout)?
        .iter()
        .map(|dir| canonical(dir))
        .collect();
    Ok(Reading {
        host,
        counted: counted?,
    })
}

/// Returns what a removal of the checkout at `checkout` that may discard changes
/// still needs to know, as
/// [`FindsRewritten::apart_commits`](crate::backend::FindsRewritten::apart_commits)
/// describes. It writes nothing.
pub(super) fn apart_commits(checkout: &Path, host: &Host) -> Result<Concealed, Error> {
    let top = git_dir(checkout)?;
    let reading = reading(checkout, host)?;
    let mut found = Found::default();
    read_commits(checkout.into(), &top, "", 0, &reading, &mut found)?;
    Ok(Concealed {
        orphaned: orphaned(checkout, &top, &found.dirs, &found.unread, &reading)?,
        submodules: found.submodules,
        unread: found.unread,
        folders: found.folders,
        git_dirs: found.dirs,
        ..Concealed::default()
    })
}

/// Returns what `git status` does not show about the checkout at
/// `checkout`. It writes nothing.
pub(super) fn concealed(checkout: &Path, host: &Host) -> Result<Concealed, Error> {
    let top = git_dir(checkout)?;
    let reading = reading(checkout, host)?;
    let (found, nested) = both(
        || read_checkout(checkout.into(), &top, "", 0, &reading),
        || nested(checkout),
    );
    let mut found = found?;
    found
        .submodules
        .extend(unread_stashes(checkout, &found.unread)?);
    Ok(Concealed {
        nested: nested?,
        hidden: found.hidden,
        orphaned: orphaned(checkout, &top, &found.dirs, &found.unread, &reading)?,
        submodules: found.submodules,
        unlisted: found.unlisted,
        paused: found.paused,
        unread: found.unread,
        folders: found.folders,
        git_dirs: found.dirs,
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
            Err(error) if is_absent(&error) => continue,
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
