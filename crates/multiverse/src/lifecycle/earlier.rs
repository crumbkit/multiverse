//! The move of the finished archive of an earlier workspace to its dated
//! name, before the archive of the newer workspace takes the name.

use super::Lifecycle;
use crate::archive::{ArchivePlan, EarlierArchive};
use crate::error::Error;
use crate::name::WorkspaceName;
use crate::runs::WorkspaceLock;

impl<B: crate::backend::Backend> Lifecycle<'_, B> {
    /// Takes the lock of `name`, and of the dated name that `earlier` takes,
    /// in name order, as a repair of a rename does, so neither waits for the
    /// other while it holds the first. It returns the lock of `name` first.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Busy`] when another command holds a lock for the
    /// whole lock wait.
    pub(super) fn lock_with_earlier(
        &self,
        name: &WorkspaceName,
        earlier: Option<&EarlierArchive>,
    ) -> Result<(WorkspaceLock, Option<WorkspaceLock>), Error> {
        match earlier {
            None => Ok((self.runs.lock(name)?, None)),
            Some(earlier) if earlier.to < *name => {
                let dated = self.runs.lock(&earlier.to)?;
                Ok((self.runs.lock(name)?, Some(dated)))
            }
            Some(earlier) => {
                let lock = self.runs.lock(name)?;
                Ok((lock, Some(self.runs.lock(&earlier.to)?)))
            }
        }
    }

    /// Moves the archive that `confirmed` names to its dated name, for a
    /// caller that holds the locks of both names, and takes it out of
    /// `confirmed`, because the name is free then. It returns the new name.
    ///
    /// # Errors
    ///
    /// Returns the errors of the move. A run that stops partway leaves two
    /// records of one archive, and the next archive of the name or a repair
    /// finishes the move.
    pub(super) fn move_earlier(
        &self,
        confirmed: &mut ArchivePlan,
    ) -> Result<Option<WorkspaceName>, Error> {
        let Some(earlier) = confirmed.earlier.take() else {
            return Ok(None);
        };
        self.archives
            .rename(&earlier.archive, &earlier.to, self.workspaces.checkpoint)?;
        Ok(Some(earlier.to))
    }
}

/// Reports whether `again`, the move that the plan under the locks makes, is
/// one that `confirmed` holds the locks for. No move needs none.
pub(super) fn allows(confirmed: Option<&EarlierArchive>, again: Option<&EarlierArchive>) -> bool {
    match (confirmed, again) {
        (_, None) => true,
        (Some(confirmed), Some(again)) => confirmed.is_same_move(again),
        (None, Some(_)) => false,
    }
}
