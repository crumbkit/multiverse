//! Which files of a checkout come back with other bytes when they are checked
//! out again.

use std::path::Path;

use super::{Concealed, HeldCommits, LocalNames, Repositories, RepositorySearch, SubmoduleWork};
use crate::error::Error;
use crate::host::Host;

/// The files of a checkout that git can write with other bytes than they hold
/// now when it checks them out again.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Rewritten {
    /// Each changed, staged or untracked path that git does not ignore, in
    /// path order. A path can be gone from the disk.
    pub uncommitted: Vec<String>,
    /// Each file, also an unchanged one, that comes back with other bytes,
    /// because git converts line endings, `$Id$` text or an encoding.
    pub converted: Vec<String>,
    /// Each file, also an unchanged one, to which a filter applies that the
    /// git configuration defines. Whether the filter gives it other bytes is
    /// not known, because nothing ran it.
    pub filtered: Vec<String>,
    /// Each ignored `.gitattributes` that lies above a path of `uncommitted`.
    /// A restore writes it after that path, so its rules do not apply then.
    pub late_attributes: Vec<String>,
}

/// Whether a [`RepositorySearch`] counts the submodules of the checkout itself,
/// which it does for a checkout that git cannot read.
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub enum OwnSubmodules<'a> {
    /// It does not, because the caller counts them.
    Counted,
    /// It counts those whose git directories the checkout's `.git` holds.
    OfClone,
    /// It counts those whose git directories the repository in this folder holds
    /// for the checkout, which is a worktree of it.
    OfWorktreeOf(&'a Path),
}

/// The operations of a [`Backend`](super::Backend) that find what a restore of a
/// checkout would write otherwise or leave out.
pub trait FindsRewritten {
    /// Returns the files of `checkout` that git can write with other bytes than
    /// they hold now when it checks them out again, and its uncommitted paths.
    /// It runs no filter, and it leaves out `left_out`. It changes nothing
    /// but `scratch`, a directory that does not exist, which it makes private
    /// when it has a file to compare and which the caller deletes.
    ///
    /// # Errors
    ///
    /// Returns the failure of a command or of a read or write.
    fn rewritten(
        &self,
        checkout: &Path,
        left_out: &[String],
        scratch: &Path,
    ) -> Result<Rewritten, Error>;

    /// Returns the configuration that only the worktree at `checkout` has, and
    /// nothing for a worktree that shares all of it with its repository.
    ///
    /// # Errors
    ///
    /// Returns the failure of a listing.
    fn worktree_names(&self, checkout: &Path) -> Result<LocalNames, Error>;

    /// Returns each commit that only the reflog of the `HEAD` of `checkout`
    /// holds, because it was made on a detached `HEAD`, whether or not `HEAD`
    /// still names it. A commit that a branch, a tag, a note or `origin`
    /// holds, also as a copy with the same patch, is left out.
    ///
    /// # Errors
    ///
    /// Returns the failure of a listing.
    fn detached_commits(&self, checkout: &Path, host: &Host) -> Result<Vec<String>, Error>;

    /// Returns each commit that the reflog of the `HEAD` of `checkout` names,
    /// the newest first, with one short command. A commit made since an
    /// earlier read is new in it, also when a branch holds the commit.
    ///
    /// # Errors
    ///
    /// Returns the failure of the listing.
    fn head_reflog(&self, checkout: &Path) -> Result<Vec<String>, Error>;

    /// Returns what a removal of `checkout` that may discard changes still needs
    /// to know: each submodule whose commits
    /// [`Backend::unpushed_commits`](super::Backend::unpushed_commits) leaves
    /// out, because its git directory does not lie below `.git/modules`, with
    /// its commits and its changes, each submodule that mxv cannot read, the
    /// folders of [`Concealed::folders`] and the git directories. It leaves out
    /// everything else of [`Backend::concealed`](super::Backend::concealed).
    ///
    /// # Errors
    ///
    /// Returns the failure of a listing.
    fn apart_commits(&self, checkout: &Path, host: &Host) -> Result<Concealed, Error>;

    /// Returns the commits that the clone at `clone`, when given, and the
    /// submodules `apart` hold and no remote branch does, each with a reference
    /// that reaches it.
    ///
    /// # Errors
    ///
    /// Returns the failure of a listing.
    fn held_commits(
        &self,
        clone: Option<&Path>,
        apart: &[SubmoduleWork],
        host: &Host,
    ) -> Result<Vec<HeldCommits>, Error>;

    /// Returns each repository that git does not track in the folders of
    /// `search` and that holds commits which none of its remotes holds, as the
    /// repository last fetched and pushed them. It counts the submodules of
    /// such a repository too, and leaves out a repository whose git directory
    /// does not lie in the checkout, because the removal does not delete it. It
    /// counts the checkout's own submodules as [`RepositorySearch::submodules`]
    /// says. It contacts no remote.
    /// What git or mxv cannot read is in [`Repositories::unread`].
    ///
    /// # Errors
    ///
    /// Returns the failure to read the checkout itself.
    fn untracked_repositories(&self, search: RepositorySearch<'_>) -> Result<Repositories, Error>;
}
