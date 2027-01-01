//! Secret grants of a workspace's repositories: the stable id that keys them,
//! whether a repository holds one, and the revoke that removes it.

use std::path::PathBuf;

use phase::{Revoked, WorkspaceId};

use super::id_of_record;
use crate::error::Error;
use crate::name::WorkspaceName;
use crate::runs::{Runs, WorkspaceLock};
use crate::store::Store;

mod holding;
mod repository;
#[cfg(test)]
mod tests;

pub(super) use holding::{Granted, Holding};
pub use repository::GrantRepository;

impl Runs {
    /// Returns the stable id of the workspace `name`, which callers pass to
    /// secret-grant checks. When the record in `store` holds no id, it mints
    /// one and saves the record with it while `lock`, the workspace's lock,
    /// is held, so no other command of the workspace writes the record
    /// meanwhile.
    ///
    /// # Errors
    ///
    /// Returns [`Error::WrongLock`] when `lock` holds another workspace,
    /// [`Error::RecordMissing`] when the record is gone, such as when an
    /// `mxv archive` or `mxv remove` held the lock first and deleted it,
    /// [`Error::ArchiveUnfinished`] when an archive record of the name
    /// holds the mint, and the errors of [`Store::read`] and
    /// [`Store::update`].
    pub fn stable_id(
        &self,
        lock: &WorkspaceLock,
        store: &Store,
        name: &WorkspaceName,
    ) -> Result<WorkspaceId, Error> {
        lock.check(name)?;
        let record = store
            .read(name)?
            .ok_or_else(|| Error::RecordMissing { name: name.clone() })?;
        id_of_record(store, record)
    }

    /// Reports whether `repository` holds a secret grant, in its own file or
    /// in a combined file that an earlier mxv wrote for several checkouts,
    /// one of them of this repository. It takes no lock and writes nothing.
    #[must_use]
    pub fn held(&self, repository: &GrantRepository) -> Revoked {
        self.phase.held(repository.scope())
    }

    /// Removes the secret grant of `repository`, which mxv calls only when a
    /// person asked for it, and reports whether one existed. It first removes
    /// each combined file that names the repository. Units that run keep
    /// running, and the next `up` or `restart` asks again, in every workspace
    /// that contains the repository.
    ///
    /// # Errors
    ///
    /// The list is never empty. It holds [`Error::GrantsBusy`] alone when
    /// another grant holds a grant file's lock. Otherwise it holds
    /// [`Error::Unwritable`] for each file that cannot be removed, and
    /// [`Error::Phase`] for each file that may name the repository and cannot
    /// be opened.
    pub fn revoke(&self, repository: &GrantRepository) -> Result<Revoked, Vec<Error>> {
        self.phase.revoke(repository.scope()).map_err(|failed| {
            let failed = failed.into_iter();
            failed
                .map(|error| Error::of_phase(error, PathBuf::new()))
                .collect()
        })
    }
}
