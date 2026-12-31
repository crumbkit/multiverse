//! The submodules and the linked worktrees of a checkout, each read through the git
//! directory that the repository of the checkout keeps for it.

use std::io;
use std::path::{Path, PathBuf};

use super::addresses::Place as Folder;
use super::changes::{changes, own_changes, own_git_dir};
use super::index::index;
use super::known::initialised;
use super::repositories::folder_of_worktree;
use super::{canonical, git_dir};
use crate::backend::{Changes, Head};
use crate::error::Error;
use crate::git::branches::{base, branch_tip};
use crate::git::checkouts::{exclude_file, head};
use crate::git::mirrors::origin_url;
use crate::git::{Git, LOCAL_DEADLINE, Place, run_ok, trimmed};
use crate::repo_url::GitRemote;
use crate::store;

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
    let entries = index(at)?;
    for submodule in initialised(at, &own_git_dir(at)?, &entries, "")?.known {
        let found = Folder::of(&submodule.folder)?;
        if found.holds(folder) {
            return enter(InnerRepository {
                tree: submodule.folder,
                dir: submodule.dir,
                found,
            });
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
