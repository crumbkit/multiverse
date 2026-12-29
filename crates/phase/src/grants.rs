//! The permissions that a person granted the host apps of one repository,
//! and the comparison of an app's permissions with them.
//!
//! A grant file is `<state_dir>/grants/<label>-<hash>.json`, where
//! `<label>` is the scope's label reduced to letters, digits and hyphens,
//! and `<hash>` is 16 hex digits of the SHA-256 of the scope's paths and,
//! when the scope names them, its checkouts' sources and prefixes. It
//! holds the same paths and checkouts and, for each app, either that the
//! app may run outside the sandbox or the sets of paths it may write, ports
//! it may listen on, apps and hosts it may connect to, and names of its
//! secrets. It never holds a secret's value. In a scope with checkouts,
//! each app's entry also names in `from` the checkout of its app: the
//! source directory of the checkout whose file declares the app, or the
//! workspace's own manifest. Such an entry covers a request only from the
//! same checkout, and an entry without `from` covers no request.
//!
//! A grant only grows. [`Phase::grant`](crate::Phase::grant) takes an
//! exclusive `flock` on the file's `.lock` beside it, reads the file again,
//! adds what the growth names and writes the union to a temporary file that
//! it renames over the grant, so a crash leaves the old grant or the new
//! one. [`Grants::growth`] compares and writes nothing.
//!
//! A secret grant file is `<state_dir>/grants/<label>-<hash>.secrets.json`
//! beside the grant file of the same scope. It holds, for each app, each
//! secret that a person let the host read for it: the variable, the store,
//! such as `1password`, the reference, such as
//! `op://acme-staging/auth/credential`, the time of the yes and, in a scope
//! with checkouts, the checkout of its app in `from`. It never holds a
//! value. A changed reference is a new entry, so the old reference
//! stays granted and the new one is asked about. It is written as the grant
//! file is, under its own `.lock` and with a rename.
//!
//! A scope of one repository without checkouts also counts what older files
//! of several checkouts hold for it, which `combined.rs` reads and which
//! [`Phase::grant`](crate::Phase::grant) never copies.
//!
//! phase keeps the grants under its own state directory, which the sandbox
//! never lets a sandboxed app read or write. A process outside the sandbox
//! runs with the person's own access and can edit the file, so a grant
//! makes a widening visible to a person; it does not stop such a process.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::error::PhaseError;
use crate::name::AppName;
use crate::plan::{Permissions, STATE};
use crate::record::store::{sync_directory, take_lock};

mod combined;
mod entry_place;
mod file;
mod growth;
mod scope;
mod secrets;
#[cfg(test)]
mod tests;
mod unsandboxed;

pub(crate) use file::grant;
use file::{path, read};
pub use growth::{Asked, GrantRequest, Growth};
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

/// What one app may do: run outside the sandbox, or what its permissions
/// allow inside it. A request has the same form, so phase compares the two.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "GrantFile", into = "GrantFile")]
#[non_exhaustive]
pub enum Grant {
    /// The app runs outside the sandbox, with everything the person's
    /// account can reach.
    Unsandboxed,
    /// The app runs inside the sandbox with these permissions. A `$STATE`
    /// write path is left out, because the sandbox always allows it.
    Sandboxed(Permissions),
}

impl Grant {
    /// Returns the grant that an app's `permissions` ask for: `None`, an
    /// app that declares no permissions, runs outside the sandbox.
    #[must_use]
    pub fn of(permissions: Option<&Permissions>) -> Self {
        match permissions {
            None => Self::Unsandboxed,
            Some(permissions) => {
                let mut permissions = permissions.clone();
                permissions.write.remove(STATE);
                Self::Sandboxed(permissions)
            }
        }
    }

    /// Returns this grant with `asked` added. A grant only grows.
    fn with(self, asked: &Asked) -> Self {
        let added = match asked {
            Asked::New(grant) => grant.clone(),
            Asked::Unsandboxed => Self::Unsandboxed,
            Asked::More(more) => Self::Sandboxed(more.clone()),
        };
        match (self, added) {
            (Self::Unsandboxed, _) | (_, Self::Unsandboxed) => Self::Unsandboxed,
            (Self::Sandboxed(mut granted), Self::Sandboxed(added)) => {
                granted.write.extend(added.write);
                granted.listen.extend(added.listen);
                granted.connect.extend(added.connect);
                granted.secrets.extend(added.secrets);
                Self::Sandboxed(granted)
            }
        }
    }
}

/// A grant as JSON: `{"unsandboxed": true}`, or the permission sets.
#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum GrantFile {
    /// The app may run outside the sandbox.
    Unsandboxed(UnsandboxedFile),
    /// The app's permission sets.
    Sandboxed(Permissions),
}

/// The JSON of an unsandboxed grant.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct UnsandboxedFile {
    /// Always `true`.
    unsandboxed: bool,
}

impl TryFrom<GrantFile> for Grant {
    type Error = String;

    fn try_from(file: GrantFile) -> Result<Self, Self::Error> {
        match file {
            GrantFile::Unsandboxed(UnsandboxedFile { unsandboxed: true }) => Ok(Self::Unsandboxed),
            GrantFile::Unsandboxed(UnsandboxedFile { unsandboxed: false }) => {
                Err("a grant's `unsandboxed` is true or absent".to_owned())
            }
            GrantFile::Sandboxed(permissions) => Ok(Self::Sandboxed(permissions)),
        }
    }
}

impl From<Grant> for GrantFile {
    fn from(grant: Grant) -> Self {
        match grant {
            Grant::Unsandboxed => Self::Unsandboxed(UnsandboxedFile { unsandboxed: true }),
            Grant::Sandboxed(permissions) => Self::Sandboxed(permissions),
        }
    }
}

/// One app's entry of a grant file: what it may do and, in a scope with
/// checkouts, the checkout of its app.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Entry {
    /// The checkout of the app, or `None` in a scope without checkouts.
    from: Option<GrantPlace>,
    /// What the app may do.
    grant: Grant,
}

impl Entry {
    /// Returns the entry of `grant` for the app whose checkout is `from`.
    const fn new(from: Option<GrantPlace>, grant: Grant) -> Self {
        Self { from, grant }
    }
}

impl Serialize for Entry {
    /// Writes the grant's fields and, when the entry names a checkout,
    /// `from`.
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::Error as _;
        let serde_json::Value::Object(mut fields) =
            serde_json::to_value(&self.grant).map_err(S::Error::custom)?
        else {
            return Err(S::Error::custom("a grant is a JSON object"));
        };
        if let Some(from) = &self.from {
            fields.insert(
                "from".to_owned(),
                serde_json::to_value(from).map_err(S::Error::custom)?,
            );
        }
        fields.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Entry {
    /// Reads `from`, when the entry has it, and the grant from the other
    /// fields.
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let mut fields = serde_json::Map::deserialize(deserializer)?;
        let from = fields
            .remove("from")
            .map(serde_json::from_value)
            .transpose()
            .map_err(D::Error::custom)?;
        let grant =
            serde_json::from_value(serde_json::Value::Object(fields)).map_err(D::Error::custom)?;
        Ok(Self { from, grant })
    }
}

/// What a person granted the apps of one scope, by app.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Grants {
    /// Whether the scope has checkouts, so each entry covers a request only
    /// from the checkout it names.
    placed: bool,
    /// Each app's entry.
    apps: BTreeMap<AppName, Entry>,
}

impl Grants {
    /// Returns the empty grants of `scope`.
    fn empty(scope: &GrantScope) -> Self {
        Self {
            placed: !scope.checkouts.is_empty(),
            apps: BTreeMap::new(),
        }
    }

    /// Returns the grant of `app`, or `None` when the scope has none.
    #[must_use]
    pub fn get(&self, app: &AppName) -> Option<&Grant> {
        self.apps.get(app).map(|entry| &entry.grant)
    }

    /// Returns the entry of `app` when it covers a request from `from`.
    fn entry_from(&self, app: &AppName, from: Option<&GrantPlace>) -> Option<&Entry> {
        self.apps
            .get(app)
            .filter(|entry| same_place(self.placed, entry.from.as_ref(), from))
    }
}

/// Returns what a person granted the apps of `scope` under `state_dir`: the
/// grants of its file and, for one repository, those of the older files of
/// several checkouts that name it. It is `None` when there are none.
///
/// # Errors
///
/// Returns the errors of [`read`] for the file of `scope`. An older file of
/// several checkouts that cannot be read adds nothing.
pub(crate) fn granted(state_dir: &Path, scope: &GrantScope) -> Result<Option<Grants>, PhaseError> {
    let own = read(state_dir, scope)?;
    Ok(combined::with_permissions(state_dir, scope, own))
}

/// Returns the secrets that a person granted the apps of `scope` under
/// `state_dir`, from the same files as [`granted`].
///
/// # Errors
///
/// Returns the errors of [`read_secrets`] for the file of `scope`.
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
    /// Whether a permission grant file was removed, or is there.
    pub permissions: bool,
    /// Whether a secret grant file was removed, or is there.
    pub secrets: bool,
}

/// Removes the grants of `scope` under `state_dir`: for one repository first
/// each older file of several checkouts that names it, then the permission
/// grant and then the secret grant. It holds each file's lock while it removes
/// the file, waiting at most `wait` for each, and syncs the directory after
/// each removal. A file that does not exist is left absent. A crash between
/// two removals leaves the later files, which the next revoke removes.
///
/// # Errors
///
/// Returns [`PhaseError::GrantsBusy`] when another grant holds a lock for
/// all of `wait`, [`PhaseError::StateUnwritable`] when a file cannot
/// be removed or the directory cannot be synced, and
/// [`PhaseError::GrantsUnreadable`], with every other file removed, when a file
/// that may be one of several checkouts cannot be opened.
pub(crate) fn revoke(
    state_dir: &Path,
    scope: &GrantScope,
    wait: Duration,
) -> Result<Revoked, PhaseError> {
    let dir = state_dir.join(GRANTS_DIR);
    let (mut revoked, unread) = combined::remove(state_dir, scope, wait)?;
    revoked.permissions |= remove_locked(
        &path(state_dir, scope),
        &dir.join(format!("{}.lock", scope.stem())),
        wait,
    )?;
    revoked.secrets |= remove_locked(
        &secrets_path(state_dir, scope),
        &dir.join(format!("{}.{SECRETS_EXTENSION}.lock", scope.stem())),
        wait,
    )?;
    unread.map_or(Ok(revoked), Err)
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
        permissions: old.permissions || there(path(state_dir, scope)),
        secrets: old.secrets || there(secrets_path(state_dir, scope)),
    }
}

/// Reports whether [`held`] finds a grant file of `scope`.
pub(crate) fn holds(state_dir: &Path, scope: &GrantScope) -> bool {
    let held = held(state_dir, scope);
    held.permissions || held.secrets
}

/// Removes the file `target` while it holds the lock `lock_path`, waiting
/// at most `wait`, syncs its directory, and reports whether the file
/// existed. It takes no lock when the directory does not exist, because no
/// grant was ever written there.
fn remove_locked(target: &Path, lock_path: &Path, wait: Duration) -> Result<bool, PhaseError> {
    let Some(dir) = target.parent() else {
        return Ok(false);
    };
    if !dir.is_dir() {
        return Ok(false);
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
