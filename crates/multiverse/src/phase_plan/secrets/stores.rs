//! Opens the stores that secrets are read from (1Password and the Keychain,
//! plus the test-only [`ScratchKeychain`]), refuses ungranted references
//! before they reach a store, and tracks the command's unlock wait and
//! stopped stores ([`Unlock`]).

use std::cell::Cell;
use std::collections::BTreeSet;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use phase::WorkspaceId;
use sha2::{Digest as _, Sha256};
use starmap::{Secret, SecretRef};
use starmap_resolve::{Keychain, Lookup, Resolver, SecretError, Slot, WorkspaceName};

use super::SECRET_WAIT;
use super::problem::keychain_refused;
use crate::clock;
use crate::error::Error;
use crate::phase_plan::CallerEnvironment;
use crate::store;

#[cfg(test)]
#[path = "scratch/tests.rs"]
mod scratch_tests;
#[cfg(test)]
#[path = "unlock/tests.rs"]
mod unlock_tests;

/// The program that reads 1Password references.
const OP: &str = "op";

/// The variables of mxv's own environment that tell `op` which account to
/// use or that it need not prompt, which starmap's agent reads. No unit's
/// process receives them.
const ONE_PASSWORD_VARIABLES: &[&str] = &["OP_ACCOUNT", "OP_SERVICE_ACCOUNT_TOKEN"];

/// The prefix of the variables that hold a session that `op signin`
/// printed.
const ONE_PASSWORD_SESSION: &str = "OP_SESSION_";

/// Reports whether `name` is a variable of mxv's environment that `op` and
/// starmap's agent read, which no unit's process receives.
pub(crate) fn reads_one_password(name: &str) -> bool {
    ONE_PASSWORD_VARIABLES.contains(&name) || name.starts_with(ONE_PASSWORD_SESSION)
}

/// A resolver that hands each lookup to `inner`, except a reference that
/// `allowed` lacks, which it refuses without reading, so an ungranted
/// reference never reaches a store, and one whose store `unlock` asks no
/// more.
pub(super) struct Guarded<'a> {
    /// The resolver that reads.
    pub(super) inner: &'a dyn Resolver,
    /// The references that a person granted.
    pub(super) allowed: &'a BTreeSet<&'a str>,
    /// The command's wait for the unlock, and the stores it asks no more.
    pub(super) unlock: &'a Unlock,
}

impl Guarded<'_> {
    /// Reports whether `lookup` names a reference that no person granted.
    fn refuses(&self, lookup: &Lookup<'_>) -> bool {
        match lookup {
            Lookup::Reference { reference, .. } => {
                !self.allowed.contains(reference_text(reference).as_str())
            }
            // mxv reads no reference for these, so they need no grant.
            Lookup::Generated { .. } | Lookup::Saved { .. } | _ => false,
        }
    }
}

/// Returns the text of `reference`, as the grant file writes it.
pub(super) fn reference_text(reference: &SecretRef) -> String {
    match reference {
        SecretRef::OnePassword(reference) => reference.to_string(),
        // starmap marks the reference non-exhaustive, and mxv grants no
        // reference of a store it does not know.
        _ => String::new(),
    }
}

impl Resolver for Guarded<'_> {
    fn prepare(&self, lookups: &[Lookup<'_>], deadline: Instant) {
        let allowed: Vec<Lookup<'_>> = lookups
            .iter()
            .filter(|lookup| !self.refuses(lookup) && self.unlock.refuses(lookup).is_none())
            .copied()
            .collect();
        let asked = allowed
            .iter()
            .any(|lookup| matches!(lookup, Lookup::Reference { .. }));
        let started = clock::now();
        self.inner.prepare(&allowed, deadline);
        if asked {
            let ended = clock::now();
            self.unlock.spent(ended.saturating_duration_since(started));
            if ended >= deadline {
                self.unlock.ran_out();
            }
        }
    }

    fn finish(&self) {
        self.inner.finish();
    }

    fn resolve(&self, lookup: Lookup<'_>, deadline: Instant) -> Result<Secret, SecretError> {
        if self.refuses(&lookup) {
            return Err(SecretError::Denied);
        }
        if let Some(refused) = self.unlock.refuses(&lookup) {
            return Err(refused);
        }
        let started = clock::now();
        let answer = self.inner.resolve(lookup, deadline);
        if matches!(lookup, Lookup::Reference { .. }) {
            let spent = clock::now().saturating_duration_since(started);
            self.unlock.spent(spent);
        }
        self.unlock.heard(&lookup, &answer);
        answer
    }
}

/// Returns the starmap workspace name that the Keychain keeps the values of
/// the workspace whose stable id is `id` under: `mxv-<id>`, so its service
/// is `starmap.mxv-<id>`. A starmap name starts with a letter, and a stable
/// id may start with a digit, so the name has the prefix.
pub(crate) fn keychain_workspace(id: &WorkspaceId) -> starmap_resolve::WorkspaceName {
    let app = starmap_resolve::AppName::of_dir(Path::new(&format!("mxv-{}", id.as_str())));
    starmap_resolve::WorkspaceName::from(&app)
}

/// Returns the app of the unit `unit` in its Keychain accounts. A unit
/// name that is already an app name is kept. Any other, such as `web_api`,
/// which starmap would write as `web-api`, gets a suffix of the first 8 hex
/// digits of the SHA-256 of the name, so units `web_api` and `web-api` of
/// one workspace keep separate values.
pub(crate) fn keychain_app(unit: &str) -> starmap_resolve::AppName {
    let app = starmap_resolve::AppName::of_dir(Path::new(unit));
    if app.as_str() == unit {
        return app;
    }
    let digest = Sha256::digest(unit.as_bytes());
    let suffix: String = digest
        .iter()
        .take(4)
        .map(|byte| format!("{byte:02x}"))
        .collect();
    starmap_resolve::AppName::of_dir(Path::new(&format!("{}-{suffix}", app.as_str())))
}

/// Returns the Keychain service of the workspace whose stable id is `id`.
#[must_use]
pub fn keychain_service(id: &WorkspaceId) -> String {
    format!("starmap.{}", keychain_workspace(id).as_str())
}

/// Deletes the Keychain items of the workspace whose stable id is `id`,
/// which `mxv remove` calls before it deletes the workspace's record and
/// `mxv remove --archived` calls before it deletes the archive's record,
/// and returns how many it deleted. `place` says which Keychain holds them:
/// the login Keychain, or the directory that a test names in its place. A
/// platform without a Keychain holds none.
///
/// # Errors
///
/// Returns [`Error::KeychainRefused`] when the Keychain refuses, such as
/// when it is locked or the person refuses its prompt. Some items may then
/// be gone, and a second call deletes the rest.
pub fn forget_keychain(place: &KeychainPlace, id: &WorkspaceId) -> Result<usize, Error> {
    let workspace = keychain_workspace(id);
    let forgotten = match place {
        KeychainPlace::Scratch(dir) => ScratchKeychain::new(dir).forget(&workspace),
        KeychainPlace::Login => Keychain::new().forget(&workspace),
    };
    match forgotten {
        Ok(count) => Ok(count),
        Err(SecretError::Unsupported) => Ok(0),
        Err(error) => Err(keychain_refused(id, &error)),
    }
}

/// Returns the resolver of generated values and saved secrets at `place`.
fn keychain_at(place: &KeychainPlace) -> Box<dyn Resolver> {
    match place {
        KeychainPlace::Scratch(dir) => Box::new(ScratchKeychain::new(dir)),
        KeychainPlace::Login => Box::new(Keychain::new()),
    }
}

/// The stores that `up` reads secrets from, built for each `up` from mxv's
/// environment. [`SecretStores::system`] reads 1Password through
/// starmap's agent and `op`, and keeps generated values in the Keychain
/// that its [`KeychainPlace`] names.
#[derive(Clone)]
pub(crate) struct SecretStores(std::sync::Arc<MakeResolvers>);

/// A function that builds the resolvers for the environment that mxv's
/// `main` read.
type MakeResolvers = dyn Fn(&CallerEnvironment) -> Vec<Box<dyn Resolver>> + Send + Sync;

impl std::fmt::Debug for SecretStores {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("SecretStores")
    }
}

impl Default for SecretStores {
    fn default() -> Self {
        Self::system(KeychainPlace::Login)
    }
}

impl SecretStores {
    /// Returns the stores of the machine: 1Password, read through
    /// starmap's agent when one runs and through `op` otherwise, and the
    /// Keychain at `place`.
    pub(crate) fn system(place: KeychainPlace) -> Self {
        Self(std::sync::Arc::new(move |caller| {
            vec![one_password(caller), keychain_at(&place)]
        }))
    }

    /// Returns stores whose resolvers `make` builds, so that a test reads none
    /// of the machine's.
    #[cfg(test)]
    pub(crate) fn of(make: impl Fn() -> Vec<Box<dyn Resolver>> + Send + Sync + 'static) -> Self {
        Self(std::sync::Arc::new(move |_| make()))
    }

    /// Returns the resolvers for `caller`, the environment that mxv's
    /// `main` read.
    pub(crate) fn resolvers(&self, caller: &CallerEnvironment) -> Vec<Box<dyn Resolver>> {
        (self.0)(caller)
    }
}

/// Returns the resolver of 1Password for `caller`: starmap's agent, which
/// keeps values that `op` read and reads a miss with `op`, when the `op`
/// program lies on the caller's `PATH`, `OP_ACCOUNT` names an account and
/// the agent's socket is the person's own, and otherwise `op` alone. The
/// agent is never started here, so a resolution that finds none reads
/// from `op`.
fn one_password(caller: &CallerEnvironment) -> Box<dyn Resolver> {
    let program = op_program(caller);
    agent(&program, caller).unwrap_or_else(|| Box::new(starmap_resolve::OnePassword::new(program)))
}

/// Returns the `op` that mxv runs: the first executable `op` in an
/// absolute directory of the caller's `PATH`, or, when there is none, an
/// absolute path that holds none, whose start fails as an `op` that is not
/// on `PATH` does. It never names the bare `op`, which a start would look
/// up through a relative directory of `PATH` too.
pub(in crate::phase_plan) fn op_program(caller: &CallerEnvironment) -> PathBuf {
    crate::host_binary::find_program(&caller.path_dirs(), OP)
        .unwrap_or_else(|| PathBuf::from(MISSING_OP))
}

/// The path that [`op_program`] gives when no `op` is found, which no
/// machine holds.
const MISSING_OP: &str = "/nonexistent/mxv-found-no-op/op";

/// Returns starmap's agent for `program` and `caller`, or `None` when it
/// cannot be used, as [`one_password`] says.
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn agent(program: &Path, caller: &CallerEnvironment) -> Option<Box<dyn Resolver>> {
    use starmap_resolve::agent::{Agent, AgentClient, AgentSocket, CacheScope};
    let scope = CacheScope::new(program.to_path_buf(), caller.one_password()).ok()?;
    let socket = AgentSocket::for_user().ok()?;
    Some(Box::new(Agent::new(AgentClient::new(socket), scope)))
}

/// Returns `None`, because starmap's agent runs only on macOS and Linux.
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn agent(_program: &Path, _caller: &CallerEnvironment) -> Option<Box<dyn Resolver>> {
    None
}

/// Where mxv keeps the generated values and saved secrets of each workspace.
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

/// The words, in lower case, that a failure of `op` holds when nobody unlocked
/// 1Password and starmap-resolve gives the failure no name of its own.
const UNANSWERED: [&str; 5] = [
    "dismiss",
    "signed in",
    "signed out",
    "sign in",
    "authorization timeout",
];

/// The least of the wait that a person can still use.
const LEAST: Duration = Duration::from_secs(1);

/// Why a command asks a store no more.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stop {
    /// The store is locked.
    Locked,
    /// A person refused the store's prompt.
    Denied,
    /// The store did not answer in time.
    Deadline,
    /// `op` failed with one of the words of [`UNANSWERED`].
    Unclear,
}

impl Stop {
    /// Returns the stop that `error` brings, or `None` when another read can
    /// still succeed.
    fn of(error: &SecretError) -> Option<Self> {
        match error {
            SecretError::Locked => Some(Self::Locked),
            SecretError::Denied => Some(Self::Denied),
            SecretError::Deadline => Some(Self::Deadline),
            SecretError::Program(error) => {
                let text = error.to_string().to_lowercase();
                let unanswered = UNANSWERED.iter().any(|words| text.contains(words));
                unanswered.then_some(Self::Unclear)
            }
            SecretError::NotFound | SecretError::Unsupported | _ => None,
        }
    }

    /// Returns the error of a read that the stop refuses.
    fn error(self) -> SecretError {
        match self {
            Self::Locked => SecretError::Locked,
            Self::Denied => SecretError::Denied,
            Self::Deadline => SecretError::Deadline,
            Self::Unclear => SecretError::Program(io::Error::other(
                "mxv did not ask again, because an earlier read of this command failed",
            )),
        }
    }
}

/// The one wait of a command for 1Password's first answer, and the stores that
/// it asks no more. It holds no value.
#[derive(Debug)]
pub(crate) struct Unlock {
    /// How long the first answer of 1Password may take.
    wait: Duration,
    /// How much of that is left after the reads of 1Password so far.
    left: Cell<Duration>,
    /// Whether 1Password answered a read.
    answered: Cell<bool>,
    /// Why 1Password is asked no more.
    one_password: Cell<Option<Stop>>,
    /// Why the Keychain is asked no more.
    keychain: Cell<Option<Stop>>,
}

impl Unlock {
    /// Returns the wait of a command that read nothing yet, whose first answer
    /// of 1Password may take `wait`.
    pub(crate) const fn new(wait: Duration) -> Self {
        Self {
            wait,
            left: Cell::new(wait),
            answered: Cell::new(false),
            one_password: Cell::new(None),
            keychain: Cell::new(None),
        }
    }

    /// Returns how long the next read of 1Password may take, or `None` when
    /// the command asks it no more.
    pub(crate) fn wait(&self) -> Option<Duration> {
        if self.one_password.get().is_some() {
            None
        } else if self.answered.get() {
            Some(SECRET_WAIT)
        } else {
            Some(self.left.get()).filter(|left| *left >= LEAST)
        }
    }

    /// Returns the deadline of a unit that begins `now` to read its stores other
    /// than `gh` and `aws`.
    pub(super) fn deadline(&self, now: Instant, asks: bool) -> Instant {
        if !asks || self.answered.get() || self.one_password.get().is_some() {
            return now + SECRET_WAIT;
        }
        if self.left.get() < LEAST {
            self.one_password.set(Some(Stop::Deadline));
            return now + SECRET_WAIT;
        }
        now + self.left.get()
    }

    /// Takes `spent`, the time of one read of 1Password, from the wait.
    pub(super) fn spent(&self, spent: Duration) {
        self.left.set(self.left.get().saturating_sub(spent));
    }

    /// Returns why `lookup` is not read, when its store is asked no more.
    pub(super) fn refuses(&self, lookup: &Lookup<'_>) -> Option<SecretError> {
        self.stop_of(lookup)?.get().map(Stop::error)
    }

    /// Notes what the store of `lookup` answered.
    pub(super) fn heard(&self, lookup: &Lookup<'_>, answer: &Result<Secret, SecretError>) {
        let Some(stop) = self.stop_of(lookup) else {
            return;
        };
        if matches!(lookup, Lookup::Reference { .. })
            && matches!(answer, Ok(_) | Err(SecretError::NotFound))
        {
            self.answered.set(true);
        }
        if let Err(error) = answer
            && stop.get().is_none()
        {
            stop.set(Stop::of(error));
        }
    }

    /// Notes that 1Password used up the time of a unit while it read several
    /// references together, which reaches no single lookup.
    pub(super) fn ran_out(&self) {
        if self.one_password.get().is_none() {
            self.one_password.set(Some(Stop::Deadline));
        }
    }

    /// Returns why a reference that timed out has no value, when the reason is
    /// that nobody unlocked 1Password in time.
    pub(super) fn not_unlocked(&self) -> Option<String> {
        let unanswered = self.one_password.get() == Some(Stop::Deadline) && !self.answered.get();
        unanswered.then(|| format!("1Password was not unlocked within {}", spoken(self.wait)))
    }

    /// Returns the stop of the store that `lookup` reads.
    const fn stop_of(&self, lookup: &Lookup<'_>) -> Option<&Cell<Option<Stop>>> {
        match lookup {
            Lookup::Reference { .. } => Some(&self.one_password),
            Lookup::Generated { .. } | Lookup::Saved { .. } => Some(&self.keychain),
            _ => None,
        }
    }
}

/// Returns `wait` in words: whole minutes, such as `2 minutes`, and otherwise
/// seconds, such as `20 seconds`. A part of a second counts as a whole one.
#[must_use]
pub fn spoken(wait: Duration) -> String {
    let seconds = wait.as_millis().div_ceil(1000);
    let (count, unit) = if seconds >= 60 && seconds.is_multiple_of(60) {
        (seconds / 60, "minute")
    } else {
        (seconds, "second")
    };
    let plural = if count == 1 { "" } else { "s" };
    format!("{count} {unit}{plural}")
}
