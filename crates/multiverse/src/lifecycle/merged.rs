//! The comparison of a workspace with what it held when the check that found
//! its change merged began.

use super::{Archived, Lifecycle, VolumesAsked};
use crate::error::Error;
use crate::record::Workspace;

impl<B: crate::backend::Backend> Lifecycle<'_, B> {
    /// Returns the end of the archive of `workspace` when it changed since
    /// the check that found its change merged, or `None` when it did not or
    /// when `asked` names no such check. `stopped` holds the units that the
    /// archive has stopped so far.
    ///
    /// # Errors
    ///
    /// Returns the failure of reading a checkout.
    pub(super) fn changed_since_merged(
        &self,
        workspace: &Workspace,
        asked: &VolumesAsked,
        stopped: &[String],
    ) -> Result<Option<Archived>, Error> {
        let Some(tips) = &asked.merged else {
            return Ok(None);
        };
        let change = self.workspaces.changed_since(workspace, tips)?;
        Ok(change.map(|change| Archived::ChangedSinceMerged {
            change,
            stopped: stopped.to_vec(),
        }))
    }
}
