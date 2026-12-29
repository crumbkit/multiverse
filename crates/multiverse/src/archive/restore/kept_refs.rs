//! Which kept references the undo of a restore deletes.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::archive::{Archive, Archives, KeptRef};
use crate::backend::{Backend, RefHolder};
use crate::error::Error;
use crate::workspaces::{MadeSoFar, Workspaces};

impl<B: Backend> Workspaces<B> {
    /// Returns each reference of `made` that no other workspace or archive
    /// can count on. A restore that finds a kept reference records nothing
    /// about it, and a later archive of the restored workspace does not pin
    /// the commit. So every workspace and archive besides `archive` with a
    /// worktree of the reference's repository counts on it, and so does one
    /// whose record cannot be read.
    ///
    /// # Errors
    ///
    /// Returns the error of a listing of the records or of the repository.
    pub(super) fn refs_to_delete(
        &self,
        archives: &Archives,
        archive: &Archive,
        made: &MadeSoFar,
    ) -> Result<Vec<(PathBuf, KeptRef)>, Error> {
        let mut shared = BTreeMap::new();
        for (repository, _) in &made.refs {
            if !shared.contains_key(repository) {
                let used = self.has_other_worktree(archives, archive, repository)?;
                shared.insert(repository, used);
            }
        }
        let free = made
            .refs
            .iter()
            .filter(|(repository, _)| shared.get(repository) == Some(&false));
        Ok(free.cloned().collect())
    }

    /// Reports whether a workspace or an archive besides `archive` has a
    /// worktree of `repository`, or a record cannot be read. It asks only
    /// `repository`, whose paths in the records can differ: git lists the
    /// worktrees of the workspaces, and the pins of an archived worktree are
    /// references of its repository.
    fn has_other_worktree(
        &self,
        archives: &Archives,
        archive: &Archive,
        repository: &Path,
    ) -> Result<bool, Error> {
        let live = || {
            Ok(!self.store.list()?.problems.is_empty()
                || !self.sharing(&archive.name, repository)?.is_empty())
        };
        // An archive or a restore that runs meanwhile writes its new record
        // before it deletes the old one. The workspaces are read before and
        // after the archives, so one of the readings has it either way.
        if live()? {
            return Ok(true);
        }
        let records = archives.list()?;
        if !records.problems.is_empty() {
            return Ok(true);
        }
        for other in records.archives.iter().filter(|it| it.id != archive.id) {
            for checkout in &other.checkouts {
                // A restore that died while it deleted the pins leaves an
                // archive that a restore can still use without them.
                if checkout.mirror.is_none() && checkout.source == *repository {
                    return Ok(true);
                }
                let holder = RefHolder::Repository(repository);
                if self
                    .backend
                    .resolve_commit(holder, &checkout.pin)?
                    .is_some()
                {
                    return Ok(true);
                }
            }
        }
        live()
    }
}
