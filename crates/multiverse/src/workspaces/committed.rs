//! What `mxv new --from` reads of a repository before it makes a workspace:
//! the repositories that the `[workspace]` table of its committed `mxv.toml`
//! lists.

use std::fmt;
use std::path::Path;

use super::repo::Found;
use super::start::{default_branch, no_branch};
use super::{Mode, Repo, Workspaces};
use crate::backend::{Backend as _, RefHolder};
use crate::error::Error;
use crate::git::Git;
use crate::manifest::{ManifestError, workspace_table};
use crate::mirror::RepoOrigin;

#[cfg(test)]
mod tests;

/// The manifest of one commit of an origin. It prints as
/// `<origin>@<commit>:<file>`.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct CommittedFile {
    /// The origin, which holds no password: as the person gave it, or as the
    /// URL of their repository's origin.
    pub origin: String,
    /// The full id of the commit.
    pub commit: String,
    /// The path of the file in the commit, such as `mxv.toml`.
    pub file: String,
}

impl fmt::Display for CommittedFile {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}@{}:{}", self.origin, self.commit, self.file)
    }
}

/// The repositories that a committed file lists, or why it lists none.
#[derive(Debug)]
pub enum CommittedRepos {
    /// The table lists at least one repository.
    Listed {
        /// The file.
        file: CommittedFile,
        /// The origins, in the order of the table. Each one names a hosted
        /// repository, and none names the file's own.
        origins: Vec<RepoOrigin>,
    },
    /// The commit has no such file, or the file no such table.
    NoTable(CommittedFile),
    /// The table lists no repository.
    Empty(CommittedFile),
    /// mxv refuses the table. The error's path is the file as
    /// [`CommittedFile`] prints it, and the error holds no part of a refused
    /// entry.
    Refused(Box<ManifestError>),
}

impl Workspaces<Git> {
    /// Fetches the mirror of the origin of `repo` and returns the
    /// repositories that the `[workspace]` table lists in the manifest of
    /// the branch that a clone of `repo` starts from. It never reads the
    /// person's working tree. A dry run calls it too, because the fetch
    /// writes only the mirror.
    ///
    /// The commit is the tip of that branch at this fetch. A workspace that
    /// is made afterwards fetches again, so its clone can start from a later
    /// commit, whose table may differ.
    ///
    /// # Errors
    ///
    /// Returns [`Error::RepositoryNotFound`] when `repo` names no repository
    /// or the workspaces keep no mirrors, [`Error::OriginNoBranch`] when the
    /// origin lacks the branch, and the failures of the fetch and of reading
    /// the mirror.
    pub fn committed_repos(&self, repo: &Repo) -> Result<CommittedRepos, Error> {
        let found = self.found(repo)?;
        let Some(mirrors) = &self.mirrors else {
            return Err(Error::RepositoryNotFound {
                path: found.shown(),
            });
        };
        let (mirror, address, base) = self.origin_of((&found, repo.chosen_by), mirrors)?;
        let branch = match base {
            Some(base) => {
                let branch = default_branch(&base);
                let _lock = self.lock_mirror(&mirror)?;
                self.backend.prepare_mirror(&mirror)?;
                self.backend.fetch_mirror(&mirror, &address, &branch)?;
                branch
            }
            None => default_branch(&self.origin_base(&mirror, &address, Mode::Change)?),
        };
        // Another command can move the branch from here on, so the file is
        // read from the commit that the result names.
        let commit = self
            .backend
            .resolve_commit(RefHolder::Mirror(&mirror), &format!("refs/heads/{branch}"))?
            .ok_or_else(|| no_branch(&mirror, &address.url))?;
        let names = self.host.manifest_names();
        let file = CommittedFile {
            origin: match &found {
                Found::Repository(_) => address.url.url().to_string(),
                Found::Origin { origin, .. } => origin.to_string(),
            },
            commit,
            file: names.file.to_string(),
        };
        let Some(text) = Git.mirror_file_at(&mirror, &file.commit, &file.file)? else {
            return Ok(CommittedRepos::NoTable(file));
        };
        let own = mirror.strip_prefix(mirrors).unwrap_or(&mirror);
        let path = file.to_string();
        Ok(
            match workspace_table::repos(&text, Path::new(&path), own, &names) {
                Ok(None) => CommittedRepos::NoTable(file),
                Ok(Some(origins)) if origins.is_empty() => CommittedRepos::Empty(file),
                Ok(Some(origins)) => CommittedRepos::Listed { file, origins },
                Err(refused) => CommittedRepos::Refused(Box::new(refused)),
            },
        )
    }
}
