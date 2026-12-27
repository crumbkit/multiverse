//! Reads the secrets of a start before its first build. `refresh` compares and
//! reads again what changed until the start.
//!
//! The values are held in memory only, in the [`ReadSecrets`] that a
//! [`BuildsPassed`] carries to [`Runs::up`]. A build receives none of them. A
//! build that fails or is interrupted drops them, and the end of mxv does too.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use phase::{AppName, SecretGrants, SecretRead, SecretRequest, WorkspaceId};

use super::{BeforeBuilds, Starting};
use crate::manifest::Manifest;
use crate::phase_plan::Built;
use crate::phase_plan::secrets::{
    Allowed, HostReader, ReadAs, Resolved, SecretFailure, SecretValues, UnitSecrets, Unlock,
};
use crate::record::Workspace;
use crate::runs::phased::grants::place_of;
use crate::runs::phased::selection::startable;
use crate::runs::phased::{app, grant_scope};
use crate::runs::{ProcessNote, Runs};

/// What a command read of its units' secrets.
#[derive(Debug)]
pub(in crate::runs::phased) struct ReadSecrets {
    /// The values of each unit that was read.
    pub(in crate::runs::phased) values: SecretValues,
    /// What each of those units declared and was granted at the read.
    pub(super) read_as: BTreeMap<AppName, ReadAs>,
    /// A warning for each variable that fell back, under its unit.
    pub(in crate::runs::phased) notes: BTreeMap<String, Vec<ProcessNote>>,
    /// The apps whose secrets were not read because phase leaves them
    /// running, each with one secret variable it declares.
    pub(in crate::runs::phased) unread: BTreeMap<AppName, String>,
    /// The command's wait for the unlock, which a later read continues.
    unlock: Unlock,
}

impl ReadSecrets {
    /// Returns the secrets of a command that read none yet, whose units
    /// together wait `wait` for the unlock.
    pub(super) const fn none(wait: Duration) -> Self {
        Self {
            values: SecretValues::none(),
            read_as: BTreeMap::new(),
            notes: BTreeMap::new(),
            unread: BTreeMap::new(),
            unlock: Unlock::new(wait),
        }
    }

    /// Notes that phase leaves `app` running, whose secrets are `secrets`, so
    /// that nothing reads them.
    pub(super) fn leave_unread(&mut self, app: AppName, secrets: &UnitSecrets) {
        if let Some(variable) = secrets.names().next() {
            self.unread.insert(app, variable.to_owned());
        }
    }

    /// Drops what was read of each unit that `starts` leaves out.
    pub(super) fn keep(&mut self, starts: &[AppName]) {
        self.values.keep(starts);
        self.read_as.retain(|app, _| starts.contains(app));
        self.notes
            .retain(|unit, _| starts.iter().any(|app| app.as_str() == unit));
    }
}

/// The start that a command makes, whose secrets are read.
pub(in crate::runs::phased) struct Reading<'a> {
    /// The workspace.
    pub(in crate::runs::phased) workspace: &'a Workspace,
    /// Its stable id.
    pub(in crate::runs::phased) id: &'a WorkspaceId,
    /// Its manifest.
    pub(in crate::runs::phased) manifest: &'a Manifest,
    /// The units that the command names, and whether it restarts them.
    pub(in crate::runs::phased) starting: &'a Starting<'a>,
    /// The selected units and their dependencies, in start order.
    pub(in crate::runs::phased) order: &'a [AppName],
}

/// A unit whose secrets are read.
pub(super) struct ToRead {
    /// The unit's app.
    pub(super) app: AppName,
    /// The unit's secrets.
    pub(super) secrets: UnitSecrets,
    /// The references of them that a person granted, and the values that an
    /// earlier read of the command gave.
    pub(super) allowed: Allowed,
}

impl Reading<'_> {
    /// Returns the units that the command builds and starts while it leaves out
    /// those of `withheld`.
    pub(super) fn startable(&self, withheld: &[SecretFailure]) -> Vec<AppName> {
        startable(self.manifest, self.starting.names, self.order, withheld)
    }
}

impl Runs {
    /// Reads into `read` the secret and generated variables of `units`, in
    /// start order, as [`Runs::read_units`] does, but for a unit whose app
    /// `left_alone` names, which `read` then names as unread. A unit that needs
    /// a reference is added to `withheld` when the secret grant file cannot be
    /// read.
    pub(super) fn read_secrets(
        &self,
        reading: &Reading<'_>,
        units: Vec<UnitSecrets>,
        left_alone: &BTreeSet<AppName>,
        read: &mut ReadSecrets,
        withheld: &mut Vec<SecretFailure>,
        tell: impl FnOnce(&BeforeBuilds<'_>),
    ) {
        let (scope, _) = grant_scope(reading.workspace, reading.id);
        let granted = self.phase.secrets_granted(&scope);
        let mut to_read = Vec::new();
        for secrets in units {
            let Some(app) = app(secrets.unit()) else {
                continue;
            };
            if left_alone.contains(&app) {
                read.leave_unread(app, &secrets);
                continue;
            }
            let granted = match &granted {
                Ok(granted) => granted_reads(reading, granted.as_ref(), &app, &secrets),
                Err(error) => {
                    let reason = format!("the secret grant file cannot be read: {error}");
                    if let Some(failure) = secrets.unreadable(&reason, reading.manifest) {
                        withheld.push(failure);
                        continue;
                    }
                    Vec::new()
                }
            };
            let allowed = Allowed {
                granted,
                ..Allowed::default()
            };
            to_read.push(ToRead {
                app,
                secrets,
                allowed,
            });
        }
        self.read_units(reading, to_read, read, withheld, tell);
    }

    /// Reads into `read` the secret and generated variables of `to_read`, in
    /// start order, but for the values that mxv holds. It first calls `tell`
    /// when it reads 1Password. A unit whose required secret cannot be read is
    /// added to `withheld`, and each variable that fell back adds a warning under
    /// its unit. A unit that no longer starts, because it or a unit that it
    /// depends on is withheld, is not read.
    pub(super) fn read_units(
        &self,
        reading: &Reading<'_>,
        to_read: Vec<ToRead>,
        read: &mut ReadSecrets,
        withheld: &mut Vec<SecretFailure>,
        tell: impl FnOnce(&BeforeBuilds<'_>),
    ) {
        let asking: Vec<&str> = to_read
            .iter()
            .filter(|unit| unit.secrets.asks_one_password(&unit.allowed))
            .map(|unit| unit.app.as_str())
            .collect();
        if let Some(wait) = read.unlock.wait()
            && !asking.is_empty()
        {
            tell(&BeforeBuilds::Unlocking {
                units: &asking,
                wait,
            });
        }
        let stores = self.stores.resolvers(&self.caller);
        let resolvers: Vec<&dyn starmap_resolve::Resolver> =
            stores.iter().map(AsRef::as_ref).collect();
        // One reader for every unit, so mxv runs `gh` or `aws` at most once
        // here for a host or profile that several units read.
        let host = HostReader::new(&self.caller);
        for unit in to_read {
            // The units are in start order, so `withheld` already names
            // each unit that this one depends on and that lacks a secret.
            if !reading.startable(withheld).contains(&unit.app) {
                continue;
            }
            let resolved = unit.secrets.resolve(
                reading.id,
                &resolvers,
                &host,
                &unit.allowed,
                &read.unlock,
                reading.manifest,
            );
            match resolved {
                Resolved::Ready {
                    values: found,
                    notes: fell_back,
                } => {
                    // A second read of the unit replaces what the first one
                    // found, its warnings included.
                    read.notes.insert(unit.app.as_str().to_owned(), fell_back);
                    let read_as = ReadAs::of(&unit.secrets, &unit.allowed.granted);
                    read.read_as.insert(unit.app.clone(), read_as);
                    read.values.insert(unit.app, found);
                }
                Resolved::Failed(failure) => withheld.push(failure),
            }
        }
        // A unit that was read and that only a withheld unit needs does not
        // start, so its values go at once.
        read.keep(&reading.startable(withheld));
    }

    /// Returns the units that phase leaves running while it starts `built` for
    /// `starting`: those that run and whose plan and compared values did not
    /// change, which phase finds out without a secret, without the ones that a
    /// restart stops first. When phase cannot say, it returns none, and every
    /// unit's secrets are read.
    pub(super) fn left_alone(&self, built: &Built, starting: &Starting<'_>) -> BTreeSet<AppName> {
        let mut left = self
            .phase
            .left_alone(&built.plan, &built.environment)
            .unwrap_or_default();
        if starting.restart {
            left.retain(|app| {
                !starting.names.is_empty()
                    && !starting.names.iter().any(|name| name == app.as_str())
            });
        }
        left
    }
}

/// Returns the references that the unit `secrets`, whose app is `app`, reads
/// and that a person granted, as `granted` says.
pub(super) fn granted_reads(
    reading: &Reading<'_>,
    granted: Option<&SecretGrants>,
    app: &AppName,
    secrets: &UnitSecrets,
) -> Vec<SecretRead> {
    let reads = secrets.reads();
    let from = place_of(reading.workspace, reading.manifest, secrets.unit());
    let requested = BTreeMap::from([(app.clone(), SecretRequest::new(reads.clone(), from))]);
    let missing = granted
        .map_or_else(|| requested.clone(), |granted| granted.missing(&requested))
        .remove(app)
        .unwrap_or_default();
    reads
        .into_iter()
        .filter(|read| !missing.reads().contains(read))
        .collect()
}

#[cfg(test)]
mod tests;
