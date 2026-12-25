//! Opens the stores that secrets are read from, 1Password and the
//! Keychain, and refuses a reference that no person granted before it
//! reaches one.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::Instant;

use phase::WorkspaceId;
use sha2::{Digest as _, Sha256};
use starmap::{Secret, SecretRef};
use starmap_resolve::{Keychain, Lookup, Resolver, SecretError};

use super::KeychainPlace;
use super::Unlock;
use super::problem::keychain_refused;
use super::scratch::ScratchKeychain;
use crate::clock;
use crate::error::Error;
use crate::phase_plan::CallerEnvironment;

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
