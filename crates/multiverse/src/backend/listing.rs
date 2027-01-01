//! What a repository says about the checkouts that it lists, about the
//! repository that holds it, and about what its `origin` holds.

use std::path::{Path, PathBuf};

use super::{Changes, LinkedWorktree, RefHolder};
use crate::error::Error;

/// The operations of a [`Backend`](super::Backend) that read a repository's
/// linked worktrees, or the repository that holds it as a submodule, and
/// change nothing.
pub trait ListsCheckouts {
    /// Returns each linked worktree made from the clone at `checkout`, which
    /// stops working when the clone is deleted. A worktree that git would
    /// prune, because its directory is gone, is left out.
    ///
    /// # Errors
    ///
    /// Returns the failure of the listing.
    fn linked_worktrees(&self, checkout: &Path) -> Result<Vec<LinkedWorktree>, Error>;

    /// Returns the working tree of the repository that holds the one at
    /// `repository` as a submodule, or `None` when none does.
    ///
    /// # Errors
    ///
    /// Returns the failure of the lookup.
    fn superproject(&self, repository: &Path) -> Result<Option<PathBuf>, Error>;
}

/// The operation of a [`Backend`](super::Backend) that reads a checkout
/// without a look into its submodules.
pub trait SkipsSubmodules {
    /// Returns what [`Backend::changes`](super::Backend::changes) returns,
    /// without the changes of the submodules of `checkout`. It also reads a
    /// checkout with a submodule that git cannot read, on which `changes`
    /// fails.
    ///
    /// # Errors
    ///
    /// Returns the failure of the status command.
    fn changes_outside_submodules(&self, checkout: &Path) -> Result<Changes, Error>;
}

/// The operations of a backend that compare objects with what a repository
/// last read of its `origin`. They contact no remote and change nothing.
///
/// A mirror knows `origin`'s branches and tags as of its last fetch. Names that
/// differ only in letter case or in their Unicode form, up to a `/` or to their
/// ends, hold nothing. Another repository knows only `origin`'s branches, because
/// its tags can be the person's own.
pub trait KnowsOrigin {
    /// Returns each of `objects`, in their order, that no branch or tag of
    /// `origin` reaches, as the repository that `holder` names last fetched
    /// them. An object that is not a commit, such as an annotated tag, is
    /// returned unless a tag of `origin` in a mirror names that object
    /// itself.
    ///
    /// # Errors
    ///
    /// Returns the failure of a lookup, such as in a repository that is gone,
    /// and [`Error::CommandFailed`] for an object that is not a full object
    /// id, that the repository does not hold, or that git did not describe.
    fn unheld(&self, holder: RefHolder<'_>, objects: &[String]) -> Result<Vec<String>, Error>;

    /// Returns the number of commits that `commits` reach and that no branch
    /// or tag of `origin` reaches, as [`KnowsOrigin::unheld`] reads them.
    ///
    /// # Errors
    ///
    /// Returns the failure of the count.
    fn count_unheld(&self, holder: RefHolder<'_>, commits: &[String]) -> Result<usize, Error>;
}
