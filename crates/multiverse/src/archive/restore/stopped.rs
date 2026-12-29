//! What a restore that died left, and deleting it.

use std::path::{Path, PathBuf};

use crate::archive::{Archive, Archives, RestoreMark, RestoreRefusal};
use crate::backend::Backend;
use crate::error::Error;
use crate::store;
use crate::workspaces::{Entry, MadeSoFar, Workspaces, delete_directory};

mod other_files;

pub use other_files::OtherFiles;
pub(super) use other_files::refuse_other_files;

/// The directory and the branches that undoing a stopped restore deletes,
/// or deleted. [`Workspaces::stopped_restore`] decides it, the question of
/// a removal or a restore names it, and the undo deletes no directory and
/// no branch outside it. It leaves out what only mxv reads, such as the
/// references that keep an archived commit.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct StoppedRestore {
    /// The workspace's directory, which goes with everything in it, or
    /// `None` when the undo deletes no directory.
    pub directory: Option<PathBuf>,
    /// Whether the directory can hold commits that go with it: it has a
    /// clone, or a worktree whose `HEAD` is detached now, whatever it was
    /// when it was archived. A commit on a worktree's branch stays in the
    /// worktree's repository.
    pub commits_in_directory: bool,
    /// Each branch that the stopped restore created for a worktree and that
    /// has not moved since.
    pub branches: Vec<StoppedBranch>,
}

/// Why a restore ended without the workspace.
#[derive(Debug)]
pub enum Unrestored {
    /// The restore cannot go ahead.
    Refused(RestoreRefusal),
    /// A step of the restore failed.
    Failed(Error),
}

/// A branch that a stopped restore created in a worktree's repository.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct StoppedBranch {
    /// The repository that holds the branch.
    pub repository: PathBuf,
    /// The branch's name.
    pub branch: String,
    /// The number of commits on the branch that are not on its base, or
    /// `None` when the base is gone.
    pub unmerged_commits: Option<u32>,
}

impl StoppedRestore {
    /// Returns a value that names nothing.
    pub(crate) const fn nothing() -> Self {
        Self {
            directory: None,
            commits_in_directory: false,
            branches: Vec::new(),
        }
    }

    /// Reports whether this value names the directory and every branch of
    /// `other`, so a question that named this value allowed the deletion of
    /// `other`. Two branches are the same when their repository and name
    /// are, whatever their numbers of unmerged commits.
    pub(crate) fn covers(&self, other: &Self) -> bool {
        self.covers_directory(other)
            && other
                .branches
                .iter()
                .all(|branch| self.names_branch(&branch.repository, &branch.branch))
    }

    /// Reports whether this value names the directory of `other`, or
    /// `other` has none.
    pub(crate) fn covers_directory(&self, other: &Self) -> bool {
        other.directory.is_none() || self.directory == other.directory
    }

    /// Reports whether this value names the branch `branch` of `repository`.
    fn names_branch(&self, repository: &Path, branch: &str) -> bool {
        self.branches
            .iter()
            .any(|named| named.repository == repository && named.branch == branch)
    }
}

impl<B: Backend> Workspaces<B> {
    /// Returns the directory and the branches that the next restore, a
    /// repair or the deletion of `archive` deletes, because a restore of it
    /// stopped. It changes nothing.
    ///
    /// The directory is set when the archive's mark says that the restore
    /// made it and something is at its path, and when the mark was written
    /// before the restore made the directory and an empty one is there. A
    /// branch is listed when the mark says that the restore created it and
    /// it still points at the archived commit and nothing else uses it: no
    /// other checkout is on it, and no other workspace names it. Both are empty without a
    /// mark, and while a workspace has the archive's name, because nothing
    /// is undone then.
    ///
    /// # Errors
    ///
    /// Returns [`Error::StoppedRestoreHoldsOtherFiles`] when the restore made
    /// the directory and a symbolic link is at its path now, or the directory
    /// holds an entry that the mark does not account for, and the errors of
    /// reading the workspace's record, the directory and the branches.
    pub fn stopped_restore(&self, archive: &Archive) -> Result<StoppedRestore, Error> {
        let Some(RestoreMark(made)) = &archive.restoring else {
            return Ok(StoppedRestore::nothing());
        };
        if self.store.read(&archive.name)?.is_some() {
            return Ok(StoppedRestore::nothing());
        }
        refuse_other_files(archive, &self.host)?;
        let mut branches = Vec::new();
        let checkouts = archive.workspace_checkouts();
        for (checkout, start) in checkouts.iter().zip(&made.branches) {
            let Some(start) = start else {
                continue;
            };
            if self.branch_in_use(&archive.name, checkout)? {
                continue;
            }
            let (repository, branch) = (&checkout.source, &checkout.branch);
            if self.backend.branch_tip(repository, branch)?.as_ref() == Some(start) {
                branches.push(StoppedBranch {
                    repository: repository.clone(),
                    branch: branch.clone(),
                    unmerged_commits: self.backend.unmerged_commits(
                        repository,
                        start,
                        &checkout.base,
                    )?,
                });
            }
        }
        let directory = directory_to_delete(archive, made)?;
        Ok(StoppedRestore {
            commits_in_directory: directory.is_some() && self.can_lose_commits(archive),
            directory,
            branches,
        })
    }

    /// Reports whether the directory of `archive` can hold commits that go
    /// with it, as [`StoppedRestore::commits_in_directory`] says. The answer
    /// only chooses the words of a question, so a worktree that git cannot
    /// list counts as one that can, and the deletion reports git's failure.
    fn can_lose_commits(&self, archive: &Archive) -> bool {
        archive.checkouts.iter().any(|checkout| {
            checkout.mirror.is_some()
                || self
                    .backend
                    .listed_checkout(&checkout.source, &checkout.path)
                    .map_or(true, |listed| listed.is_some_and(|listed| listed.detached))
        })
    }

    /// Undoes what a restore of `archive` that died made, as the mark in the
    /// record lists it, and writes the record without the mark. When the
    /// mark says the restore made the workspace's directory, it deletes the
    /// directory with everything in it, but only after it checks that the
    /// mark accounts for every entry there, as [`refuse_other_files`]
    /// says. It deletes an empty directory at the path when the mark was
    /// written before the directory, because the restore may have died
    /// between making it and writing the mark again. Each step tolerates
    /// what is already gone, so the function can run again after it stops
    /// partway.
    ///
    /// It deletes no directory and no branch that `decided` does not name,
    /// and writes the directory and the branches of `decided` that are gone
    /// to `gone`, the directory as soon as it is deleted, so `gone` names it
    /// when a later step fails. An archive without a mark has nothing to
    /// undo.
    ///
    /// # Errors
    ///
    /// Returns [`Error::StoppedRestoreHoldsOtherFiles`] before it deletes
    /// anything when a symbolic link is at the directory's path or the
    /// directory holds an entry that the mark does not account for,
    /// [`Error::Unwritable`] before it deletes anything when
    /// the undo would delete a directory that `decided` does not name, and
    /// the errors of the deletions and of writing the record. The mark stays
    /// after each of them.
    pub(crate) fn undo_stopped_restore(
        &self,
        archives: &Archives,
        archive: &mut Archive,
        decided: &StoppedRestore,
        gone: &mut StoppedRestore,
    ) -> Result<(), Error> {
        let Some(RestoreMark(mut made)) = archive.restoring.clone() else {
            return Ok(());
        };
        refuse_other_files(archive, &self.host)?;
        let kept = |why: &str| Error::Unwritable {
            path: archive.path.clone(),
            source: std::io::Error::other(format!(
                "{why}, so the archive keeps its mark and the next restore or repair tries again"
            )),
        };
        if decided.directory.is_none() && directory_to_delete(archive, &made)?.is_some() {
            return Err(kept(
                "the directory appeared after mxv decided what to delete",
            ));
        }
        for (checkout, start) in archive.checkouts.iter().zip(&mut made.branches) {
            if !decided.names_branch(&checkout.source, &checkout.branch) {
                *start = None;
            }
        }
        let mut refs = Vec::new();
        for (repository, reference) in std::mem::take(&mut made.refs) {
            if !self.may_count_on_kept(archives, archive, &repository)? {
                refs.push((repository, reference));
            }
        }
        made.refs = refs;
        made.record_not_ours = true;
        let workspace = archive.workspace().finished().with_host(&self.host);
        let mut clean = self.unmake(archive, &workspace, &made);
        if made.directory {
            // What the run left beside what the mark lists, such as a
            // half-written temporary file, goes with the directory it made,
            // and the directory is then empty for a second pass.
            delete_directory(&archive.path)?;
        } else if decided.directory.is_some() {
            let _ = std::fs::remove_dir(&archive.path);
        }
        if Entry::at(&archive.path)? == Entry::Absent {
            gone.directory.clone_from(&decided.directory);
            gone.commits_in_directory = decided.commits_in_directory;
        }
        if made.directory && !clean {
            clean = self.unmake(archive, &workspace, &made);
        }
        if !clean {
            return Err(kept(
                "mxv could not delete everything that the stopped restore made",
            ));
        }
        // git deletes a branch only while it is at the archived commit, so
        // one that moved after the decision is still there.
        for named in &decided.branches {
            if self
                .backend
                .branch_tip(&named.repository, &named.branch)?
                .is_none()
            {
                gone.branches.push(named.clone());
            }
        }
        archive.restoring = None;
        archives.write(archive)
    }

    /// Reports whether a workspace or an archive besides `archive` can count
    /// on a kept reference of `repository`. A restore that finds such a
    /// reference records nothing about it, and a later archive of the
    /// restored workspace does not pin the commit, so every live workspace
    /// and every archive with a worktree of the repository can. An archive
    /// record that cannot be read can too.
    fn may_count_on_kept(
        &self,
        archives: &Archives,
        archive: &Archive,
        repository: &Path,
    ) -> Result<bool, Error> {
        if !self.sharing(&archive.name, repository)?.is_empty() {
            return Ok(true);
        }
        let records = archives.list()?;
        // Two paths can lead to one repository.
        let own = repository.canonicalize().ok();
        let same = |source: &Path| {
            source == repository || own.is_some() && source.canonicalize().ok() == own
        };
        Ok(!records.problems.is_empty()
            || records
                .archives
                .iter()
                .filter(|other| other.id != archive.id)
                .flat_map(Archive::workspace_checkouts)
                .any(|checkout| checkout.made.is_worktree() && same(&checkout.source)))
    }
}

/// Reports whether the path of `archive` is free for a restore: nothing is
/// there, or the archive's mark covers what is there. The mark covers a
/// directory that it says the restore made, and an empty directory when the
/// mark was written before the restore made one. Any other occupant is the
/// person's, so it is never deleted.
///
/// # Errors
///
/// Returns [`Error::Inaccessible`] when mxv cannot tell what is at the path.
pub fn path_is_free(archive: &Archive) -> Result<bool, Error> {
    match (Entry::at(&archive.path)?, &archive.restoring) {
        (Entry::Absent, _) => Ok(true),
        (Entry::Present, Some(mark)) if mark.made_directory() => Ok(true),
        (Entry::Present, Some(_)) => {
            Ok(store::read_dir(&archive.path).is_ok_and(|mut entries| entries.next().is_none()))
        }
        _ => Ok(false),
    }
}

/// Returns the directory of `archive` when undoing the stopped restore that
/// made what `made` lists deletes it: whatever is at the path of a directory
/// that the restore made, or an empty directory when the mark was written
/// before the restore made one. A symbolic link is never deleted, and
/// [`refuse_other_files`] refuses one at the path of a directory that the
/// restore made.
fn directory_to_delete(archive: &Archive, made: &MadeSoFar) -> Result<Option<PathBuf>, Error> {
    let path = &archive.path;
    let deleted = match Entry::at(path)? {
        Entry::Absent | Entry::Link => false,
        Entry::Present => {
            made.directory
                || store::read_dir(path).is_ok_and(|mut entries| entries.next().is_none())
        }
    };
    Ok(deleted.then(|| path.clone()))
}
