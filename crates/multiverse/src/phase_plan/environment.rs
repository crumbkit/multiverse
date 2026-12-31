//! The variables of an app's process: the names that the plan of a host
//! process or a task declares, and the source that gives phase the value of
//! each variable of every app.

use std::borrow::Borrow;
use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::process::Command;
use std::time::{Instant, SystemTime};

use phase::{
    AppName, AppliedEnvironment, EnvironmentError, EnvironmentSource, ProcessName, ProcessPlan,
};

use super::PASSED_THROUGH;
use super::digest::keyed_digest;
use crate::redacted::{ExposeSecret, Redacted};

/// Names in `process` every variable that it receives: those of `vars`,
/// which have values, those of `secrets`, and each one of
/// [`PASSED_THROUGH`].
///
/// Each passed-through variable that is not in `set`, the variables that
/// mxv or the manifest sets, is optional, so the plan names the same
/// variables whatever the caller's environment holds, and the source leaves
/// out those it lacks. Each secret is optional in the plan too, so a build,
/// `exec` or task, which receives no secret, starts without it, and `up`
/// leaves out a unit whose required secret has no value before phase starts
/// it.
pub(super) fn name_variables<Name: Borrow<str> + Ord>(
    process: &mut ProcessPlan,
    vars: &BTreeMap<String, Redacted>,
    set: &BTreeSet<Name>,
    secrets: &[String],
) {
    process.optional_env = PASSED_THROUGH
        .iter()
        .filter(|name| !set.contains(**name))
        .map(|name| (*name).to_owned())
        .chain(secrets.iter().cloned())
        .collect();
    process.env = vars.keys().chain(&process.optional_env).cloned().collect();
}

/// The environment source of a workspace's plan, which holds the value of
/// each variable that the plan names for each app. Each value comes from
/// the manifest, the port ledger, the caller's environment or the
/// workspace's service secret. The secret itself and each postgres role's
/// password derived from it are secrets, so every value stays
/// [`Redacted`] and the digest is keyed HMAC-SHA256.
#[derive(Clone, Default)]
pub(crate) struct ManifestEnvironment {
    /// The variables of each app's process, in name order.
    pub(super) values: BTreeMap<AppName, Vec<(String, Redacted)>>,
    /// The values that phase compares for each host process, in name order,
    /// as the `compared` module returns them. An app that this map lacks
    /// compares none.
    pub(super) compared: BTreeMap<AppName, Vec<(String, Redacted)>>,
    /// Each value that mxv knows to be secret, of any app: the workspace's
    /// service secret, the passwords that derive from it, and each provided
    /// value that starmap holds as a secret. mxv masks them in the lines that
    /// it quotes from a unit's log.
    pub(crate) hidden: Vec<Redacted>,
}

impl EnvironmentSource for ManifestEnvironment {
    fn resolve(
        &self,
        app: &AppName,
        _process: &ProcessName,
        _deadline: Instant,
    ) -> Result<Box<dyn AppliedEnvironment>, EnvironmentError> {
        Ok(Box::new(Applied {
            vars: self.values.get(app).cloned().unwrap_or_default(),
        }))
    }

    /// Returns the values that phase compares, which hold no secret, not
    /// even the workspace's own.
    fn resolve_compared(
        &self,
        app: &AppName,
        _process: &ProcessName,
        _deadline: Instant,
    ) -> Result<Box<dyn AppliedEnvironment>, EnvironmentError> {
        Ok(Box::new(Applied {
            vars: self.compared.get(app).cloned().unwrap_or_default(),
        }))
    }
}

/// The resolved variables of one process.
struct Applied {
    /// The variables, in name order.
    vars: Vec<(String, Redacted)>,
}

impl AppliedEnvironment for Applied {
    fn names(&self) -> BTreeSet<String> {
        self.vars.iter().map(|(name, _)| name.clone()).collect()
    }

    fn expires_at(&self) -> Option<SystemTime> {
        None
    }

    fn digest(&self, key: &[u8; 32]) -> [u8; 32] {
        keyed_digest(key, &self.vars)
    }

    fn apply_as(&self, command: &mut Command, reference: &dyn Fn(&str) -> Option<String>) {
        for (name, value) in &self.vars {
            if let Some(reference) = reference(name) {
                command.env(reference, value.expose_secret());
            }
        }
    }

    fn write_value(&self, name: &str, out: &mut dyn io::Write) -> io::Result<()> {
        let (_, value) = self
            .vars
            .iter()
            .find(|(known, _)| known == name)
            .ok_or(io::ErrorKind::NotFound)?;
        out.write_all(value.expose_secret().as_bytes())
    }
}
