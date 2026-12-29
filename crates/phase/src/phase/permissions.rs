//! The grants that a host program reads and writes through [`Phase`].

use std::collections::BTreeMap;
use std::time::SystemTime;

use crate::error::PhaseError;
use crate::grants::{GrantScope, Grants, Growth, Revoked, SecretGrants, SecretRequest};
use crate::name::AppName;
use crate::phase::Phase;

impl Phase {
    /// Returns what a person granted the apps of `scope`, or `None` when
    /// the scope has no grant file. A host compares it with a plan's
    /// permissions through [`Grants::growth`] before it calls
    /// [`Phase::up`], and a scope with no file compares as an empty grant.
    /// A scope of one repository without checkouts also counts what older
    /// files of several checkouts hold for that repository, and an older file
    /// that cannot be read counts for nothing. It takes no lock.
    ///
    /// # Errors
    ///
    /// Returns [`PhaseError::GrantsUnreadable`] when the scope's own file cannot be
    /// read or names other repositories, and [`PhaseError::NewerGrants`]
    /// when a newer phase wrote it.
    pub fn granted(&self, scope: &GrantScope) -> Result<Option<Grants>, PhaseError> {
        crate::grants::granted(&self.state_dir, scope)
    }

    /// Adds `growth` to the grant of `scope`, which a host calls only after
    /// a person agreed to it, and returns the grant as written. It holds the
    /// grant file's lock, waiting up to the lock wait, reads the file again
    /// and writes the union, so a grant only grows and two grants at once
    /// keep both additions. The file is written to a temporary file that is
    /// renamed over it, so a crash leaves the old grant or the new one.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Phase::granted`], [`PhaseError::GrantsBusy`]
    /// when another grant holds the lock for all of the lock wait, and
    /// [`PhaseError::StateUnwritable`] when the file cannot be written.
    pub fn grant(&self, scope: &GrantScope, growth: &Growth) -> Result<Grants, PhaseError> {
        crate::grants::grant(&self.state_dir, scope, growth, self.lock_wait)
    }

    /// Reports whether `scope` holds a permission grant or a secret grant.
    /// It takes no lock and writes nothing, so a host that acts on the
    /// answer still takes each grant's lock, as [`Phase::revoke`] does.
    #[must_use]
    pub fn holds(&self, scope: &GrantScope) -> bool {
        crate::grants::holds(&self.state_dir, scope)
    }

    /// Reports which of the files that [`Phase::revoke`] removes exist, as
    /// [`Phase::holds`] looks for them.
    #[must_use]
    pub fn held(&self, scope: &GrantScope) -> Revoked {
        crate::grants::held(&self.state_dir, scope)
    }

    /// Removes the permission grant and the secret grant of `scope`, which
    /// a host calls only when a person asked for it, and reports which of
    /// the two existed. For a scope of one repository without checkouts it
    /// first removes each older file of several checkouts that names the
    /// repository. Each removal holds its file's lock, waiting up to
    /// the lock wait, and syncs the directory after it. Apps that run keep
    /// running; the next comparison finds no grant.
    ///
    /// # Errors
    ///
    /// Returns [`PhaseError::GrantsBusy`] when another grant holds a lock
    /// for all of the lock wait, [`PhaseError::StateUnwritable`] when a
    /// file cannot be removed, and [`PhaseError::GrantsUnreadable`] when a file
    /// that may be an older one of the repository cannot be opened.
    pub fn revoke(&self, scope: &GrantScope) -> Result<Revoked, PhaseError> {
        crate::grants::revoke(&self.state_dir, scope, self.lock_wait)
    }

    /// Returns the secrets that a person let a host read for the apps of
    /// `scope`, or `None` when the scope has no secret grant file. A host
    /// compares it with the secrets its apps read through
    /// [`SecretGrants::missing`] before it reads any. It takes no lock.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Phase::granted`], for the secret grant file.
    pub fn secrets_granted(&self, scope: &GrantScope) -> Result<Option<SecretGrants>, PhaseError> {
        crate::grants::secrets_granted(&self.state_dir, scope)
    }

    /// Adds each read of `asked` to the secret grants of `scope`, granted
    /// at `now`, which a host calls only after a person agreed to them, and
    /// returns the grants as written. It holds the secret grant file's
    /// lock, waiting up to the lock wait, reads the file again and writes
    /// the union with a rename, as [`Phase::grant`] does.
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
