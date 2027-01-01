//! The removal of one grant file under its lock.

use std::io;
use std::path::Path;
use std::time::Duration;

use crate::error::PhaseError;
use crate::record::store::{sync_directory, take_lock};

/// Removes `target` as [`remove_locked`] does, and adds a failure to `failed`,
/// so that the caller goes on with the other files.
///
/// # Errors
///
/// Returns [`PhaseError::GrantsBusy`] as [`remove_locked`] does.
pub(super) fn remove_or_note(
    target: &Path,
    lock_path: &Path,
    wait: Duration,
    failed: &mut Vec<PhaseError>,
) -> Result<bool, PhaseError> {
    match remove_locked(target, lock_path, wait) {
        Err(error) if !matches!(error, PhaseError::GrantsBusy { .. }) => {
            failed.push(error);
            Ok(false)
        }
        removed => removed,
    }
}

/// Removes the file `target` while it holds the lock `lock_path`, waiting
/// at most `wait`, syncs its directory, and reports whether the file
/// existed. It takes no lock when the directory does not exist, because no
/// grant was ever written there.
fn remove_locked(target: &Path, lock_path: &Path, wait: Duration) -> Result<bool, PhaseError> {
    let Some(dir) = target.parent() else {
        return Ok(false);
    };
    match std::fs::metadata(dir) {
        Ok(meta) if meta.is_dir() => {}
        Ok(_) => {
            return Err(PhaseError::StateUnwritable {
                path: dir.to_path_buf(),
                source: io::Error::new(
                    io::ErrorKind::NotADirectory,
                    "grants path is not a directory",
                ),
            });
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(source) => {
            return Err(PhaseError::StateUnwritable {
                path: dir.to_path_buf(),
                source,
            });
        }
    }
    let Some(_lock) = take_lock(lock_path, wait, &|| false)? else {
        return Err(PhaseError::GrantsBusy {
            path: lock_path.to_path_buf(),
            waited: wait,
        });
    };
    match std::fs::remove_file(target) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(source) => {
            return Err(PhaseError::StateUnwritable {
                path: target.to_path_buf(),
                source,
            });
        }
    }
    sync_directory(dir)?;
    Ok(true)
}
