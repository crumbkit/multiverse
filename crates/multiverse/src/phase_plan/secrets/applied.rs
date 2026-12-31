//! Gives a process its secret values, beside the manifest's own, when
//! phase starts it.

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::process::Command;
use std::time::{Instant, SystemTime};

use phase::{AppName, AppliedEnvironment, EnvironmentError, EnvironmentSource, ProcessName};
use sha2::{Digest as _, Sha256};
use starmap::Secret;

use crate::masks::Masks;
use crate::phase_plan::ManifestEnvironment;
use crate::redacted::Redacted;

/// The values of each unit's secret variables, which [`WithSecrets`]
/// gives phase when it starts the unit. They live only in memory, and each
/// is zeroed when it is dropped.
#[derive(Debug, Default)]
pub(crate) struct SecretValues {
    /// The values of each app, by variable name.
    values: BTreeMap<AppName, Vec<(String, Secret)>>,
}

impl SecretValues {
    /// Returns no value of any app.
    pub(crate) const fn none() -> Self {
        Self {
            values: BTreeMap::new(),
        }
    }

    /// Keeps `values` for `app`.
    pub(crate) fn insert(&mut self, app: AppName, values: Vec<(String, Secret)>) {
        self.values.insert(app, values);
    }

    /// Returns the values of `app`, or `None` when it has none.
    pub(crate) fn of_mut(&mut self, app: &AppName) -> Option<&mut Vec<(String, Secret)>> {
        self.values.get_mut(app)
    }

    /// Returns the values of `app`, or none.
    pub(crate) fn of(&self, app: &AppName) -> &[(String, Secret)] {
        self.values.get(app).map_or(&[], Vec::as_slice)
    }

    /// Returns every value of every app.
    fn every(&self) -> impl Iterator<Item = Redacted> {
        self.values
            .values()
            .flatten()
            .map(|(_, secret)| Redacted::new(secret.expose().to_owned()))
    }

    /// Drops the values of each app that `starts` leaves out.
    pub(crate) fn keep(&mut self, starts: &[AppName]) {
        self.values.retain(|app, _| starts.contains(app));
    }
}

/// The environment source of `up`: the manifest's values of each process,
/// with the values of its secret variables added.
pub(crate) struct WithSecrets<'a> {
    /// The manifest's values.
    pub(crate) manifest: &'a ManifestEnvironment,
    /// The secrets.
    pub(crate) secrets: &'a SecretValues,
    /// The apps whose secrets mxv did not read, because phase was to leave
    /// them running, each with one secret variable it declares. phase
    /// resolves an environment for such an app only when its process ended
    /// after mxv asked, and then the app is refused, so that `up` fails and
    /// the next `up` reads its secrets.
    pub(crate) unread: &'a BTreeMap<AppName, String>,
}

impl WithSecrets<'_> {
    /// Returns the masks of every value that mxv knows to be secret, of any
    /// app.
    pub(crate) fn masks(&self) -> Masks {
        Masks::of(
            self.secrets
                .every()
                .chain(self.manifest.hidden.iter().cloned()),
        )
    }
}

impl EnvironmentSource for WithSecrets<'_> {
    fn resolve(
        &self,
        app: &AppName,
        process: &ProcessName,
        deadline: Instant,
    ) -> Result<Box<dyn AppliedEnvironment>, EnvironmentError> {
        if let Some(variable) = self.unread.get(app) {
            return Err(EnvironmentError::new(
                variable.clone(),
                "mxv".to_owned(),
                format!(
                    "mxv read no secret of {app}, because it was running when `up` began; run `mxv up` again to read them"
                )
                .into(),
            ));
        }
        let base = self.manifest.resolve(app, process, deadline)?;
        let secrets = self
            .secrets
            .values
            .get(app)
            .map(|values| {
                values
                    .iter()
                    .map(|(name, secret)| (name.clone(), secret.duplicate()))
                    .collect()
            })
            .unwrap_or_default();
        Ok(Box::new(AppliedSecrets { base, secrets }))
    }

    /// Returns the manifest's compared values. It adds no secret, and it
    /// answers for an app whose secrets mxv did not read, so phase can tell
    /// that such an app runs on unchanged.
    fn resolve_compared(
        &self,
        app: &AppName,
        process: &ProcessName,
        deadline: Instant,
    ) -> Result<Box<dyn AppliedEnvironment>, EnvironmentError> {
        self.manifest.resolve_compared(app, process, deadline)
    }
}

/// The resolved variables of one process with its secrets.
struct AppliedSecrets {
    /// The manifest's values.
    base: Box<dyn AppliedEnvironment>,
    /// The secrets, by variable name, which replace a manifest value of the
    /// same name.
    secrets: Vec<(String, Secret)>,
}

impl AppliedSecrets {
    /// Returns the secret `name`, if the process has one.
    fn secret(&self, name: &str) -> Option<&Secret> {
        self.secrets
            .iter()
            .find(|(known, _)| known == name)
            .map(|(_, secret)| secret)
    }
}

impl AppliedEnvironment for AppliedSecrets {
    fn names(&self) -> BTreeSet<String> {
        let mut names = self.base.names();
        names.extend(self.secrets.iter().map(|(name, _)| name.clone()));
        names
    }

    fn expires_at(&self) -> Option<SystemTime> {
        self.base.expires_at()
    }

    /// Returns SHA-256 over `key`, the manifest values' own digest under
    /// `key`, and each secret's name and value, each followed by a zero
    /// byte.
    fn digest(&self, key: &[u8; 32]) -> [u8; 32] {
        let mut hasher = Sha256::new();
        hasher.update(key);
        hasher.update(self.base.digest(key));
        for (name, secret) in &self.secrets {
            hasher.update(name.as_bytes());
            hasher.update([0]);
            hasher.update(secret.expose().as_bytes());
            hasher.update([0]);
        }
        hasher.finalize().into()
    }

    fn apply_as(&self, command: &mut Command, reference: &dyn Fn(&str) -> Option<String>) {
        self.base.apply_as(command, &|name| {
            if self.secret(name).is_some() {
                None
            } else {
                reference(name)
            }
        });
        for (name, secret) in &self.secrets {
            if let Some(reference) = reference(name) {
                command.env(reference, secret.expose());
            }
        }
    }

    fn write_value(&self, name: &str, out: &mut dyn io::Write) -> io::Result<()> {
        match self.secret(name) {
            Some(secret) => out.write_all(secret.expose().as_bytes()),
            None => self.base.write_value(name, out),
        }
    }
}
