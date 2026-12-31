//! Finds the git directory that a checkout keeps for each of its submodules.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Component, Path, PathBuf};

use super::git_dir;
use super::index::{GITLINK, IndexEntry};
use crate::backend::Unread;
use crate::error::Error;
use crate::git::{LOCAL_DEADLINE, Place, module_dirs, run, run_ok, trimmed};
use crate::overlap::each_inside;

/// One submodule that the walk enters.
pub(super) struct Initialised<'a> {
    /// Its path in the checkout around it.
    pub(super) path: &'a str,
    /// Its folder.
    pub(super) folder: PathBuf,
    /// Its git directory, which the checkout around it keeps.
    pub(super) dir: PathBuf,
}

impl Initialised<'_> {
    /// Returns where each git command about the submodule runs.
    pub(super) fn place(&self) -> Place<'_> {
        Place::submodule(&self.folder, &self.dir)
    }
}

/// The submodules of a checkout whose folders hold a repository.
#[derive(Default)]
pub(super) struct Submodules<'a> {
    /// Each one whose git directory the checkout keeps.
    pub(super) known: Vec<Initialised<'a>>,
    /// The path of each other one, and why mxv does not read it.
    pub(super) unread: Vec<(&'a str, Unread)>,
}

/// What the `.git` entry in the folder of a submodule leads to.
enum Found<'a> {
    /// The git directory that the checkout keeps for the submodule.
    Known(Initialised<'a>),
    /// Any other repository.
    Other(&'a str, Unread),
}

/// Reports whether a part of `path`, below the checkout at `checkout`, is a
/// symbolic link.
fn through_link(checkout: &Path, path: &str) -> bool {
    let mut at = checkout.to_path_buf();
    Path::new(path).components().any(|part| {
        at.push(part);
        at.is_symlink()
    })
}

/// Returns each submodule that `entries`, the index of the checkout of `at`
/// with the git directory `dir`, names and that is initialised: git finds a
/// repository of its own in the submodule's folder. In any other folder, git
/// would answer for the checkout around it, and an entry `.git` that is no
/// repository is a failure. A folder behind a symbolic link is
/// not the submodule's, so the walk reports the link. `prefix` is the
/// checkout's path below the top checkout.
pub(super) fn initialised<'a>(
    at: Place<'_>,
    dir: &Path,
    entries: &'a [IndexEntry],
    prefix: &str,
) -> Result<Submodules<'a>, Error> {
    let checkout = at.dir();
    // A conflict gives one submodule several entries.
    let paths: BTreeSet<&str> = entries
        .iter()
        .filter(|entry| entry.mode == GITLINK)
        .map(|entry| entry.path.as_str())
        .filter(|path| fs::symlink_metadata(checkout.join(path).join(".git")).is_ok())
        .filter(|path| !through_link(checkout, path))
        .collect();
    let paths: Vec<&str> = paths.into_iter().collect();
    let found = each_inside(&paths, &|path: &&'a str| find(at, dir, path, prefix))?;
    let mut submodules = Submodules::default();
    for one in found {
        match one {
            Found::Known(submodule) => submodules.known.push(submodule),
            Found::Other(path, unread) => submodules.unread.push((path, unread)),
        }
    }
    Ok(submodules)
}

/// Returns what the folder of the submodule at `path` holds. The arguments are
/// those of [`initialised`].
fn find<'a>(at: Place<'_>, dir: &Path, path: &'a str, prefix: &str) -> Result<Found<'a>, Error> {
    let folder = at.dir().join(path);
    let own = git_dir(folder.as_path())?;
    if own == dir {
        // git answers for the checkout around an entry that is no repository, and
        // then this command fails.
        let args = ["rev-parse", "--resolve-git-dir", ".git"];
        run_ok(&folder, args, "rev-parse", LOCAL_DEADLINE)?;
    } else if own.starts_with(dir) && is_tree_of(&own, &folder, true)? {
        let dir = own;
        return Ok(Found::Known(Initialised { path, folder, dir }));
    }
    let name = name_of(at, path)?;
    let shown = format!("{prefix}{path}");
    let unread = if let Some(kept) = kept_for(dir, name.as_deref(), &folder)? {
        Unread::SubmoduleReplaced { path: shown, kept }
    } else if folder.canonicalize().is_ok_and(|at| own.starts_with(at)) {
        // `git submodule absorbgitdirs` moves a directory `.git` of a submodule
        // that has a name and no linked worktree.
        let plain = folder.join(".git").is_dir() && !folder.join(".git").is_symlink();
        let moves = plain && name.is_some() && !own.join("worktrees").exists();
        Unread::SubmoduleOwnGitDir {
            around: moves.then(|| prefix.to_owned()),
            path: shown,
        }
    } else {
        Unread::SubmoduleElsewhere(shown)
    };
    Ok(Found::Other(path, unread))
}

/// Reports whether the git directory `dir` names `folder` as its work tree, or
/// `unnamed` when it names none.
fn is_tree_of(dir: &Path, folder: &Path, unnamed: bool) -> Result<bool, Error> {
    let args = ["config", "--get", "core.worktree"];
    let named = run(Place::submodule(dir, dir), args, "config", LOCAL_DEADLINE)?;
    match named.status.code() {
        // git exits with 1 when the configuration lacks the key.
        Some(1) => return Ok(unnamed),
        Some(0) => {}
        _ => return Err(named.failure("config", dir)),
    }
    let tree = dir.join(trimmed(&named.stdout)).canonicalize();
    Ok(matches!((tree, folder.canonicalize()), (Ok(tree), Ok(folder)) if tree == folder))
}

/// Returns the name that the `.gitmodules` of the checkout of `at` gives the
/// submodule at `path`, or `None` when it names none.
fn name_of(at: Place<'_>, path: &str) -> Result<Option<String>, Error> {
    let file = at.dir().join(".gitmodules");
    if !fs::symlink_metadata(&file).is_ok_and(|metadata| metadata.is_file()) {
        return Ok(None);
    }
    let args = [
        "config",
        "--file",
        ".gitmodules",
        "-z",
        "--get-regexp",
        r"^submodule\..*\.path$",
    ];
    let named = run(at, args, "config", LOCAL_DEADLINE)?;
    if !named.status.success() {
        return Ok(None);
    }
    Ok(named.stdout.split('\0').find_map(|entry| {
        let (key, value) = entry.split_once('\n')?;
        let name = key.strip_prefix("submodule.")?.strip_suffix(".path")?;
        (value.trim_end_matches('/') == path).then(|| name.to_owned())
    }))
}

/// Returns the git directory that the checkout with the git directory `dir`
/// keeps for the submodule in `folder`, which `.gitmodules` calls `name`: the one
/// of that name, or one that names the folder as its work tree.
fn kept_for(dir: &Path, name: Option<&str>, folder: &Path) -> Result<Option<PathBuf>, Error> {
    let modules = dir.join("modules");
    let inside = |name: &&str| {
        let mut parts = Path::new(name).components();
        parts.all(|part| matches!(part, Component::Normal(_)))
    };
    if let Some(name) = name.filter(|name| inside(name)) {
        let kept = modules.join(name);
        if kept.join("HEAD").is_file() {
            return Ok(Some(kept));
        }
    }
    for kept in module_dirs(&modules)? {
        // One that git cannot read is no answer here.
        if is_tree_of(&kept, folder, false).unwrap_or(false) {
            return Ok(Some(kept));
        }
    }
    Ok(None)
}
