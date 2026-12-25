//! The lock of one workspace's runs, which a command holds while it starts,
//! stops or deletes them.

use super::Runs;
use crate::error::Error;
use crate::name::WorkspaceName;
use crate::store::{self, Lock};

impl Runs {
    /// Takes the lock of the workspace `name`, which [`Runs::up`] and
    /// [`Runs::down`] require, so two commands never start or stop one
    /// workspace's app at once. The lock is an exclusive `flock` on
    /// `<state>/locks/<name>.lock`, and it is released when the returned
    /// [`WorkspaceLock`] drops. Locking creates nothing under `<state>/runs`.
    ///
    /// The lock file lies outside the workspace's run directory, which
    /// [`Runs::forget`] deletes, so the lock stays held through that
    /// deletion. No code deletes, renames or truncates a file under
    /// `<state>/locks`; a change that does would let two commands hold
    /// the lock of one name together.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Busy`] when another command holds the lock for
    /// longer than the lock wait, which is [`LOCK_WAIT`](crate::store::LOCK_WAIT) by default, and
    /// [`Error::Unwritable`] when the lock file cannot be opened.
    pub fn lock(&self, name: &WorkspaceName) -> Result<WorkspaceLock, Error> {
        let path = self.locks.join(format!("{name}.lock"));
        Ok(WorkspaceLock {
            name: name.clone(),
            _lock: store::lock(&path, self.lock_wait)?,
        })
    }
}

/// The lock of one workspace, which [`Runs::lock`] takes. It remembers the
/// workspace's name, so a method that acts on a workspace can refuse the
/// lock of another with [`Error::WrongLock`]. The operating system
/// releases the lock when this value drops.
#[derive(Debug)]
#[must_use = "the lock is released when it drops"]
pub struct WorkspaceLock {
    /// The name of the workspace that the lock holds.
    name: WorkspaceName,
    /// The held lock of the workspace's lock file.
    _lock: Lock,
}

impl WorkspaceLock {
    /// Returns the name of the workspace that the lock holds.
    #[must_use]
    pub const fn name(&self) -> &WorkspaceName {
        &self.name
    }

    /// Checks that the lock is the lock of the workspace `acted_on`.
    ///
    /// # Errors
    ///
    /// Returns [`Error::WrongLock`] when the lock holds another workspace.
    pub fn check(&self, acted_on: &WorkspaceName) -> Result<(), Error> {
        if &self.name == acted_on {
            Ok(())
        } else {
            Err(Error::WrongLock {
                locked: self.name.clone(),
                acted_on: acted_on.clone(),
            })
        }
    }
}
