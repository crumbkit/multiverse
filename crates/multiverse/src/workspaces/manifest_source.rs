//! The manifest that a new workspace gets: which file it may come from, and
//! the write of it.

use std::path::Path;

use super::repo::Found;
use super::undo::MadeSoFar;
use super::{Repo, Workspaces};
use crate::backend::{Backend, Repository};
use crate::error::Error;
use crate::manifest::ManifestCopy;
use crate::printable::in_quotes;
use crate::record::Workspace;
use crate::template::Found as FoundTemplate;

impl<B: Backend> Workspaces<B> {
    /// Returns the template in `templates` for the origin of the
    /// repository at `repository`, as [`find_template`] describes, and the
    /// templates it skipped. `root` is the root of the workspaces, under
    /// which no template may lie.
    ///
    /// # Errors
    ///
    /// Returns [`Error::RepositoryNotFound`] or [`Error::NoOrigin`] for a
    /// path that is not a repository with an `origin`, and the errors of
    /// [`find_template`].
    ///
    /// [`find_template`]: crate::find_template
    pub fn template(
        &self,
        templates: &Path,
        repo: &Repo,
        root: &Path,
    ) -> Result<FoundTemplate, Error> {
        match self.found(repo)? {
            Found::Repository(repository) => {
                let url = self.backend.origin_url(&repository.root)?;
                crate::template::find(templates, url.url(), &repository.root, root)
            }
            Found::Origin { address, .. } => {
                crate::template::find(templates, address.url.url(), Path::new("/"), root)
            }
        }
    }

    /// Checks that `path`, a file that the person names to copy as a
    /// workspace manifest, is the person's own. A workspace manifest's
    /// `disposable` globs are deleted without asking, so mxv refuses a file
    /// that a repository or an agent could have written: one that lies,
    /// once symbolic links are resolved, under `root`, the root of the
    /// workspaces, or inside a git work tree. When git finds no work tree
    /// at the file's directory, the check asks again of each ancestor up
    /// to the filesystem root, so a tracked directory shaped like a bare
    /// repository, which git takes for a repository without a work tree,
    /// does not hide the work tree that holds it.
    ///
    /// # Errors
    ///
    /// Returns [`Error::ManifestUntrusted`] for such a file, and the errors
    /// of git other than [`Error::RepositoryNotFound`] and
    /// [`Error::NoOrigin`].
    pub fn check_manifest_source(&self, path: &Path, root: &Path) -> Result<(), Error> {
        let resolved = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        let root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
        let untrusted = |reason: String| Error::ManifestUntrusted {
            path: path.to_path_buf(),
            reason,
        };
        if resolved.starts_with(&root) {
            return Err(untrusted(format!(
                "it lies under the root of the workspaces {}",
                in_quotes(&root.display())
            )));
        }
        let Some(dir) = resolved.parent() else {
            return Ok(());
        };
        for ancestor in dir.ancestors() {
            match self.backend.repository(ancestor) {
                Ok(Repository { root, .. }) | Err(Error::NoOrigin { repository: root }) => {
                    return Err(untrusted(format!(
                        "it lies inside the git work tree {}",
                        in_quotes(&root.display())
                    )));
                }
                Err(Error::RepositoryNotFound { .. }) => {}
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }
}

/// Writes `manifest`, when it is given, as the workspace manifest of
/// `workspace`, and notes in `made` that the run wrote it.
pub(super) fn write_manifest(
    workspace: &Workspace,
    manifest: Option<&ManifestCopy>,
    made: &mut MadeSoFar,
) -> Result<(), Error> {
    if let Some(copy) = manifest {
        made.manifest = true;
        copy.write(&workspace.manifest_file())?;
    }
    Ok(())
}
