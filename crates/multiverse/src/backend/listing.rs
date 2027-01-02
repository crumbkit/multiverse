//! What a repository says about the checkouts that it lists and about the
//! repository that holds it.

use std::path::{Path, PathBuf};

use super::{Changes, LinkedWorktree};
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
