//! Which address the origin of a workspace's repository is fetched from, and
//! who chose it.

use std::io;
use std::path::{Path, PathBuf};

use super::Workspaces;
use crate::address::{Address, ChosenBy};
use crate::backend::Backend;
use crate::error::Error;
use crate::mirror::RepoOrigin;
use crate::repo_url::{GitRemote, RepoUrl};
use crate::store;

#[cfg(test)]
mod tests;

impl<B: Backend> Workspaces<B> {
    /// Returns the address to fetch `origin`, whose mirror is at `mirror`,
    /// from. An origin that the person names is fetched from its URL, or, for
    /// the short form, from the address that the mirror records. One that a
    /// committed file names is fetched from the recorded address, whatever
    /// URL the file spells, and from the file's own URL, with its host in
    /// lower case, when the mirror records none. mxv never uses an SSH user
    /// that the file names, other than `git`. When the URL has no user, ssh
    /// takes it from the person's own settings.
    ///
    /// # Errors
    ///
    /// Returns [`Error::AddressUnknown`] for an origin of a committed file
    /// that names another SSH user while the mirror records no address, and
    /// the failure of reading the mirror's record.
    pub(super) fn address_of(
        &self,
        mirror: &Path,
        origin: &RepoOrigin,
        chosen_by: ChosenBy,
    ) -> Result<Address, Error> {
        let url = match chosen_by {
            ChosenBy::Person => GitRemote::from(origin.url(self.backend.mirror_origin(mirror)?)),
            ChosenBy::Committed => match self.recorded(mirror)? {
                Some(recorded) => recorded,
                None if origin.names_another_user() => {
                    return Err(Error::AddressUnknown {
                        origin: origin
                            .origin_key()
                            .unwrap_or_else(|| origin.without_another_user()),
                    });
                }
                None => origin.committed_url().into(),
            },
        };
        Ok(Address { url, chosen_by })
    }

    /// Returns the address to fetch the origin of the repository at
    /// `repository` from, which its config gives as `url` and whose mirror is
    /// at `mirror`, below `mirrors`. The origin of the person's own
    /// repository is their choice when `named_by` says that they named the
    /// repository. The origin of a checkout of a workspace, or of a submodule,
    /// can come from a committed file, so it is fetched from the recorded
    /// address, and from `url`, whatever SSH user it names, when the mirror
    /// records none.
    ///
    /// # Errors
    ///
    /// Returns the failure of reading the repository or the mirror's record.
    pub(super) fn address_in(
        &self,
        (repository, named_by): (&Path, ChosenBy),
        url: GitRemote,
        mirror: &Path,
        mirrors: &Path,
    ) -> Result<Address, Error> {
        let chosen_by = match named_by {
            ChosenBy::Person => self.origin_chosen_by(repository, mirrors)?,
            ChosenBy::Committed => ChosenBy::Committed,
        };
        let url = match chosen_by {
            ChosenBy::Person => url,
            ChosenBy::Committed => self.recorded(mirror)?.unwrap_or(url),
        };
        Ok(Address { url, chosen_by })
    }

    /// Returns the address that `mirror` records, or `None` when it records
    /// none that [`RepoUrl::parse`] takes.
    fn recorded(&self, mirror: &Path) -> Result<Option<GitRemote>, Error> {
        let recorded = self.backend.mirror_origin(mirror)?;
        Ok(recorded
            .and_then(|recorded| RepoUrl::parse(&recorded).ok())
            .map(GitRemote::from))
    }

    /// Returns who chose the origin of the repository at `repository`. A
    /// checkout of a workspace borrows the objects of a mirror below
    /// `mirrors`, and so does each git worktree of it. The `.gitmodules` file
    /// of the repository that holds a submodule names the submodule's origin.
    /// git names no holder for a git worktree made from a submodule, so its
    /// git directory is read too.
    fn origin_chosen_by(&self, repository: &Path, mirrors: &Path) -> Result<ChosenBy, Error> {
        // The exclude file is `info/exclude` in the git directory that a
        // repository shares with each of its worktrees.
        let exclude = self.source_excludes(repository)?;
        let Some(git_dir) = exclude.parent().and_then(Path::parent) else {
            return Ok(ChosenBy::Committed);
        };
        // The git directory alone tells of a repository that is read through it.
        let inner = self.inner(repository).is_some();
        if (!inner && self.backend.superproject(repository)?.is_some())
            || in_submodule(git_dir)
            || borrows_from(&git_dir.join("objects"), mirrors)?
        {
            return Ok(ChosenBy::Committed);
        }
        Ok(ChosenBy::Person)
    }
}

/// Reports whether `git_dir` is the git directory of a submodule, which git
/// keeps below `modules/` of the git directory of the checkout that holds it.
/// Each git directory has a file `HEAD`.
fn in_submodule(git_dir: &Path) -> bool {
    git_dir
        .ancestors()
        .filter(|dir| dir.file_name().is_some_and(|name| name == "modules"))
        .filter_map(Path::parent)
        .any(|holder| holder.join("HEAD").is_file())
}

/// Reports whether the object directory `objects` borrows objects from a
/// repository below `mirrors`, as its alternates file says.
fn borrows_from(objects: &Path, mirrors: &Path) -> Result<bool, Error> {
    let path = objects.join("info").join("alternates");
    let alternates = match store::read(&path) {
        Ok(alternates) => alternates,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(source) => return Err(Error::StateUnreadable { path, source }),
    };
    let resolved_mirrors = resolved(mirrors);
    Ok(String::from_utf8_lossy(&alternates).lines().any(|line| {
        let lender = objects.join(line);
        lender.starts_with(mirrors) || resolved(&lender).starts_with(&resolved_mirrors)
    }))
}

/// Returns `path` with each symbolic link resolved in the longest part of it
/// that exists. The mirrors can be gone while their checkouts stay.
fn resolved(path: &Path) -> PathBuf {
    path.ancestors()
        .find_map(|part| {
            let rest = path.strip_prefix(part).ok()?;
            Some(part.canonicalize().ok()?.join(rest))
        })
        .unwrap_or_else(|| path.to_path_buf())
}
