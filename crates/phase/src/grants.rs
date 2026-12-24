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
//! phase keeps the grants under its own state directory, which the sandbox
//! never lets a sandboxed app read or write. A process outside the sandbox
//! runs with the person's own access and can edit the file, so a grant
//! makes a widening visible to a person; it does not stop such a process.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::io::{self, Read as _};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use sha2::{Digest as _, Sha256};

use crate::error::PhaseError;
use crate::name::AppName;
use crate::plan::{Permissions, STATE};
use crate::record::store::{self, Unreplaced, replace_file, secure_dir, sync_directory, take_lock};

mod quoted;
mod secrets;
#[cfg(test)]
mod tests;

pub use secrets::{SecretGrants, SecretRead, SecretRequest};
pub(crate) use secrets::{grant_secrets, read_secrets, secrets_path};

/// The directory under phase's state directory that holds the grants.
const GRANTS_DIR: &str = "grants";

/// The schema prefix of every version of the grant file.
const SCHEMA_PREFIX: &str = "phase/grants/v";

/// The version of the grant file that this phase writes.
const GRANTS_VERSION: u32 = 1;

/// The schema prefix of every version of the secret grant file.
const SECRETS_SCHEMA_PREFIX: &str = "phase/secret-grants/v";

/// The version of the secret grant file that this phase writes.
const SECRETS_VERSION: u32 = 1;

/// The extension of a secret grant file, after the scope's stem.
const SECRETS_EXTENSION: &str = "secrets.json";

/// The most bytes of a grant file that phase reads. A larger file is
/// unreadable.
const MOST_GRANTS_BYTES: u64 = 1024 * 1024;

/// The most bytes of a scope's label in a grant file's name.
const MOST_LABEL_BYTES: usize = 48;

/// The repositories whose apps share one grant, such as the checkouts of a
/// workspace, named by their source directories and a label that a person
/// recognises in the grant file's name. A scope whose app names come from
/// its checkouts' folders, such as a workspace of several checkouts, also
/// names each checkout's source and the prefix of its app names, so the
/// grant of one folder layout never covers another.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GrantScope {
    /// The label, reduced to letters, digits and hyphens.
    label: String,
    /// The source directories, sorted and without repeats.
    paths: Vec<PathBuf>,
    /// Each checkout's source directory and the prefix of its app names,
    /// sorted and without repeats, or none when the app names do not come
    /// from the checkouts' folders.
    checkouts: Vec<(PathBuf, String)>,
}

impl GrantScope {
    /// Returns the scope of the repositories at `paths`, in any order, with
    /// `label`, such as the repository's folder name. Every character of
    /// the label other than an ASCII letter, a digit or a hyphen becomes a
    /// hyphen, and a label longer than 48 bytes is cut.
    #[must_use]
    pub fn new(label: &str, paths: impl IntoIterator<Item = PathBuf>) -> Self {
        let mut label: String = label
            .chars()
            .map(|character| {
                if character.is_ascii_alphanumeric() || character == '-' {
                    character
                } else {
                    '-'
                }
            })
            .collect();
        label.truncate(MOST_LABEL_BYTES);
        if label.is_empty() {
            label.push_str("scope");
        }
        let paths: BTreeSet<PathBuf> = paths.into_iter().collect();
        Self {
            label,
            paths: paths.into_iter().collect(),
            checkouts: Vec::new(),
        }
    }

    /// Returns this scope with `checkouts`, in any order: each checkout's
    /// source directory and the prefix that its app names carry, such as
    /// the prefix of its folder. A scope with checkouts names another grant
    /// file than the same scope without them, and an empty list leaves the
    /// scope as it was.
    #[must_use]
    pub fn with_checkouts(
        mut self,
        checkouts: impl IntoIterator<Item = (PathBuf, String)>,
    ) -> Self {
        let checkouts: BTreeSet<(PathBuf, String)> = checkouts.into_iter().collect();
        self.checkouts = checkouts.into_iter().collect();
        self
    }

    /// Returns the label as it appears in the grant file's name.
    #[must_use]
    pub fn label(&self) -> &str {
        &self.label
    }

    /// Returns the source directories, sorted.
    #[must_use]
    pub fn paths(&self) -> &[PathBuf] {
        &self.paths
    }

    /// Returns each checkout's source directory and the prefix of its app
    /// names, sorted, or none for a scope without checkouts.
    #[must_use]
    pub fn checkouts(&self) -> &[(PathBuf, String)] {
        &self.checkouts
    }

    /// Returns the grant file's name without its extension:
    /// `<label>-<16 hex digits of the SHA-256 of the paths>`. Each path is
    /// hashed with a zero byte after it. A scope with checkouts then hashes
    /// one more zero byte and each checkout's source and prefix, each with
    /// a zero byte after it. A scope without checkouts hashes what every
    /// earlier phase hashed, so its file keeps its name. Its paths are
    /// sorted and hold no repeat, so only its first path can be empty, and
    /// its bytes never hold two zero bytes in a row after the first byte,
    /// which the bytes of a scope with checkouts do.
    fn stem(&self) -> String {
        let mut hasher = Sha256::new();
        for path in &self.paths {
            hasher.update(path.as_os_str().as_encoded_bytes());
            hasher.update([0]);
        }
        if !self.checkouts.is_empty() {
            hasher.update([0]);
            for (source, prefix) in &self.checkouts {
                hasher.update(source.as_os_str().as_encoded_bytes());
                hasher.update([0]);
                hasher.update(prefix.as_bytes());
                hasher.update([0]);
            }
        }
        let digest = hasher.finalize();
        let mut stem = format!("{}-", self.label);
        for byte in digest.iter().take(8) {
            let _ = write!(stem, "{byte:02x}");
        }
        stem
    }
}

/// The checkout of an app in a scope with checkouts: the source directory
/// of the checkout whose file declares the app, or the workspace's own
/// manifest. A grant file writes it as `{"checkout": "<source>"}` or as
/// `"workspace"`.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[non_exhaustive]
pub enum GrantPlace {
    /// The checkout whose source directory is this path.
    Checkout(PathBuf),
    /// The workspace's own manifest.
    Workspace,
}

/// Reports whether an entry whose checkout is `granted` covers a request
/// whose checkout is `requested`. In a scope with checkouts, which
/// `placed` says, it covers the request only when both name the same
/// checkout. In a scope without checkouts the checkouts are not compared.
fn same_place(placed: bool, granted: Option<&GrantPlace>, requested: Option<&GrantPlace>) -> bool {
    !placed || granted.is_some_and(|granted| Some(granted) == requested)
}

/// Returns the failure of the grant file `path` of `scope` when its entry
/// names the checkout `from` and `scope` has no such checkout. A scope
/// without checkouts holds no entry that names one.
fn check_place(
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

    /// Returns what `requested` asks for beyond this grant, or `None` when
    /// this grant covers it. An unsandboxed grant covers every request.
    fn beyond(&self, requested: &Self) -> Option<Asked> {
        match (self, requested) {
            (Self::Unsandboxed, _) => None,
            (Self::Sandboxed(_), Self::Unsandboxed) => Some(Asked::Unsandboxed),
            (Self::Sandboxed(granted), Self::Sandboxed(requested)) => {
                let more = Permissions {
                    write: difference(&requested.write, &granted.write),
                    listen: difference(&requested.listen, &granted.listen),
                    connect: difference(&requested.connect, &granted.connect),
                    secrets: difference(&requested.secrets, &granted.secrets),
                };
                (more != Permissions::default()).then_some(Asked::More(more))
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

/// Returns the entries of `requested` that `granted` lacks.
fn difference<T: Ord + Clone>(requested: &BTreeSet<T>, granted: &BTreeSet<T>) -> BTreeSet<T> {
    requested.difference(granted).cloned().collect()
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

/// What one app asks a grant for, and the checkout of the app, which a
/// scope with checkouts compares with the checkout that its entry names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GrantRequest {
    /// What the app asks for.
    grant: Grant,
    /// The checkout of the app, or `None` when the host knows none.
    from: Option<GrantPlace>,
}

impl GrantRequest {
    /// Returns the request of an app that asks for `grant` and whose
    /// checkout is `from`.
    #[must_use]
    pub const fn new(grant: Grant, from: Option<GrantPlace>) -> Self {
        Self { grant, from }
    }
}

impl From<Grant> for GrantRequest {
    /// Returns the request of `grant` from no checkout, as an app of a
    /// scope without checkouts asks.
    fn from(grant: Grant) -> Self {
        Self::new(grant, None)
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

    /// Returns what `requested` asks for beyond these grants, by app. An app
    /// asks for more when its request holds an entry that its grant lacks,
    /// when it would run outside the sandbox and its grant is sandboxed, or
    /// when it has no grant. In a scope with checkouts an entry covers a
    /// request only from the checkout that it names, so a request from
    /// another checkout, or an entry that names none, asks for all of the
    /// request as a new unit. A request that stays the same or shrinks asks
    /// for nothing. It writes nothing.
    #[must_use]
    pub fn growth(&self, requested: &BTreeMap<AppName, GrantRequest>) -> Growth {
        let mut growth = Growth::default();
        for (app, request) in requested {
            let asked = match self.entry_from(app, request.from.as_ref()) {
                None => Some(Asked::New(request.grant.clone())),
                Some(entry) => entry.grant.beyond(&request.grant),
            };
            if let Some(asked) = asked {
                growth.apps.insert(app.clone(), asked);
                if let Some(from) = &request.from {
                    growth.places.insert(app.clone(), from.clone());
                }
            }
        }
        growth
    }
}

/// What one app asks for beyond its grant.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Asked {
    /// The app has no grant, and asks for all of this.
    New(Grant),
    /// The app's grant is sandboxed, and the app would run outside the
    /// sandbox.
    Unsandboxed,
    /// The app asks for these entries beyond its sandboxed grant.
    More(Permissions),
}

impl Asked {
    /// Returns the plain words of each thing the app asks for, such as
    /// `write to "target" in its checkout`.
    fn asks(&self) -> Vec<String> {
        match self {
            Self::New(Grant::Unsandboxed) | Self::Unsandboxed => {
                vec!["run outside the sandbox, with everything your account can reach".to_owned()]
            }
            Self::New(Grant::Sandboxed(permissions)) if *permissions == Permissions::default() => {
                vec![
                    "run in the sandbox, writing only its own state and temporary directories"
                        .to_owned(),
                ]
            }
            Self::New(Grant::Sandboxed(permissions)) | Self::More(permissions) => {
                let mut asks = Vec::new();
                for path in permissions.write.iter().filter(|path| *path != STATE) {
                    if Path::new(path).is_absolute() {
                        asks.push(format!("write to {}", quoted::quoted(path)));
                    } else {
                        asks.push(format!("write to {} in its checkout", quoted::quoted(path)));
                    }
                }
                asks.extend(
                    permissions
                        .listen
                        .iter()
                        .map(|port| format!("listen on the port {port}")),
                );
                asks.extend(
                    permissions
                        .connect
                        .iter()
                        .map(|target| format!("connect to {target}")),
                );
                asks.extend(
                    permissions
                        .secrets
                        .iter()
                        .map(|name| format!("receive the secret {name}")),
                );
                asks
            }
        }
    }

    /// Returns what this and `other` ask for together. Both compare the
    /// same app with one grant, so both are new or both are not; a new
    /// app's union stays new.
    fn union(self, other: &Self) -> Self {
        let new = matches!(self, Self::New(_)) || matches!(other, Self::New(_));
        let grant = |asked: &Self| match asked {
            Self::New(grant) => grant.clone(),
            Self::Unsandboxed => Grant::Unsandboxed,
            Self::More(more) => Grant::Sandboxed(more.clone()),
        };
        let both = grant(&self).with(other);
        match both {
            _ if new => Self::New(both),
            Grant::Unsandboxed => Self::Unsandboxed,
            Grant::Sandboxed(more) => Self::More(more),
        }
    }

    /// Returns how the app's heading describes it: `a new unit`, or `more
    /// than it was granted`.
    const fn heading(&self) -> &'static str {
        match self {
            Self::New(_) => "a new unit",
            Self::Unsandboxed | Self::More(_) => "more than it was granted",
        }
    }
}

/// What the apps of one request ask for beyond their grants, by app.
/// [`Grants::growth`] returns it, and [`Phase::grant`](crate::Phase::grant)
/// adds it to the grant.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Growth {
    /// What each app asks for.
    apps: BTreeMap<AppName, Asked>,
    /// The checkout of each app of `apps` whose request named one.
    places: BTreeMap<AppName, GrantPlace>,
}

impl Growth {
    /// Reports whether no app asks for more.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.apps.is_empty()
    }

    /// Returns what each app asks for, in name order.
    pub fn apps(&self) -> impl Iterator<Item = (&AppName, &Asked)> {
        self.apps.iter()
    }

    /// Adds what `other` asks for, such as the growth of another workspace
    /// of the same repositories, so each app asks for what either asked
    /// for. An app that either would run outside the sandbox asks for that.
    /// An app that this growth and `other` ask for from different
    /// checkouts keeps this growth's ask, so a grant of the merged growth
    /// leaves the other checkout's app to ask again.
    pub fn merge(&mut self, other: &Self) {
        for (app, asked) in &other.apps {
            let from = other.places.get(app);
            let merged = match self.apps.remove(app) {
                None => {
                    if let Some(from) = from {
                        self.places.insert(app.clone(), from.clone());
                    }
                    asked.clone()
                }
                Some(mine) if self.places.get(app) == from => mine.union(asked),
                Some(mine) => mine,
            };
            self.apps.insert(app.clone(), merged);
        }
    }

    /// Returns how many apps would run outside the sandbox if this growth
    /// were granted.
    #[must_use]
    pub fn unsandboxed(&self) -> usize {
        self.apps
            .values()
            .filter(|asked| matches!(asked, Asked::New(Grant::Unsandboxed) | Asked::Unsandboxed))
            .count()
    }

    /// Returns the plain words that a question and a refusal print: for
    /// each app, a line that names it and says whether it is new, then a
    /// line for each thing it asks for. The lines show no hash.
    ///
    /// ```text
    ///   api, a new unit:
    ///     write to "target" in its checkout
    ///     listen on the port api
    ///   web, more than it was granted:
    ///     write to "/tmp/cache"
    /// ```
    #[must_use]
    pub fn lines(&self) -> Vec<String> {
        let mut lines = Vec::new();
        for (app, asked) in &self.apps {
            lines.push(format!("  {app}, {}:", asked.heading()));
            lines.extend(asked.asks().into_iter().map(|ask| format!("    {ask}")));
        }
        lines
    }

    /// Returns one sentence for each app, such as `api, a new unit, asks
    /// to write to "target" in its checkout and listen on the port api`, for
    /// a refusal that prints on one line.
    #[must_use]
    pub fn sentences(&self) -> Vec<String> {
        self.apps
            .iter()
            .map(|(app, asked)| {
                format!(
                    "{app}, {}, asks to {}",
                    asked.heading(),
                    asked.asks().join(" and ")
                )
            })
            .collect()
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
struct CheckoutRecord {
    /// The checkout's source directory.
    source: PathBuf,
    /// The prefix of the checkout's app names.
    prefix: String,
}

/// Returns the checkouts of `scope` as a grant file holds them.
fn checkout_records(scope: &GrantScope) -> Vec<CheckoutRecord> {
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
fn check_scope(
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
fn path(state_dir: &Path, scope: &GrantScope) -> PathBuf {
    state_dir
        .join(GRANTS_DIR)
        .join(format!("{}.json", scope.stem()))
}

/// Returns the grants of `scope` under `state_dir`, or `None` when it has
/// no file.
///
/// # Errors
///
/// Returns [`PhaseError::GrantsUnreadable`] when the file cannot be read or
/// is no grant file of `scope`, and [`PhaseError::NewerGrants`] when a
/// newer phase wrote it.
pub(crate) fn read(state_dir: &Path, scope: &GrantScope) -> Result<Option<Grants>, PhaseError> {
    let path = path(state_dir, scope);
    let Some(bytes) = read_versioned(&path, SCHEMA_PREFIX, GRANTS_VERSION)? else {
        return Ok(None);
    };
    let record: GrantsRecord =
        serde_json::from_slice(&bytes).map_err(|error| unreadable(&path, error.to_string()))?;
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
fn unreadable(path: &Path, reason: String) -> PhaseError {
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
fn read_versioned(path: &Path, prefix: &str, version: u32) -> Result<Option<Vec<u8>>, PhaseError> {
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
        serde_json::from_slice(&bytes).map_err(|error| unreadable(path, error.to_string()))?;
    let found = versioned
        .schema
        .strip_prefix(prefix)
        .and_then(|version| version.parse::<u32>().ok())
        .ok_or_else(|| {
            unreadable(
                path,
                format!("its schema {:?} is no grant file", versioned.schema),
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
        // An entry of another checkout is replaced, and a scope without
        // checkouts names none.
        let from = growth.places.get(app).filter(|_| grants.placed).cloned();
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

/// What [`Phase::revoke`](crate::Phase::revoke) removed of one scope.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Revoked {
    /// Whether a permission grant file was removed.
    pub permissions: bool,
    /// Whether a secret grant file was removed.
    pub secrets: bool,
}

/// Removes the permission grant of `scope` under `state_dir`, while it
/// holds that file's lock, then the secret grant, while it holds that
/// file's lock, each waiting at most `wait`, and syncs the directory after
/// each removal. A file that does not exist is left absent. A crash
/// between the two removals leaves the secret grant, which the next revoke
/// removes.
///
/// # Errors
///
/// Returns [`PhaseError::GrantsBusy`] when another grant holds a lock for
/// all of `wait`, and [`PhaseError::StateUnwritable`] when a file cannot
/// be removed or the directory cannot be synced.
pub(crate) fn revoke(
    state_dir: &Path,
    scope: &GrantScope,
    wait: Duration,
) -> Result<Revoked, PhaseError> {
    let dir = state_dir.join(GRANTS_DIR);
    let permissions = remove_locked(
        &path(state_dir, scope),
        &dir.join(format!("{}.lock", scope.stem())),
        wait,
    )?;
    let secrets = remove_locked(
        &secrets_path(state_dir, scope),
        &dir.join(format!("{}.{SECRETS_EXTENSION}.lock", scope.stem())),
        wait,
    )?;
    Ok(Revoked {
        permissions,
        secrets,
    })
}

/// Reports whether `scope` under `state_dir` holds a permission grant or a
/// secret grant file. It takes no lock and writes nothing, so a grant that
/// another process writes or removes meanwhile may be missed. A file whose
/// presence cannot be read counts as held, so the caller still asks.
pub(crate) fn holds(state_dir: &Path, scope: &GrantScope) -> bool {
    [path(state_dir, scope), secrets_path(state_dir, scope)]
        .iter()
        .any(|file| {
            !matches!(
                file.symlink_metadata(),
                Err(error) if error.kind() == io::ErrorKind::NotFound
            )
        })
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
