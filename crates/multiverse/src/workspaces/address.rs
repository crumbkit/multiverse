//! Which address the origin of a workspace's repository is fetched from, and
//! who chose it.

use std::path::Path;

use super::Workspaces;
use crate::address::{Address, ChosenBy};
use crate::backend::Backend;
use crate::error::Error;
use crate::mirror::RepoOrigin;
use crate::repo_url::{GitRemote, RepoUrl};

#[cfg(test)]
mod tests;

impl<B: Backend> Workspaces<B> {
    /// Returns the address to fetch `origin`, whose mirror is at `mirror`,
    /// from. An origin that the person names is fetched from its URL, or, for
    /// the short form, from the address that the mirror records. One that a
    /// committed file names is fetched from the recorded address, whatever
    /// URL the file spells, and from the file's own URL when the mirror
    /// records none.
    ///
    /// # Errors
    ///
    /// Returns the failure of reading the mirror's record.
    pub(super) fn address_of(
        &self,
        mirror: &Path,
        origin: &RepoOrigin,
        chosen_by: ChosenBy,
    ) -> Result<Address, Error> {
        let url = match chosen_by {
            ChosenBy::Person => GitRemote::from(origin.url(self.backend.mirror_origin(mirror)?)),
            ChosenBy::Committed => self.recorded_or(mirror, origin.url(None).into())?,
        };
        Ok(Address { url, chosen_by })
    }

    /// Returns the address to fetch the origin of a repository from,
    /// which its config gives as `url` and whose mirror is at `mirror`. The origin of the person's own
    /// repository is their choice when `chosen_by` says that they named the
    /// repository.
    ///
    /// # Errors
    ///
    /// Returns the failure of reading the mirror's record.
    pub(super) fn address_in(
        &self,
        chosen_by: ChosenBy,
        url: GitRemote,
        mirror: &Path,
    ) -> Result<Address, Error> {
        let url = match chosen_by {
            ChosenBy::Person => url,
            ChosenBy::Committed => self.recorded_or(mirror, url)?,
        };
        Ok(Address { url, chosen_by })
    }

    /// Returns the address that `mirror` records, or `spelled` when it
    /// records none that [`RepoUrl::parse`] takes.
    fn recorded_or(&self, mirror: &Path, spelled: GitRemote) -> Result<GitRemote, Error> {
        let recorded = self.backend.mirror_origin(mirror)?;
        Ok(recorded
            .and_then(|recorded| RepoUrl::parse(&recorded).ok())
            .map_or(spelled, GitRemote::from))
    }
}
