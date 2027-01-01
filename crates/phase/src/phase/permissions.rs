//! The secret grants that a host program reads and writes through [`Phase`].

use std::collections::BTreeMap;
use std::time::SystemTime;

use crate::error::PhaseError;
use crate::grants::{GrantScope, Revoked, SecretGrants, SecretRequest};
use crate::name::AppName;
use crate::phase::Phase;

impl Phase {
    /// Reports which of the files that [`Phase::revoke`] removes exist. It takes
    /// no lock and writes nothing, so a host that acts on the answer still takes
    /// each grant's lock, as [`Phase::revoke`] does. A kind of which a file
    /// cannot be opened counts as there.
    #[must_use]
    pub fn held(&self, scope: &GrantScope) -> Revoked {
        crate::grants::held(&self.state_dir, scope)
    }

    /// Removes the secret grant of `scope`, which a host calls only when a
    /// person asked for it, and reports whether it existed. For a scope of
    /// one repository without checkouts it first removes each older file of
    /// several checkouts that names the repository. Each removal holds its
    /// file's lock, waiting up to the lock wait, and syncs the directory
    /// after it. Apps that run keep running; the next comparison finds no
    /// grant.
    ///
    /// # Errors
    ///
    /// The list is never empty. It holds [`PhaseError::GrantsBusy`] alone when
    /// another grant holds a lock for all of the lock wait. Otherwise every
    /// other file is removed that it could, and the list holds
    /// [`PhaseError::StateUnwritable`] for each file that cannot be removed and
    /// [`PhaseError::GrantsUnreadable`] for each file that may be an older one
    /// of the repository and cannot be opened.
    pub fn revoke(&self, scope: &GrantScope) -> Result<Revoked, Vec<PhaseError>> {
        crate::grants::revoke(&self.state_dir, scope, self.lock_wait)
    }

    /// Returns the secrets that a person let a host read for the apps of
    /// `scope`, or `None` when the scope has no secret grant file. A host
    /// compares it with the secrets its apps read through
    /// [`SecretGrants::missing`] before it reads any. It takes no lock.
    ///
    /// # Errors
    ///
    /// Returns [`PhaseError::GrantsUnreadable`] when the scope's own file
    /// cannot be read or names other repositories, and
    /// [`PhaseError::NewerGrants`] when a newer phase wrote it.
    pub fn secrets_granted(&self, scope: &GrantScope) -> Result<Option<SecretGrants>, PhaseError> {
        crate::grants::secrets_granted(&self.state_dir, scope)
    }

    /// Adds each read of `asked` to the secret grants of `scope`, granted
    /// at `now`, which a host calls only after a person agreed to them, and
    /// returns the grants as written. It holds the secret grant file's
    /// lock, waiting up to the lock wait, reads the file again and writes
    /// the union to a temporary file that is renamed over it.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Phase::secrets_granted`],
    /// [`PhaseError::GrantsBusy`] when another grant holds the lock for all
    /// of the lock wait, and [`PhaseError::StateUnwritable`] when the file
    /// cannot be written.
    pub fn grant_secrets(
        &self,
        scope: &GrantScope,
        asked: &BTreeMap<AppName, SecretRequest>,
        now: SystemTime,
    ) -> Result<SecretGrants, PhaseError> {
        crate::grants::grant_secrets(&self.state_dir, scope, asked, now, self.lock_wait)
    }
}
