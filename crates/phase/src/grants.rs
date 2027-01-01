//! The secret grants that a person granted the host apps of one repository:
//! which external secrets a person let the host read for each app.
//!
//! A secret grant file is `<state_dir>/grants/<label>-<hash>.secrets.json`,
//! where `<label>` is the scope's label reduced to letters, digits and
//! hyphens, and `<hash>` is 16 hex digits of the SHA-256 of the scope's
//! paths and, when the scope names them, its checkouts' sources and
//! prefixes. It holds, for each app, each secret that a person let the host
//! read for it: the variable, the store, such as `1password`, the reference,
//! such as `op://acme-staging/auth/credential`, the time of the yes and, in
//! a scope with checkouts, the checkout of its app in `from`. It never holds
//! a value. A changed reference is a new entry, so the old reference stays
//! granted and the new one is asked about.
//!
//! A grant only grows. [`Phase::grant_secrets`](crate::Phase::grant_secrets)
//! takes an exclusive `flock` on the file's `.lock` beside it, reads the
//! file again, adds what was asked and writes the union to a temporary file
//! that it renames over the grant, so a crash leaves the old grant or the
//! new one. [`SecretGrants::missing`] compares and writes nothing.
//!
//! A scope of one repository without checkouts also counts what older files
//! of several checkouts hold for it, which `combined.rs` reads and which
//! [`Phase::grant_secrets`](crate::Phase::grant_secrets) never copies.

use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::error::PhaseError;

mod combined;
mod entry_place;
mod file;
mod removal;
mod scope;
mod secrets;
#[cfg(test)]
mod tests;

use removal::remove_or_note;
use scope::same_place;
pub use scope::{GrantPlace, GrantScope};
use secrets::read_secrets;
pub use secrets::{SecretGrants, SecretRead, SecretRequest};
pub(crate) use secrets::{grant_secrets, secrets_path};

/// The directory under phase's state directory that holds the grants.
const GRANTS_DIR: &str = "grants";

/// The schema prefix of every version of the secret grant file.
const SECRETS_SCHEMA_PREFIX: &str = "phase/secret-grants/v";

/// The version of the secret grant file that this phase writes.
const SECRETS_VERSION: u32 = 1;

/// The extension of a secret grant file, after the scope's stem.
const SECRETS_EXTENSION: &str = "secrets.json";

/// Returns the secrets that a person granted the apps of `scope` under
/// `state_dir`: those of its file and, for one repository, those of the
/// older files of several checkouts that name it. It is `None` when there
/// are none.
///
/// # Errors
///
/// Returns the errors of [`read_secrets`] for the file of `scope`. An older
/// file of several checkouts that cannot be read adds nothing.
pub(crate) fn secrets_granted(
    state_dir: &Path,
    scope: &GrantScope,
) -> Result<Option<SecretGrants>, PhaseError> {
    let own = read_secrets(state_dir, scope)?;
    Ok(combined::with_secrets(state_dir, scope, own))
}

/// What [`Phase::revoke`](crate::Phase::revoke) removed of one scope, or what
/// [`Phase::held`](crate::Phase::held) found of it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Revoked {
    /// Whether a secret grant file was removed, or is there.
    pub secrets: bool,
}

/// Removes the secret grants of `scope` under `state_dir`: for one
/// repository first each older file of several checkouts that names it,
/// then the secret grant of `scope`. It holds each file's lock while it
/// removes the file, waiting at most `wait` for each, and syncs the
/// directory after each removal. A file that does not exist is left absent.
/// A file that cannot be opened or removed keeps none of the others. A crash
/// between two removals leaves the later files, which the next revoke
/// removes.
///
/// # Errors
///
/// Returns [`PhaseError::GrantsBusy`] alone when another grant holds a lock
/// for all of `wait`, with the files before it removed. With every other
/// file removed that it could, it returns each failure:
/// [`PhaseError::GrantsUnreadable`] when a file that may be one of several
/// checkouts cannot be opened, and [`PhaseError::StateUnwritable`] when a
/// file cannot be removed or the directory cannot be synced.
pub(crate) fn revoke(
    state_dir: &Path,
    scope: &GrantScope,
    wait: Duration,
) -> Result<Revoked, Vec<PhaseError>> {
    let mut failed = Vec::new();
    match revoke_noting(state_dir, scope, wait, &mut failed) {
        Ok(revoked) if failed.is_empty() => Ok(revoked),
        Ok(_) => Err(failed),
        Err(busy) => Err(vec![busy]),
    }
}

/// Does what [`revoke`] does, and adds each failure but a busy lock to `failed`.
fn revoke_noting(
    state_dir: &Path,
    scope: &GrantScope,
    wait: Duration,
    failed: &mut Vec<PhaseError>,
) -> Result<Revoked, PhaseError> {
    let dir = state_dir.join(GRANTS_DIR);
    let mut revoked = combined::remove(state_dir, scope, wait, failed)?;
    revoked.secrets |= remove_or_note(
        &secrets_path(state_dir, scope),
        &dir.join(format!("{}.{SECRETS_EXTENSION}.lock", scope.stem())),
        wait,
        failed,
    )?;
    Ok(revoked)
}

/// Reports which grant files `scope` has under `state_dir`, with the older
/// files of several checkouts that name its one repository. It takes no lock
/// and writes nothing, so a grant that another process writes or removes
/// meanwhile may be missed. A file whose presence cannot be read counts as
/// held, so the caller still asks.
pub(crate) fn held(state_dir: &Path, scope: &GrantScope) -> Revoked {
    let there = |file: PathBuf| {
        !matches!(
            file.symlink_metadata(),
            Err(error) if error.kind() == io::ErrorKind::NotFound
        )
    };
    let old = combined::held(state_dir, scope);
    Revoked {
        secrets: old.secrets || there(secrets_path(state_dir, scope)),
    }
}
