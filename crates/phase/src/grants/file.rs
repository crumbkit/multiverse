//! Reads and writes the permission grant file of a scope, under its lock,
//! and checks that a grant file belongs to its scope and that this phase
//! can read its version.
//!
//! `secrets.rs` reads and writes the secret grant file beside it, and uses
//! the checks of this module for that file.

use std::collections::BTreeMap;
use std::io::{self, Read as _};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use super::{Entry, GRANTS_DIR, Grant, GrantPlace, GrantScope, Grants, Growth};
use crate::error::PhaseError;
use crate::name::AppName;
use crate::plan::Permissions;
use crate::printable::in_quotes;
use crate::record::store::{self, Unreplaced, replace_file, secure_dir, take_lock};

/// The schema prefix of every version of the grant file.
const SCHEMA_PREFIX: &str = "phase/grants/v";

/// The version of the grant file that this phase writes.
const GRANTS_VERSION: u32 = 1;

/// The most bytes of a grant file that phase reads. A larger file is
/// unreadable.
pub(super) const MOST_GRANTS_BYTES: u64 = 1024 * 1024;

/// Returns the failure of the grant file `path` of `scope` when its entry
/// names the checkout `from` and `scope` has no such checkout. A scope
/// without checkouts holds no entry that names one.
pub(super) fn check_place(
    path: &Path,
    scope: &GrantScope,
    from: Option<&GrantPlace>,
) -> Result<(), PhaseError> {
    let Some(from) = from else {
        return Ok(());
    };
    if scope.checkouts.is_empty() {
        return Err(unreadable(
            path,
            "an entry names the checkout of its app, which a grant without checkouts never holds"
                .to_owned(),
        ));
    }
    match from {
        GrantPlace::Workspace => Ok(()),
        GrantPlace::Checkout(source)
            if scope
                .checkouts
                .iter()
                .any(|(checkout, _)| checkout == source) =>
        {
            Ok(())
        }
        GrantPlace::Checkout(_) => Err(unreadable(
            path,
            "an entry names a checkout that is not one of the grant's checkouts".to_owned(),
        )),
    }
}

/// The grant file as JSON.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct GrantsRecord {
    /// The schema, `phase/grants/v1`.
    schema: String,
    /// The scope's source directories.
    paths: Vec<PathBuf>,
    /// The scope's checkouts, left out of the file when it has none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    checkouts: Vec<CheckoutRecord>,
    /// Each app's entry.
    apps: BTreeMap<AppName, Entry>,
}

/// One checkout of a scope in a grant file: its source directory and the
/// prefix of its app names.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct CheckoutRecord {
    /// The checkout's source directory.
    source: PathBuf,
    /// The prefix of the checkout's app names.
    prefix: String,
}

/// Returns the checkouts of `scope` as a grant file holds them.
pub(super) fn checkout_records(scope: &GrantScope) -> Vec<CheckoutRecord> {
    scope
        .checkouts
        .iter()
        .map(|(source, prefix)| CheckoutRecord {
            source: source.clone(),
            prefix: prefix.clone(),
        })
        .collect()
}

/// Returns the failure of the grant file `path`, whose `paths` are
/// `paths` and whose checkouts are `checkouts`, when they are not those
/// of `scope`.
pub(super) fn check_scope(
    path: &Path,
    scope: &GrantScope,
    paths: &[PathBuf],
    checkouts: &[CheckoutRecord],
) -> Result<(), PhaseError> {
    if paths != scope.paths {
        return Err(other_repositories(path));
    }
    if checkouts != checkout_records(scope) {
        return Err(unreadable(
            path,
            "it names other checkout folders than the ones its name was made from".to_owned(),
        ));
    }
    Ok(())
}

/// The part of a grant file that phase reads first, so a newer file is
/// refused before its other fields are read.
#[derive(Deserialize)]
struct Versioned {
    /// The file's schema.
    schema: String,
}

/// Returns the path of the grant file of `scope` under `state_dir`.
pub(super) fn path(state_dir: &Path, scope: &GrantScope) -> PathBuf {
    state_dir
        .join(GRANTS_DIR)
        .join(format!("{}.json", scope.stem()))
}

/// Returns the grants that the file of `scope` under `state_dir` holds, or
/// `None` when it has no file.
///
/// # Errors
///
/// Returns [`PhaseError::GrantsUnreadable`] when the file cannot be read or
/// is no grant file of `scope`, and [`PhaseError::NewerGrants`] when a
/// newer phase wrote it.
pub(super) fn read(state_dir: &Path, scope: &GrantScope) -> Result<Option<Grants>, PhaseError> {
    let path = path(state_dir, scope);
    let Some(bytes) = read_versioned(&path, SCHEMA_PREFIX, GRANTS_VERSION)? else {
        return Ok(None);
    };
    let record: GrantsRecord =
        serde_json::from_slice(&bytes).map_err(|error| unreadable(&path, in_quotes(&error)))?;
    check_scope(&path, scope, &record.paths, &record.checkouts)?;
    for entry in record.apps.values() {
        check_place(&path, scope, entry.from.as_ref())?;
    }
    Ok(Some(Grants {
        placed: !scope.checkouts.is_empty(),
        apps: record.apps,
    }))
}

/// Returns the failure of the grant file `path`, which cannot be read for
/// `reason`.
pub(super) fn unreadable(path: &Path, reason: String) -> PhaseError {
    PhaseError::GrantsUnreadable {
        path: path.to_path_buf(),
        reason,
    }
}

/// Returns the failure of the grant file `path`, which names other
/// repositories than the ones its name was made from.
fn other_repositories(path: &Path) -> PhaseError {
    unreadable(
        path,
        "it names other repositories than the ones its name was made from".to_owned(),
    )
}

/// Returns the bytes of the file `path`, whose schema is `prefix` and a
/// version no later than `version`, or `None` when it does not exist.
///
/// # Errors
///
/// Returns [`PhaseError::GrantsUnreadable`] when the file cannot be read,
/// holds more than [`MOST_GRANTS_BYTES`] or has another schema, and
/// [`PhaseError::NewerGrants`] when its version is later than `version`.
pub(super) fn read_versioned(
    path: &Path,
    prefix: &str,
    version: u32,
) -> Result<Option<Vec<u8>>, PhaseError> {
    let file = match store::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(unreadable(path, error.to_string())),
    };
    let mut bytes = Vec::new();
    file.take(MOST_GRANTS_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| unreadable(path, error.to_string()))?;
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > MOST_GRANTS_BYTES {
        return Err(unreadable(
            path,
            format!("it holds more than {MOST_GRANTS_BYTES} bytes"),
        ));
    }
    let versioned: Versioned =
        serde_json::from_slice(&bytes).map_err(|error| unreadable(path, in_quotes(&error)))?;
    let found = versioned
        .schema
        .strip_prefix(prefix)
        .and_then(|version| version.parse::<u32>().ok())
        .ok_or_else(|| {
            unreadable(
                path,
                format!(
                    "its schema {} is no grant file",
                    in_quotes(&versioned.schema)
                ),
            )
        })?;
    if found > version {
        return Err(PhaseError::NewerGrants {
            path: path.to_path_buf(),
            schema: versioned.schema,
        });
    }
    Ok(Some(bytes))
}

/// Adds `growth` to the grants of `scope` under `state_dir`, while it
/// holds the file's lock, waiting at most `wait`, and returns the grants
/// as written. It reads the file again under the lock, so two grants at
/// once keep both additions.
///
/// # Errors
///
/// Returns the errors of [`read`], [`PhaseError::GrantsBusy`] when another
/// grant holds the lock for all of `wait`, and
/// [`PhaseError::StateUnwritable`] when the file cannot be written.
pub(crate) fn grant(
    state_dir: &Path,
    scope: &GrantScope,
    growth: &Growth,
    wait: Duration,
) -> Result<Grants, PhaseError> {
    let dir = state_dir.join(GRANTS_DIR);
    secure_dir(&dir)?;
    let target = path(state_dir, scope);
    let lock_path = dir.join(format!("{}.lock", scope.stem()));
    let Some(_lock) = take_lock(&lock_path, wait, &|| false)? else {
        return Err(PhaseError::GrantsBusy {
            path: lock_path,
            waited: wait,
        });
    };
    let mut grants = read(state_dir, scope)?.unwrap_or_else(|| Grants::empty(scope));
    for (app, asked) in &growth.apps {
        // An entry of another checkout is replaced.
        let from = scope.entry_place(growth.places.get(app).cloned());
        let current = grants.entry_from(app, from.as_ref()).map_or_else(
            || Grant::Sandboxed(Permissions::default()),
            |entry| entry.grant.clone(),
        );
        grants
            .apps
            .insert(app.clone(), Entry::new(from, current.with(asked)));
    }
    let record = GrantsRecord {
        schema: format!("{SCHEMA_PREFIX}{GRANTS_VERSION}"),
        paths: scope.paths.clone(),
        checkouts: checkout_records(scope),
        apps: grants.apps.clone(),
    };
    let mut bytes =
        serde_json::to_vec_pretty(&record).map_err(|error| PhaseError::StateUnwritable {
            path: target.clone(),
            source: io::Error::other(error),
        })?;
    bytes.push(b'\n');
    replace_file(&target, &bytes).map_err(Unreplaced::into_error)?;
    Ok(grants)
}
