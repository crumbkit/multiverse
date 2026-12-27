//! What a repository says about the checkouts that it lists, and about the
//! repository that holds it.

use std::path::{Path, PathBuf};

use super::Listed;
use crate::error::Error;

/// The operations of a [`Backend`](super::Backend) that read a repository's
/// list of checkouts, or the repository that holds it as a submodule, and
/// change nothing.
pub trait ListsCheckouts {
    /// Returns the checkout at `checkout` as the repository lists it, or
    /// `None` when the repository does not list it. A checkout whose
    /// directory is gone stays listed until it is pruned.
    ///
    /// # Errors
    ///
    /// Returns the failure of the listing.
    fn listed_checkout(&self, repository: &Path, checkout: &Path) -> Result<Option<Listed>, Error>;

    /// Returns the path of each checkout that the repository lists on the
    /// branch `branch`, its own included. A checkout that git would prune,
    /// because its directory is gone, is left out.
    ///
    /// # Errors
    ///
    /// Returns the failure of the listing.
    fn checkouts_on(&self, repository: &Path, branch: &str) -> Result<Vec<PathBuf>, Error>;

    /// Returns the working tree of the repository that holds the one at
    /// `repository` as a submodule, or `None` when none does.
    ///
    /// # Errors
    ///
    /// Returns the failure of the lookup.
    fn superproject(&self, repository: &Path) -> Result<Option<PathBuf>, Error>;
}
