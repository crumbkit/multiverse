//! The secret grant file of a scope: which secrets a person let the host
//! read for each app, beside the permission grant of the same scope.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use super::file::{
    CheckoutRecord, check_place, check_scope, checkout_records, read_versioned, unreadable,
};
use super::{
    GRANTS_DIR, GrantPlace, GrantScope, SECRETS_EXTENSION, SECRETS_SCHEMA_PREFIX, SECRETS_VERSION,
    same_place,
};
use crate::error::PhaseError;
use crate::name::AppName;
use crate::record::store::{Unreplaced, replace_file, secure_dir, take_lock};

/// One secret that a host reads for an app: the variable that receives
/// it, the store that holds it, such as `1password`, and the reference the
/// store reads, such as `op://acme-staging/auth/credential`. It never holds
/// a value.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct SecretRead {
    /// The variable that receives the secret.
    variable: String,
    /// The store that holds it.
    store: String,
    /// The reference the store reads.
    reference: String,
}

impl SecretRead {
    /// Returns the read of `reference` from `store` into `variable`.
    #[must_use]
    pub fn new(variable: &str, store: &str, reference: &str) -> Self {
        Self {
            variable: variable.to_owned(),
            store: store.to_owned(),
            reference: reference.to_owned(),
        }
    }

    /// Returns the variable that receives the secret.
    #[must_use]
    pub fn variable(&self) -> &str {
        &self.variable
    }

    /// Returns the store that holds the secret.
    #[must_use]
    pub fn store(&self) -> &str {
        &self.store
    }

    /// Returns the reference that the store reads.
    #[must_use]
    pub fn reference(&self) -> &str {
        &self.reference
    }
}

/// The secrets that one app reads, and the checkout of the app, which a
/// scope with checkouts compares with the checkout that each entry names.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SecretRequest {
    /// The reads.
    reads: Vec<SecretRead>,
    /// The checkout of the app, or `None` when the host knows none.
    from: Option<GrantPlace>,
}

impl SecretRequest {
    /// Returns the request of `reads` by the app whose checkout is `from`.
    #[must_use]
    pub const fn new(reads: Vec<SecretRead>, from: Option<GrantPlace>) -> Self {
        Self { reads, from }
    }

    /// Returns the reads.
    #[must_use]
    pub fn reads(&self) -> &[SecretRead] {
        &self.reads
    }

    /// Returns the checkout of the app, or `None` when the host knows none.
    #[must_use]
    pub const fn place(&self) -> Option<&GrantPlace> {
        self.from.as_ref()
    }
}

impl From<Vec<SecretRead>> for SecretRequest {
    /// Returns the request of `reads` from no checkout, as an app of a
    /// scope without checkouts asks.
    fn from(reads: Vec<SecretRead>) -> Self {
        Self::new(reads, None)
    }
}

/// One entry of a secret grant file: a read, when a person granted it and,
/// in a scope with checkouts, the checkout of its app.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct SecretEntry {
    /// The variable that receives the secret.
    variable: String,
    /// The store that holds it.
    store: String,
    /// The reference the store reads.
    reference: String,
    /// When the person answered yes, in UTC, such as
    /// `2026-11-27T21:00:00Z`.
    granted_at: String,
    /// The checkout of the app, left out of the file in a scope without
    /// checkouts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) from: Option<GrantPlace>,
}

impl SecretEntry {
    /// Reports whether the entry grants `read`.
    fn grants(&self, read: &SecretRead) -> bool {
        self.variable == read.variable
            && self.store == read.store
            && self.reference == read.reference
    }
}

/// The secrets that a person let a host read for the apps of one scope.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SecretGrants {
    /// Whether the scope has checkouts, so each entry covers a read only
    /// from the checkout it names.
    pub(super) placed: bool,
    /// Each app's entries, in the order they were granted.
    pub(super) apps: BTreeMap<AppName, Vec<SecretEntry>>,
}

impl SecretGrants {
    /// Returns each read of `requested` that no entry grants, by app, with
    /// the checkout that its request names. A read is granted only to the
    /// app that its entry names, and only for the same variable, store and
    /// reference, so a changed reference is not granted. In a scope with
    /// checkouts a read is granted only from the checkout that its entry
    /// names, and an entry that names none grants no read. It writes
    /// nothing.
    #[must_use]
    pub fn missing(
        &self,
        requested: &BTreeMap<AppName, SecretRequest>,
    ) -> BTreeMap<AppName, SecretRequest> {
        requested
            .iter()
            .filter_map(|(app, request)| {
                let granted = self.apps.get(app).map_or(&[][..], Vec::as_slice);
                let missing: Vec<SecretRead> = request
                    .reads
                    .iter()
                    .filter(|read| {
                        !granted.iter().any(|entry| {
                            entry.grants(read)
                                && same_place(
                                    self.placed,
                                    entry.from.as_ref(),
                                    request.from.as_ref(),
                                )
                        })
                    })
                    .cloned()
                    .collect();
                (!missing.is_empty()).then(|| {
                    (
                        app.clone(),
                        SecretRequest::new(missing, request.from.clone()),
                    )
                })
            })
            .collect()
    }
}

/// The secret grant file as JSON.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SecretGrantsRecord {
    /// The schema, `phase/secret-grants/v1`.
    schema: String,
    /// The scope's source directories.
    paths: Vec<PathBuf>,
    /// The scope's checkouts, left out of the file when it has none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    checkouts: Vec<CheckoutRecord>,
    /// Each app's entries.
    apps: BTreeMap<AppName, Vec<SecretEntry>>,
}

/// Returns the path of the secret grant file of `scope` under `state_dir`.
pub(crate) fn secrets_path(state_dir: &Path, scope: &GrantScope) -> PathBuf {
    state_dir
        .join(GRANTS_DIR)
        .join(format!("{}.{SECRETS_EXTENSION}", scope.stem()))
}

/// Returns the secret grants that the file of `scope` under `state_dir`
/// holds, or `None` when it has no secret grant file.
///
/// # Errors
///
/// Returns the errors of [`read`], for the secret grant file.
pub(crate) fn read_secrets(
    state_dir: &Path,
    scope: &GrantScope,
) -> Result<Option<SecretGrants>, PhaseError> {
    let path = secrets_path(state_dir, scope);
    let Some(bytes) = read_versioned(&path, SECRETS_SCHEMA_PREFIX, SECRETS_VERSION)? else {
        return Ok(None);
    };
    let record: SecretGrantsRecord = serde_json::from_slice(&bytes)
        .map_err(|error| unreadable(&path, crate::printable::in_quotes(&error)))?;
    check_scope(&path, scope, &record.paths, &record.checkouts)?;
    for entry in record.apps.values().flatten() {
        check_place(&path, scope, entry.from.as_ref())?;
    }
    Ok(Some(SecretGrants {
        placed: !scope.checkouts().is_empty(),
        apps: record.apps,
    }))
}

/// Adds each read of `asked` to the secret grants of `scope` under
/// `state_dir`, granted at `now`, while it holds the file's lock, waiting
/// at most `wait`, and returns the grants as written. It reads the file
/// again under the lock, so two grants at once keep both additions, and a
/// read that is already granted keeps its first entry.
///
/// # Errors
///
/// Returns the errors of [`read_secrets`], [`PhaseError::GrantsBusy`] when
/// another grant holds the lock for all of `wait`, and
/// [`PhaseError::StateUnwritable`] when the file cannot be written.
pub(crate) fn grant_secrets(
    state_dir: &Path,
    scope: &GrantScope,
    asked: &BTreeMap<AppName, SecretRequest>,
    now: SystemTime,
    wait: Duration,
) -> Result<SecretGrants, PhaseError> {
    let dir = state_dir.join(GRANTS_DIR);
    secure_dir(&dir)?;
    let target = secrets_path(state_dir, scope);
    let lock_path = dir.join(format!("{}.{SECRETS_EXTENSION}.lock", scope.stem()));
    let Some(_lock) = take_lock(&lock_path, wait, &|| false)? else {
        return Err(PhaseError::GrantsBusy {
            path: lock_path,
            waited: wait,
        });
    };
    let placed = !scope.checkouts().is_empty();
    let mut grants = read_secrets(state_dir, scope)?.unwrap_or_else(|| SecretGrants {
        placed,
        apps: BTreeMap::new(),
    });
    let granted_at = utc_text(now);
    for (app, request) in grants.missing(asked) {
        let from = scope.entry_place(request.from);
        grants
            .apps
            .entry(app)
            .or_default()
            .extend(request.reads.into_iter().map(|read| SecretEntry {
                variable: read.variable,
                store: read.store,
                reference: read.reference,
                granted_at: granted_at.clone(),
                from: from.clone(),
            }));
    }
    let record = SecretGrantsRecord {
        schema: format!("{SECRETS_SCHEMA_PREFIX}{SECRETS_VERSION}"),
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

/// Returns `time` in UTC to the second, such as `2026-11-27T21:00:00Z`. A
/// time before 1970 reads as 1970-01-01T00:00:00Z.
fn utc_text(time: SystemTime) -> String {
    let seconds = time
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs());
    let seconds = i64::try_from(seconds).unwrap_or(i64::MAX);
    let (year, month, day) = crate::calendar::civil_from_days(seconds.div_euclid(86_400));
    let of_day = seconds.rem_euclid(86_400);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        of_day / 3600,
        of_day % 3600 / 60,
        of_day % 60
    )
}
