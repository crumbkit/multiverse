//! Reads the secrets of a start before its first build, and what the builds
//! made stale after them.
//!
//! The values are held in memory only, in the [`ReadSecrets`] that a
//! [`BuildsPassed`] carries to [`Runs::up`]. A build receives none of them. A
//! build that fails or is interrupted drops them, and the end of mxv does too.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use phase::{AppName, SecretGrants, SecretRead, SecretRequest, WorkspaceId};

use super::{Admission, BeforeBuilds, BuildsPassed, Starting};
use crate::clock;
use crate::error::Error;
use crate::manifest::Manifest;
use crate::phase_plan::Built;
use crate::phase_plan::secrets::{
    HostReader, Resolved, SECRET_WAIT, SecretFailure, SecretValues, UnitSecrets, Unlock, renew,
};
use crate::record::Workspace;
use crate::runs::phased::grants::place_of;
use crate::runs::phased::selection::startable;
use crate::runs::phased::{app, grant_scope};
use crate::runs::{ProcessNote, Runs};
use crate::store::Store;

/// What a command read of its units' secrets.
#[derive(Debug)]
pub(in crate::runs::phased) struct ReadSecrets {
    /// The values of each unit that was read.
    pub(in crate::runs::phased) values: SecretValues,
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
            notes: BTreeMap::new(),
            unread: BTreeMap::new(),
            unlock: Unlock::new(wait),
        }
    }
}

/// The start that a command makes, whose secrets are read.
pub(super) struct Reading<'a> {
    /// The workspace.
    pub(super) workspace: &'a Workspace,
    /// Its stable id.
    pub(super) id: &'a WorkspaceId,
    /// Its manifest.
    pub(super) manifest: &'a Manifest,
    /// The units that the command names, and whether it restarts them.
    pub(super) starting: &'a Starting<'a>,
    /// The selected units and their dependencies, in start order.
    pub(super) order: &'a [AppName],
}

/// A unit whose secrets are read.
struct ToRead {
    /// The unit's app.
    app: AppName,
    /// The unit's secrets.
    secrets: UnitSecrets,
    /// The references of them that a person granted.
    allowed: Vec<SecretRead>,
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
    /// start order, but for a unit whose app `left_alone` names, which `read`
    /// then names as unread. It first calls `tell` when it reads 1Password. A
    /// unit whose required secret
    /// cannot be read is added to `withheld`, and each variable that fell back
    /// adds a warning under its unit. A unit that no longer starts, because it
    /// or a unit that it depends on is withheld, is not read.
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
                if let Some(variable) = secrets.names().next() {
                    read.unread.insert(app, variable.to_owned());
                }
                continue;
            }
            let allowed = match &granted {
                Ok(granted) => allowed(reading, granted.as_ref(), &app, &secrets),
                Err(error) => {
                    let reason = format!("the secret grant file cannot be read: {error}");
                    if let Some(failure) = secrets.unreadable(&reason, reading.manifest) {
                        withheld.push(failure);
                        continue;
                    }
                    Vec::new()
                }
            };
            to_read.push(ToRead {
                app,
                secrets,
                allowed,
            });
        }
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
                    if !fell_back.is_empty() {
                        let notes = read.notes.entry(unit.app.as_str().to_owned());
                        notes.or_default().extend(fell_back);
                    }
                    read.values.insert(unit.app, found);
                }
                Resolved::Failed(failure) => withheld.push(failure),
            }
        }
        // A unit that was read and that only a withheld unit needs does not
        // start, so its values go at once.
        read.values.keep(&reading.startable(withheld));
    }

    /// Returns the units that phase leaves running while it starts `built` for
    /// `starting`: those that run and did not change, without the ones that a
    /// restart stops first. When phase cannot say, it returns none, and every
    /// unit's secrets are read.
    pub(super) fn left_alone(&self, built: &Built, starting: &Starting<'_>) -> BTreeSet<AppName> {
        let mut left = self.phase.left_alone(&built.plan).unwrap_or_default();
        if starting.restart {
            left.retain(|app| {
                !starting.names.is_empty()
                    && !starting.names.iter().any(|name| name == app.as_str())
            });
        }
        left
    }

    /// Brings the secrets that `passed` carries up to date once its builds have
    /// ended, before anything stops or starts. A unit that ran when its secrets
    /// were to be read and that has ended since is read now, under what is left
    /// of the command's wait, and one that cannot be read joins the units that
    /// do not start. When a build ran, the credentials of each AWS profile are
    /// read again, because they expire, and the first ones stay when that
    /// fails.
    ///
    /// A host calls it while its own signal handling lets a signal end the
    /// program, because a person may have to unlock 1Password again. Without
    /// the call, [`Runs::up`] refuses a unit that ended meanwhile. `starting`
    /// is what [`Runs::build`] received.
    ///
    /// # Errors
    ///
    /// Returns [`Error::WrongLock`] when the lock that `passed` borrows is not
    /// the lock of `workspace`, the errors of [`Store::update`] and
    /// [`Runs::status`], and [`Error::NoFreePort`] when no port can be
    /// allocated.
    pub fn refresh_secrets(
        &self,
        passed: &mut BuildsPassed<'_>,
        store: &Store,
        workspace: &mut Workspace,
        manifest: &Manifest,
        starting: &Starting<'_>,
        admission: &mut dyn Admission,
    ) -> Result<(), Error> {
        passed.lock.check(&workspace.name)?;
        let Ok(selected) = manifest.selection(starting.names) else {
            // `up` names the unknown unit.
            return Ok(());
        };
        let BuildsPassed {
            secrets,
            withheld,
            built,
            ..
        } = passed;
        if secrets.unread.is_empty() && !*built {
            return Ok(());
        }
        let (id, plan) = self.prepared(store, workspace, manifest)?;
        let Ok(plan) = plan else {
            // `up` reports a plan that phase cannot run.
            return Ok(());
        };
        let reading = Reading {
            workspace,
            id: &id,
            manifest,
            starting,
            order: &selected.units,
        };
        let units = self.unit_secrets(workspace, &id, manifest, &reading.startable(withheld));
        let left = self.left_alone(&plan, starting);
        let (ended, others): (Vec<UnitSecrets>, Vec<UnitSecrets>) =
            units.into_iter().partition(|unit| {
                let app = app(unit.unit());
                app.is_some_and(|app| secrets.unread.contains_key(&app) && !left.contains(&app))
            });
        if *built {
            self.renew_profiles(&reading, &others, secrets);
        }
        if !ended.is_empty() {
            secrets
                .unread
                .retain(|app, _| !ended.iter().any(|unit| unit.unit() == app.as_str()));
            self.read_secrets(
                &reading,
                ended,
                &BTreeSet::new(),
                secrets,
                withheld,
                |told| admission.before_builds(told, false),
            );
        }
        Ok(())
    }

    /// Reads the AWS profiles of `units` again, and keeps the first credentials
    /// of a profile that gives none now, with a warning under the unit.
    fn renew_profiles(
        &self,
        reading: &Reading<'_>,
        units: &[UnitSecrets],
        secrets: &mut ReadSecrets,
    ) {
        let (scope, _) = grant_scope(reading.workspace, reading.id);
        let Ok(granted) = self.phase.secrets_granted(&scope) else {
            return;
        };
        let host = HostReader::new(&self.caller);
        for unit in units {
            let Some(app) = app(unit.unit()) else {
                continue;
            };
            if let Some(values) = secrets.values.of_mut(&app) {
                let allowed = allowed(reading, granted.as_ref(), &app, unit);
                let deadline = clock::now() + SECRET_WAIT;
                let kept = renew(unit, &host, &allowed, values, deadline);
                let notes = secrets.notes.entry(app.as_str().to_owned());
                notes.or_default().extend(kept);
            }
        }
    }
}

/// Returns the references that the unit `secrets`, whose app is `app`, reads
/// and that a person granted, as `granted` says.
fn allowed(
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
