//! The submodules and the linked worktrees of a checkout, each read through the git
//! directory that the repository of the checkout keeps for it.

use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};

use super::status::{canonical, changes, git_dir, own_changes, own_git_dir, submodule_paths};
use super::{Git, LOCAL_DEADLINE, MOST_GIT_FILE, Place, run, run_ok, trimmed};
use crate::backend::{Changes, Head};
use crate::error::Error;
use crate::git::branches::{base, branch_tip};
use crate::git::checkouts::{exclude_file, head};
use crate::git::mirrors::origin_url;
use crate::overlap::each_inside;
use crate::repo_url::GitRemote;
use crate::store;

/// A directory, by its device and inode, which are the same however a path
/// spells it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Folder(u64, u64);

impl Folder {
    /// Returns the directory at `path`.
    fn of(path: &Path) -> Result<Self, Error> {
        let metadata = fs::metadata(path).map_err(|source| Error::Inaccessible {
            path: path.to_path_buf(),
            source,
        })?;
        Ok(Self(metadata.dev(), metadata.ino()))
    }

    /// Reports whether `path`, which holds no symbolic link, is the directory
    /// or lies in it.
    fn holds(&self, path: &Path) -> bool {
        path.ancestors()
            .filter_map(|ancestor| fs::metadata(ancestor).ok())
            .any(|metadata| metadata.dev() == self.0 && metadata.ino() == self.1)
    }
}

/// A submodule or a linked worktree in a checkout, with the git directory that the
/// repository of the checkout keeps for it. Each reading names that git directory,
/// whatever the `.git` file in the folder says by then.
#[derive(Clone, Debug)]
pub struct InnerRepository {
    /// The folder.
    tree: PathBuf,
    /// The git directory.
    dir: PathBuf,
    /// The folder's device and inode when it was found.
    found: Folder,
}

impl InnerRepository {
    /// Returns where each git command about it runs.
    fn place(&self) -> Place<'_> {
        Place::submodule(&self.tree, &self.dir)
    }

    /// Returns its folder, without symbolic links.
    #[must_use]
    pub fn folder(&self) -> &Path {
        &self.tree
    }

    /// Reports whether its folder is the directory that it was when it was found.
    ///
    /// # Errors
    ///
    /// Returns [`Error::RepositoryNotFound`] when nothing is there, and
    /// [`Error::Inaccessible`] when mxv cannot look.
    pub fn is_in_place(&self) -> Result<bool, Error> {
        match Folder::of(&self.tree) {
            Ok(now) => Ok(now == self.found),
            Err(Error::Inaccessible { path, source })
                if source.kind() == io::ErrorKind::NotFound =>
            {
                Err(Error::RepositoryNotFound { path })
            }
            Err(error) => Err(error),
        }
    }

    /// Returns the URL of its `origin`, as
    /// [`Backend::origin_url`](crate::backend::Backend::origin_url) describes.
    ///
    /// # Errors
    ///
    /// Returns [`Error::NoOrigin`] when it has none, [`Error::OriginRefused`] for one
    /// that mxv does not take, and the failure of git.
    pub fn origin_url(&self) -> Result<GitRemote, Error> {
        origin_url(self.place())
    }

    /// Returns the default branch of its origin, as
    /// [`Backend::base`](crate::backend::Backend::base) describes.
    pub(crate) fn base(&self) -> Result<String, Error> {
        base(self.place())
    }

    /// Returns the commit of its branch `branch`, or `None` when it has none.
    pub(crate) fn branch_tip(&self, branch: &str) -> Result<Option<String>, Error> {
        branch_tip(self.place(), branch)
    }

    /// Returns its file of exclude rules, which it shares with its worktrees.
    pub(crate) fn exclude_file(&self) -> Result<PathBuf, Error> {
        exclude_file(self.place())
    }

    /// Returns its changes, as [`Backend::changes`](crate::backend::Backend::changes)
    /// describes.
    ///
    /// # Errors
    ///
    /// Returns the failure of git.
    pub fn changes(&self) -> Result<Changes, Error> {
        changes(self.place())
    }

    /// Returns its changes without those of its submodules, as
    /// [`SkipsSubmodules`](crate::backend::SkipsSubmodules) describes.
    ///
    /// # Errors
    ///
    /// Returns the failure of git.
    pub fn changes_outside_submodules(&self) -> Result<Changes, Error> {
        own_changes(self.place(), "--ignore-submodules=all")
    }

    /// Returns what it has checked out.
    ///
    /// # Errors
    ///
    /// Returns the failure of git.
    pub fn head(&self) -> Result<Head, Error> {
        head(self.place())
    }
}

impl Git {
    /// Returns the submodule or the linked worktree at `folder`, a path without
    /// symbolic links at any depth in the checkout at `checkout`, for which the
    /// repository of the checkout keeps the git directory. Returns `None` when
    /// `folder` holds neither.
    ///
    /// # Errors
    ///
    /// Returns the failure of git when it cannot read the checkout.
    pub fn kept(&self, checkout: &Path, folder: &Path) -> Result<Option<InnerRepository>, Error> {
        kept(checkout.into(), folder)
    }
}

/// Returns what [`Git::kept`] returns for the checkout of `at`.
fn kept(at: Place<'_>, folder: &Path) -> Result<Option<InnerRepository>, Error> {
    let wanted = Folder::of(folder)?;
    let enter = |found: InnerRepository| {
        if wanted.holds(&found.tree) {
            Ok(Some(found))
        } else {
            kept(found.place(), folder)
        }
    };
    if let Some((tree, dir)) = worktree_around(at, folder)? {
        let found = Folder::of(&tree)?;
        return enter(InnerRepository { tree, dir, found });
    }
    let dir = own_git_dir(at)?;
    for (tree, sub_dir) in kept_submodules(at, &dir)? {
        let found = Folder::of(&tree)?;
        if found.holds(folder) {
            return enter(InnerRepository {
                tree,
                dir: sub_dir,
                found,
            });
        }
    }
    Ok(None)
}

/// Reports whether a part of `path`, below `checkout`, is a symbolic link.
fn through_link(checkout: &Path, path: &str) -> bool {
    let mut at = checkout.to_path_buf();
    Path::new(path).components().any(|part| {
        at.push(part);
        at.is_symlink()
    })
}

/// Reports whether the git directory `dir` names `folder` as its work tree (or
/// names none).
fn is_tree_of(dir: &Path, folder: &Path) -> Result<bool, Error> {
    let args = ["config", "--get", "core.worktree"];
    let named = run(Place::submodule(dir, dir), args, "config", LOCAL_DEADLINE)?;
    match named.status.code() {
        Some(1) => return Ok(true),
        Some(0) => {}
        _ => return Err(named.failure("config", dir)),
    }
    let tree = dir.join(trimmed(&named.stdout)).canonicalize();
    Ok(matches!((tree, folder.canonicalize()), (Ok(tree), Ok(folder)) if tree == folder))
}

/// Returns each initialised submodule of `at` whose git directory lies inside
/// `dir` (the git directory kept by the checkout) and names the submodule
/// folder as its work tree.
fn kept_submodules(at: Place<'_>, dir: &Path) -> Result<Vec<(PathBuf, PathBuf)>, Error> {
    let checkout = at.dir();
    let paths: BTreeSet<String> = submodule_paths(at)?
        .into_iter()
        .filter(|path| fs::symlink_metadata(checkout.join(path).join(".git")).is_ok())
        .filter(|path| !through_link(checkout, path))
        .collect();
    let paths: Vec<String> = paths.into_iter().collect();
    let found = each_inside(
        &paths,
        &|path: &String| -> Result<Option<(PathBuf, PathBuf)>, Error> {
            let folder = checkout.join(path);
            let own = git_dir(folder.as_path())?;
            if own != dir && own.starts_with(dir) && is_tree_of(&own, &folder)? {
                Ok(Some((folder, own)))
            } else {
                Ok(None)
            }
        },
    )?;
    Ok(found.into_iter().flatten().collect())
}

/// Returns the folder, without symbolic links, of the linked worktree whose git
/// directory is `dir`, or `None` when it is gone.
fn folder_of_worktree(dir: &Path) -> Option<PathBuf> {
    let bytes = store::read_regular(&dir.join("gitdir"), MOST_GIT_FILE)?;
    let text = String::from_utf8(bytes).ok()?;
    let file = dir.join(text.trim_end_matches(['\n', '\r']));
    file.parent()?.canonicalize().ok()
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
