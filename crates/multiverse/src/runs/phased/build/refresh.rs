//! Compares the secrets that a start holds with what its units declare and what
//! a person granted, until the units start.
//!
//! The wait for the machine's limiter has no limit and the builds can take an
//! hour, and a restart then stops its units. Meanwhile a person can revoke an
//! approval, and a build or a person can change a starmap file.
//! [`Runs::refresh_secrets`] compares once the builds have ended, before
//! anything stops, and reads again what changed. [`Runs::up`] compares once more
//! right before phase starts the units, and reads nothing: it leaves out a unit
//! whose values may no longer be the ones that it declares.

use std::collections::BTreeSet;

use phase::AppName;

use super::read::{ReadSecrets, Reading, ToRead, granted_reads};
use super::secrets::{Checked, unapproved};
use super::{Admission, BeforeBuilds, BuildsPassed, Starting};
use crate::clock;
use crate::error::Error;
use crate::manifest::Manifest;
use crate::phase_plan::secrets::{
    Allowed, HostReader, ReadAs, SECRET_WAIT, SecretFailure, UnitSecrets, renew,
};
use crate::record::Workspace;
use crate::runs::phased::app;
use crate::runs::phased::grants::Granted;
use crate::runs::{ProcessNote, Runs};
use crate::store::Store;

impl Runs {
    /// Brings the secrets that `passed` carries up to date once its builds have
    /// ended, before anything stops or starts.
    ///
    /// It compares each unit's starmap file and approvals with those of the
    /// read. A unit that declares or may read something else has only that read
    /// again. When a required secret has no approval any more, or the new one
    /// has none, or it cannot be read, the unit joins those that do not start,
    /// and its values are dropped. A unit that ran when its secrets were to be
    /// read and that has ended since is read now, under what is left of the
    /// command's wait. When a build ran, the credentials of each AWS profile are
    /// read again, because they expire, and the first ones stay with a warning
    /// when that fails.
    ///
    /// A host calls it while its own signal handling lets a signal end the
    /// program, because a person may have to unlock 1Password again. Without
    /// the call, [`Runs::up`] refuses a unit that ended or changed meanwhile.
    /// `starting` is what [`Runs::build`] received.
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
        if secrets.unread.is_empty() && secrets.read_as.is_empty() && !*built {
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
        let left = self.left_alone(&plan, starting);
        let (same, changed) = self.compared(&reading, &left, secrets, withheld, admission)?;
        if *built {
            self.renew_profiles(&same, secrets);
        }
        self.read_units(&reading, changed, secrets, withheld, |told| {
            admission.before_builds(told, false);
        });
        Ok(())
    }

    /// Returns the units of `reading` whose held values still hold, and those
    /// that must be read, each with what it may read now. A unit of `left`,
    /// which phase leaves running, is in neither. A unit that lacks an approval
    /// or whose approvals cannot be read is added to `withheld`, and `admission`
    /// hears of each approval that is missing now and was not before.
    fn compared(
        &self,
        reading: &Reading<'_>,
        left: &BTreeSet<AppName>,
        secrets: &mut ReadSecrets,
        withheld: &mut Vec<SecretFailure>,
        admission: &mut dyn Admission,
    ) -> Result<(Vec<ToRead>, Vec<ToRead>), Error> {
        let mut starts = reading.startable(withheld);
        starts.retain(|app| !left.contains(app));
        let Checked {
            withheld: lacking,
            mut missing,
        } = self.secrets_checked(reading.workspace, reading.id, reading.manifest, &starts);
        let mut grants = Granted::new(self);
        let (mut same, mut changed) = (Vec::new(), Vec::new());
        for unit in self.declared_now(reading, &reading.startable(withheld)) {
            let Some(app) = app(unit.unit()) else {
                continue;
            };
            if left.contains(&app) {
                secrets.leave_unread(app, &unit);
                continue;
            }
            secrets.unread.remove(&app);
            let before = secrets.read_as.get(&app);
            // A file that cannot be read grants nothing, and `lacking` says so.
            let granted = granted_reads(reading, &mut grants, &app, &unit).unwrap_or_default();
            let now = ReadAs::of(&unit, &granted);
            let held = before.map(|before| before.still_held(&now, secrets.values.of(&app)));
            let units = if before == Some(&now) {
                &mut same
            } else {
                &mut changed
            };
            units.push(ToRead {
                app,
                secrets: unit,
                allowed: Allowed {
                    granted,
                    held: held.unwrap_or_default(),
                },
            });
        }
        // What an unchanged unit lacks was told before the builds.
        missing.retain(|asked| {
            changed
                .iter()
                .any(|unit| asked.consumer.is_unit(unit.app.as_str()))
        });
        withheld.extend(lacking);
        let starts = reading.startable(withheld);
        changed.retain(|unit| starts.contains(&unit.app));
        if !missing.is_empty() {
            let runs = self.running(reading.workspace)?;
            admission.before_builds(
                &BeforeBuilds::NotGranted(&unapproved(&missing, &starts, &runs)),
                false,
            );
        }
        // The values of a unit that lost its approval, and of one that no
        // longer declares a secret, go before anything else is read.
        let mut holds = starts;
        holds.retain(|app| {
            let mut units = same.iter().chain(&changed);
            units.any(|unit| unit.app == *app)
        });
        secrets.keep(&holds);
        Ok((same, changed))
    }

    /// Returns the secrets of `units` as their starmap files declare them now.
    fn declared_now(&self, reading: &Reading<'_>, units: &[AppName]) -> Vec<UnitSecrets> {
        self.unit_secrets(reading.workspace, reading.id, reading.manifest, units)
    }

    /// Reads the AWS profiles of `units` again, and keeps the first credentials
    /// of a profile that gives none now, with a warning under the unit.
    fn renew_profiles(&self, units: &[ToRead], secrets: &mut ReadSecrets) {
        let host = HostReader::new(&self.caller);
        for unit in units {
            if let Some(values) = secrets.values.of_mut(&unit.app) {
                let deadline = clock::now() + SECRET_WAIT;
                let granted = &unit.allowed.granted;
                let kept: Vec<ProcessNote> = renew(&unit.secrets, &host, granted, values, deadline);
                let notes = secrets.notes.entry(unit.app.as_str().to_owned());
                notes.or_default().extend(kept);
            }
        }
    }

    /// Compares `secrets` with what the units of `reading` declare and may read
    /// right before they start, and adds to `withheld` each unit that lacks an
    /// approval now or whose values may be of another file, whose values it
    /// drops. It reads no secret. A unit that `secrets` names as unread is left
    /// to the environment source, which refuses it when phase starts it.
    pub(in crate::runs::phased) fn recheck_secrets(
        &self,
        reading: &Reading<'_>,
        secrets: &mut ReadSecrets,
        withheld: &mut Vec<SecretFailure>,
    ) {
        let mut starts = reading.startable(withheld);
        starts.retain(|app| !secrets.unread.contains_key(app));
        let checked =
            self.secrets_checked(reading.workspace, reading.id, reading.manifest, &starts);
        withheld.extend(checked.withheld);
        let mut grants = Granted::new(self);
        let mut holds = Vec::new();
        for unit in self.declared_now(reading, &starts) {
            let Some(app) = app(unit.unit()) else {
                continue;
            };
            if withheld
                .iter()
                .any(|failure| failure.consumer.is_unit(unit.unit()))
            {
                continue;
            }
            // A file that cannot be read grants nothing, and `withheld` says so.
            let granted = granted_reads(reading, &mut grants, &app, &unit).unwrap_or_default();
            let now = ReadAs::of(&unit, &granted);
            if secrets
                .read_as
                .get(&app)
                .is_some_and(|before| before.covers(&now))
            {
                holds.push(app);
            } else {
                withheld.extend(unit.changed(reading.manifest));
            }
        }
        secrets.keep(&holds);
    }
}

#[cfg(test)]
mod tests;
