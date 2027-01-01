//! Reads and writes the permission grant file of a scope, under its lock,
//! and checks that a grant file belongs to its scope and that this phase
//! can read its version.
//!
//! `secrets.rs` reads and writes the secret grant file beside it, and uses
//! the checks of this module for that file.

use std::io::{self, Read as _};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::{GrantPlace, GrantScope};
use crate::error::PhaseError;
use crate::printable::in_quotes;
use crate::record::store;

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
