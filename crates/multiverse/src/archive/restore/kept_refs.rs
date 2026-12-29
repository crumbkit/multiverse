//! Which kept references the undo of a restore deletes.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use crate::archive::{Archive, Archives, KeptRef};
use crate::backend::{Backend, RefHolder};
use crate::error::Error;
use crate::record::Workspace;
use crate::workspaces::{MadeSoFar, Workspaces};

impl<B: Backend> Workspaces<B> {
    /// Returns each reference of `made` that no other workspace or archive
    /// can count on. A restore that finds a kept reference records nothing
    /// about it, and a later archive of the restored workspace does not pin
    /// the commit. So every workspace and archive besides `archive` counts
    /// on a reference that the repository of one of its worktrees holds, and
    /// one whose record or repository cannot be read counts on every
    /// reference.
    ///
    /// # Errors
    ///
    /// Returns the error of a listing of the records.
    pub(super) fn refs_to_delete(
        &self,
        archives: &Archives,
        archive: &Archive,
        made: &MadeSoFar,
    ) -> Result<Vec<(PathBuf, KeptRef)>, Error> {
        if made.refs.is_empty() {
            return Ok(Vec::new());
        }
        let Some(sources) = self.other_sources(archives, archive)? else {
            return Ok(Vec::new());
        };
        let free = made.refs.iter().filter(|(_, reference)| {
            !sources
                .iter()
                .any(|source| self.may_hold(source, reference))
        });
        Ok(free.cloned().collect())
    }

    /// Returns the repository of each worktree of every workspace and
    /// archive besides `archive`, or `None` when a record cannot be read.
    fn other_sources(
        &self,
        archives: &Archives,
        archive: &Archive,
    ) -> Result<Option<BTreeSet<PathBuf>>, Error> {
        // An archive or a restore that runs meanwhile writes its new record
        // before it deletes the old one. The workspaces are read before and
        // after the archives, so one of the readings has it either way.
        let before = self.store.list()?;
        let archived = archives.list()?;
        let after = self.store.list()?;
        if !(before.problems.is_empty()
            && archived.problems.is_empty()
            && after.problems.is_empty())
        {
            return Ok(None);
        }
        let live = before.workspaces.into_iter().chain(after.workspaces);
        let archived = archived.archives.iter();
        Ok(Some(
            live.filter(|workspace| workspace.name != archive.name)
                .flat_map(|workspace: Workspace| workspace.checkouts)
                .chain(
                    archived
                        .filter(|other| other.id != archive.id)
                        .flat_map(Archive::workspace_checkouts),
                )
                .filter(|checkout| checkout.made.is_worktree())
                .map(|checkout| checkout.source)
                .collect(),
        ))
    }

    /// Reports whether the repository at `source` holds `reference`, or
    /// cannot say. Git answers, because two paths can lead to one
    /// repository, such as its directory and a git worktree of it.
    fn may_hold(&self, source: &Path, reference: &KeptRef) -> bool {
        let names = |revision: &str| {
            self.backend
                .resolve_commit(RefHolder::Repository(source), revision)
        };
        match names(reference.as_str()) {
            Ok(Some(_)) | Err(_) => true,
            // No answer about the reference is one only from a repository
            // that answers about its `HEAD`.
            Ok(None) => !matches!(names("HEAD"), Ok(Some(_))),
        }
    }
}
