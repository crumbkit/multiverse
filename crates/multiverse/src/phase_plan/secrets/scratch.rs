//! A directory that stands in for the login Keychain, so that a test of
//! mxv never reads or deletes an item of the person's own Keychain.
//!
//! mxv uses it only when its caller names it with
//! [`KeychainPlace::Scratch`], which the mxv binary does only in a debug
//! build whose environment sets `MXV_TEST_KEYCHAIN`. It keeps each saved
//! secret as a file that only the person can read, at
//! `<dir>/<service>/<unit>/<NAME>`, with the service and account that the
//! login Keychain would use. It creates no generated value: a generated
//! lookup fails as [`SecretError::Unsupported`], because no test declares
//! a generated variable.

use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::time::Instant;

use starmap::Secret;
use starmap_resolve::{Lookup, Resolver, SecretError, Slot, WorkspaceName};

use crate::error::Error;
use crate::store;

#[cfg(test)]
mod tests;

/// Where mxv keeps the generated values and saved secrets of each
/// workspace.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum KeychainPlace {
    /// The person's login Keychain.
    #[default]
    Login,
    /// A directory that stands in for the login Keychain. Only tests may
    /// name it: mxv names it only in a debug build whose environment sets
    /// `MXV_TEST_KEYCHAIN`, so that no test reads or deletes an item of the
    /// person's login Keychain. It is hidden from the documentation and
    /// outside the semver promise.
    #[doc(hidden)]
    Scratch(PathBuf),
}

/// The resolver of a [`KeychainPlace::Scratch`] directory.
#[derive(Clone, Debug)]
pub(crate) struct ScratchKeychain {
    /// The directory.
    dir: PathBuf,
}

impl ScratchKeychain {
    /// Returns the resolver of the directory `dir`.
    pub(crate) fn new(dir: &Path) -> Self {
        Self {
            dir: dir.to_path_buf(),
        }
    }

    /// Returns the directory of the service of `workspace`.
    fn service(&self, workspace: &WorkspaceName) -> PathBuf {
        self.dir.join(format!("starmap.{}", workspace.as_str()))
    }

    /// Returns the file of `slot`.
    fn file(&self, slot: Slot<'_>) -> PathBuf {
        self.service(slot.workspace)
            .join(slot.app.as_str())
            .join(slot.name.as_str())
    }

    /// Deletes every value of `workspace`, and returns how many it deleted.
    pub(crate) fn forget(&self, workspace: &WorkspaceName) -> Result<usize, SecretError> {
        let service = self.service(workspace);
        let count = count_files(&service).map_err(SecretError::Program)?;
        match std::fs::remove_dir_all(&service) {
            Ok(()) => Ok(count),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(0),
            Err(error) => Err(SecretError::Program(error)),
        }
    }
}

/// Returns how many files `dir` holds, at any depth, or 0 when it does not
/// exist.
fn count_files(dir: &Path) -> io::Result<usize> {
    let entries = match store::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(0),
        Err(error) => return Err(error),
    };
    let mut count = 0;
    for entry in entries {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            count += count_files(&entry.path())?;
        } else {
            count += 1;
        }
    }
    Ok(count)
}

impl Resolver for ScratchKeychain {
    fn resolve(&self, lookup: Lookup<'_>, _deadline: Instant) -> Result<Secret, SecretError> {
        let Lookup::Saved { slot } = lookup else {
            return Err(SecretError::Unsupported);
        };
        match store::read_to_string(self.file(slot)) {
            Ok(text) => Ok(Secret::new(text)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Err(SecretError::NotFound),
            Err(error) => Err(SecretError::Program(error)),
        }
    }

    fn save(
        &self,
        lookup: Lookup<'_>,
        value: &Secret,
        _deadline: Instant,
    ) -> Result<(), SecretError> {
        let Lookup::Saved { slot } = lookup else {
            return Err(SecretError::Unsupported);
        };
        let file = self.file(slot);
        if file.exists() {
            return Ok(());
        }
        let dir = file.parent().unwrap_or(&self.dir);
        std::fs::create_dir_all(dir).map_err(SecretError::Program)?;
        store::write_file_with(&file, 0o600, |handle| {
            handle
                .write_all(value.expose().as_bytes())
                .map_err(|source| Error::Unwritable {
                    path: file.clone(),
                    source,
                })
        })
        .map_err(|error| SecretError::Program(io::Error::other(error.to_string())))
    }
}
