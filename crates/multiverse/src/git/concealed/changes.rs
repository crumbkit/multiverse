//! Reads the changes of a checkout and of the submodules inside it.

use std::path::{Path, PathBuf};

use super::addresses::Place as Folder;
use super::index::{GITLINK, index};
use super::known::initialised;
use super::repositories::folder_of_worktree;
use super::{canonical, git_dir};
use crate::backend::{Changes, Unread};
use crate::error::Error;
use crate::git::{Git, LOCAL_DEADLINE, MOST_LISTING_BYTES, Place, run_keeping, run_ok, trimmed};
use crate::overlap::{both, each_inside};
use crate::store;

impl Git {
    /// Returns the changes of the submodule or the linked worktree at `folder`, a
    /// path without symbolic links at any depth in the checkout at `checkout`, which
    /// mxv reads through the git directory that the repository of the checkout keeps
    /// for it. Returns `None` when `folder` holds neither.
    ///
    /// # Errors
    ///
    /// Returns the failure of git when it cannot read the checkout or what
    /// `folder` holds.
    pub fn changes_inside(&self, checkout: &Path, folder: &Path) -> Result<Option<Changes>, Error> {
        inside(checkout.into(), folder, &|place| changes(place))
    }

    /// Reports whether `folder`, a path without symbolic links, holds a submodule or
    /// a linked worktree, at any depth in the checkout at `checkout`, for which the
    /// repository of the checkout keeps the git directory.
    ///
    /// # Errors
    ///
    /// Returns the failure of git when it cannot read the checkout.
    pub fn keeps(&self, checkout: &Path, folder: &Path) -> Result<bool, Error> {
        Ok(inside(checkout.into(), folder, &|_| Ok(()))?.is_some())
    }
}

/// Returns what `read` returns for the place of the submodule or the linked worktree
/// at `folder`, at any depth in the checkout of `at`, or `None` when `folder` holds
/// neither.
fn inside<T>(
    at: Place<'_>,
    folder: &Path,
    read: &dyn Fn(Place<'_>) -> Result<T, Error>,
) -> Result<Option<T>, Error> {
    let wanted = Folder::of(folder)?;
    let enter = |tree: &Path, dir: &Path| {
        let place = Place::submodule(tree, dir);
        if wanted.holds(tree) {
            read(place).map(Some)
        } else {
            inside(place, folder, read)
        }
    };
    if let Some((tree, dir)) = worktree_around(at, folder)? {
        return enter(&tree, &dir);
    }
    let entries = index(at)?;
    for submodule in initialised(at, &own_git_dir(at)?, &entries, "")?.known {
        if Folder::of(&submodule.folder)?.holds(folder) {
            return enter(&submodule.folder, &submodule.dir);
        }
    }
    Ok(None)
}

/// Returns the linked worktree of the repository of `at` that lies below the
/// checkout and is or holds `folder`, with its git directory, which that repository
/// keeps. A worktree whose folder leads to another git directory now is none.
fn worktree_around(at: Place<'_>, folder: &Path) -> Result<Option<(PathBuf, PathBuf)>, Error> {
    let args = ["rev-parse", "--path-format=absolute", "--git-common-dir"];
    let common = run_ok(at, args, "rev-parse", LOCAL_DEADLINE)?;
    let worktrees = canonical(Path::new(&trimmed(&common)))?.join("worktrees");
    let checkout = Folder::of(at.dir())?;
    let unreadable = |source| Error::Inaccessible {
        path: worktrees.clone(),
        source,
    };
    for entry in store::entries_if_present(&worktrees).map_err(unreadable)? {
        let dir = canonical(&entry.path())?;
        let Some(tree) = folder_of_worktree(&dir) else {
            continue;
        };
        // A checkout can be a linked worktree itself, and its repository lists it.
        let below = checkout.holds(&tree) && !Folder::of(&tree)?.holds(at.dir());
        if below && Folder::of(&tree)?.holds(folder) && git_dir(tree.as_path())? == dir {
            return Ok(Some((tree, dir)));
        }
    }
    Ok(None)
}

/// Returns the git directory of the checkout of `at`.
fn own_git_dir(at: Place<'_>) -> Result<PathBuf, Error> {
    match at.git_dir() {
        Some(dir) => Ok(dir.to_path_buf()),
        None => git_dir(at),
    }
}

/// Returns the changes of the checkout of `at`, a changed submodule included,
/// whatever the configuration says about submodules. git compares each submodule
/// only by its commit, and mxv reads the changes inside it through the git
/// directory that the checkout keeps for it. A submodule whose repository is
/// another one is in [`Changes::unread`].
pub(in crate::git) fn changes<'a>(at: impl Into<Place<'a>>) -> Result<Changes, Error> {
    let at = at.into();
    let (own, inner) = both(
        || own_changes(at, "--ignore-submodules=dirty"),
        || changed_submodules(at),
    );
    let mut changes = own?;
    let (changed, unread) = inner?;
    for path in changed {
        add_submodule(&mut changes.changed, &path);
    }
    changes.unread = unread;
    Ok(changes)
}

/// Returns the path of each submodule of the checkout of `at` that holds a
/// change of its own, and each submodule at any depth that mxv does not read.
/// One that the index marks as unchanged has no change here, as in `git status`.
fn changed_submodules(at: Place<'_>) -> Result<(Vec<String>, Vec<Unread>), Error> {
    let entries = index(at)?;
    if !entries.iter().any(|entry| entry.mode == GITLINK) {
        return Ok((Vec::new(), Vec::new()));
    }
    let submodules = initialised(at, &own_git_dir(at)?, &entries, "")?;
    let inner = each_inside(&submodules.known, &|one| {
        Ok::<_, Error>((one.path, changes(one.place())?))
    })?;
    let mut unread: Vec<Unread> = (submodules.unread.into_iter())
        .map(|(_, unread)| unread)
        .collect();
    let mut changed = Vec::new();
    for (path, inner) in inner {
        let around = format!("{path}/");
        unread.extend(inner.unread.into_iter().map(|one| one.below(&around)));
        let marked = entries
            .iter()
            .any(|entry| entry.path == path && entry.is_hidden());
        if !inner.changed.is_empty() && !marked {
            changed.push(path.to_owned());
        }
    }
    Ok((changed, unread))
}

/// Adds the change of the submodule at `path` to `changed`, the entries of a
/// status, as git prints it: in the second letter of the entry that is there, or
/// as an entry of its own, in the order of the paths and before those that git
/// does not track.
fn add_submodule(changed: &mut Vec<String>, path: &str) {
    let named = |entry: &String| !entry.starts_with("??") && entry.get(3..) == Some(path);
    if let Some(entry) = changed.iter_mut().find(|entry| named(entry)) {
        if entry.as_bytes().get(1) == Some(&b' ') {
            entry.replace_range(1..2, "M");
        }
        return;
    }
    let after = |entry: &String| entry.starts_with("??") || entry.get(3..) > Some(path);
    let place = changed.iter().position(after).unwrap_or(changed.len());
    changed.insert(place, format!(" M {path}"));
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
