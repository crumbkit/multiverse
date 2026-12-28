//! Which files of a checkout come back with other bytes when they are checked
//! out again.

use std::path::Path;

use crate::error::Error;

/// The files of a checkout that git can write with other bytes than they hold
/// now when it checks them out again.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Rewritten {
    /// Each changed, staged or untracked path that git does not ignore, in
    /// path order. A path can be gone from the disk.
    pub uncommitted: Vec<String>,
    /// Each file of `uncommitted` that comes back with other bytes, because
    /// git converts line endings, `$Id$` text or an encoding.
    pub converted: Vec<String>,
    /// Each file, also an unchanged one, to which a filter applies that the
    /// git configuration defines. Whether the filter gives it other bytes is
    /// not known, because nothing ran it.
    pub filtered: Vec<String>,
}

/// The operation of a [`Backend`](super::Backend) that finds the files that a
/// restore would write otherwise.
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
}
