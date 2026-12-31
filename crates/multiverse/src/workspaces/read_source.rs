//! How the workspaces read the repository that a checkout is made from. One that lies
//! inside another checkout is read through the git directory that the repository of
//! that checkout keeps for it.

use std::path::{Path, PathBuf};

use super::Workspaces;
use crate::backend::{Backend, Changes, Repository};
use crate::error::Error;
use crate::git::InnerRepository;
use crate::repo_url::GitRemote;

impl<B: Backend> Workspaces<B> {
    /// Returns the submodule or the linked worktree with the folder `path` that
    /// [`Workspaces::read_through`] named, if any.
    pub fn inner(&self, path: &Path) -> Option<&InnerRepository> {
        self.inner.iter().find(|inner| inner.folder() == path)
    }

    /// Returns the repository that holds `path`.
    pub(super) fn source_repository(&self, path: &Path) -> Result<Repository, Error> {
        let Some(inner) = self.inner(path) else {
            return self.backend.repository(path);
        };
        let root = inner.folder().to_path_buf();
        let name = root.file_name().unwrap_or(root.as_os_str());
        let name = name.to_string_lossy().into_owned();
        Ok(Repository { root, name })
    }

    /// Returns the URL of the `origin` of the repository at `path`, as
    /// [`Backend::origin_url`] describes.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Backend::origin_url`].
    pub fn source_origin(&self, path: &Path) -> Result<GitRemote, Error> {
        match self.inner(path) {
            Some(inner) => inner.origin_url(),
            None => self.backend.origin_url(path),
        }
    }

    /// Returns the default branch of the origin of the repository at `path`.
    pub(super) fn source_base(&self, path: &Path) -> Result<String, Error> {
        match self.inner(path) {
            Some(inner) => inner.base(),
            None => self.backend.base(path),
        }
    }

    /// Reports whether the repository at `path` has the branch `branch`.
    pub(super) fn source_has_branch(&self, path: &Path, branch: &str) -> Result<bool, Error> {
        let tip = match self.inner(path) {
            Some(inner) => inner.branch_tip(branch),
            None => self.backend.branch_tip(path, branch),
        };
        Ok(tip?.is_some())
    }

    /// Returns the file of exclude rules of the repository at `path`.
    pub(super) fn source_excludes(&self, path: &Path) -> Result<PathBuf, Error> {
        match self.inner(path) {
            Some(inner) => inner.exclude_file(),
            None => self.backend.exclude_file(path),
        }
    }

    /// Returns the changes of the repository at `path` without those of its
    /// submodules.
    pub(crate) fn source_changes(&self, path: &Path) -> Result<Changes, Error> {
        match self.inner(path) {
            Some(inner) => inner.changes_outside_submodules(),
            None => self.backend.changes_outside_submodules(path),
        }
    }
}
