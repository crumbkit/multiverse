//! Starts the units of a workspace through phase, and reports each unit
//! that runs, with phase's notes about it.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use phase::{Note, Report, RunnerKind, Selection, UpDeadlines};

use super::build::{ReadSecrets, Reading, Starting};
use super::selection::{blocked, selection, startable};
use super::{BUILD_WAIT, BuildsPassed};
use crate::clock;
use crate::error::Error;
use crate::manifest::{Manifest, Unit};
use crate::phase_plan;
use crate::phase_plan::secrets::WithSecrets;
use crate::record::Workspace;
use crate::runs::{Beside, ProcessNote, ProcessStatus, Runs, UpOutcome};
use crate::service::POSTGRES_APP;
use crate::store::Store;

/// How long `up` gives phase beyond the selected units' readiness
/// timeouts, which covers pulling an image and starting each keeper.
const START_MARGIN: Duration = Duration::from_secs(600);

/// Returns the notes of `report` that mxv shows, by unit: the secret files
/// that `up` rewrote or kept for each app, and the host processes that
/// `up` restarted because their part of the plan or a value they use
/// changed.
pub(super) fn notes_of(report: &Report) -> BTreeMap<String, Vec<ProcessNote>> {
    let mut notes: BTreeMap<String, Vec<ProcessNote>> = BTreeMap::new();
    for app in &report.apps {
        for note in &app.notes {
            let shown = match note {
                Note::SecretsRewritten { message, .. } => ProcessNote::SecretsRewritten {
                    message: message.clone(),
                },
                Note::SecretsKept { message, .. } => ProcessNote::SecretsKept {
                    message: message.clone(),
                },
                Note::PlanChanged { message, .. } => ProcessNote::PlanChanged {
                    message: message.clone(),
                },
                Note::VolumeOwnerUnchecked { message, .. } => ProcessNote::VolumeOwnerUnchecked {
                    message: message.clone(),
                },
                Note::ListenerUnknown { .. }
                | Note::DetachedListener { .. }
                | Note::NotOurs { .. }
                | Note::GroupUnverified { .. }
                | Note::Unstoppable { .. }
                | Note::Sandboxed { .. } => continue,
                _ => continue,
            };
            notes
                .entry(app.app.as_str().to_owned())
                .or_default()
                .push(shown);
        }
    }
    notes
}

impl Runs {
    /// Starts the processes and containers `names` of `manifest`, or every
    /// one when `names` is empty, with their dependencies first, through
    /// phase. It allocates a host port for each named port that
    /// `workspace` does not hold yet, and saves the workspace's stable id
    /// and ports in `store`. `names` select as [`Manifest::selection`]
    /// says, so a service's name starts the services. When they select the
    /// services and no unit, phase runs a plan of mxv's own apps alone,
    /// which plans no process, and leaves every running process as it is.
    /// That plan leaves out a backend that this machine cannot start and
    /// that `names` do not select, such as one whose program is not on
    /// `PATH`. Any other `up` needs every backend.
    ///
    /// The secrets come from `passed`, which read them before the builds, and
    /// go when `up` returns. Before phase starts anything, `up` compares them
    /// with each unit's starmap file and approvals, and leaves out a unit that
    /// lost an approval or whose file changed.
    ///
    /// When an app dropped the database of its own service with `createdb`
    /// and created it again, `up` provisions once more, which repairs it.
    ///
    /// phase starts each unit after the units it depends on are ready, starts
    /// units that do not depend on each other together, and leaves one that
    /// already runs alone. A host process with a readiness
    /// check counts as ready when the check passes within its timeout, and
    /// one without counts as ready once it has run for phase's start grace.
    /// When a unit fails, `up` stops the units that it started from nothing,
    /// also those that are not ready yet, so either every selected unit runs
    /// or this run leaves none of its own running. A unit that `up` restarted
    /// keeps running.
    ///
    /// # Errors
    ///
    /// Returns [`Error::WrongLock`] when the lock that `passed` borrows is
    /// not the lock of `workspace`, the errors of [`Store::list`] and
    /// [`Store::update`], [`Error::NoFreePort`] when no port can be
    /// allocated, the errors of
    /// [`Runs::status`], the docker errors, [`Error::ProcessUnstartable`]
    /// for a process that cannot start, and [`Error::Phase`] for another
    /// failure of phase.
    ///
    /// The notes of `beside` receive a [`ProcessNote::ServiceLeftOut`] for each
    /// backend that `up` left out and that does not run, whether `up` succeeds
    /// or fails. When `up` fails after phase ran, they also receive the notes of the
    /// apps it reached, such as the processes it restarted, which keep
    /// running, and a warning for each app that it started and could not
    /// stop again. An `up` that succeeds puts its notes on each status. A
    /// [`ProcessNote::ExtensionOutdated`] is among the notes of either when
    /// phase reached the PostgreSQL server, whether or not it ran already.
    /// When the cancel flag that `passed` carries from [`Runs::build`] is
    /// set, phase stops what it started, and `up` returns [`Error::Phase`]
    /// with the code `phase::up::cancelled`.
    pub fn up(
        &self,
        passed: BuildsPassed<'_>,
        store: &Store,
        workspace: &mut Workspace,
        manifest: &Manifest,
        names: &[String],
        beside: &mut Beside,
    ) -> Result<UpOutcome, Error> {
        let (earlier, start) = (&mut beside.notes, &mut beside.failed);
        // The token says that the builds passed, and it borrows the lock
        // that `up` holds until it returns.
        let BuildsPassed {
            lock,
            mut withheld,
            mut secrets,
            cancel,
            built: _,
        } = passed;
        lock.check(&workspace.name)?;
        let selected = match manifest.selection(names) {
            Ok(selected) => selected,
            Err(unknown) => return Ok(UpOutcome::UnknownProcess(unknown.into_name())),
        };
        let order = &selected.units;
        let (id, built) = if selected.services_alone() {
            self.prepared_services(store, workspace, manifest, &selected.backends)?
        } else {
            let (id, built) = self.prepared(store, workspace, manifest)?;
            (id, built.map(|built| (built, Vec::new())))
        };
        let (built, services_left_out) = match built {
            Ok(built) => built,
            Err(unrunnable) => return Ok(UpOutcome::Unrunnable(unrunnable)),
        };
        earlier.extend(services_left_out);
        // The secrets were read before the builds, so they are compared once
        // more with the units' files and approvals. A unit whose required
        // secret has no value is left out, with the units that depend on it,
        // and every other unit starts.
        let reading = Reading {
            workspace,
            id: &id,
            manifest,
            starting: &Starting::up(names),
            order,
        };
        self.recheck_secrets(&reading, &mut secrets, &mut withheld);
        let ReadSecrets {
            values: secrets,
            notes: fell_back,
            unread,
            ..
        } = secrets;
        let blocked = blocked(manifest, order, &withheld);
        let starting = startable(manifest, names, order, &withheld);
        // A command line that names no unit, or names a service, starts
        // mxv's own apps too, as `Selection::All` would, but for a backend
        // that the plan leaves out.
        let mut chosen = starting.clone();
        if !selected.backends.is_empty() {
            match phase_plan::service_app_names(manifest) {
                Ok(apps) => {
                    chosen.extend(apps.into_iter().filter(|app| built.plan.app(app).is_some()));
                }
                Err(unrunnable) => return Ok(UpOutcome::Unrunnable(unrunnable)),
            }
        }
        let selected = if names.is_empty() && withheld.is_empty() {
            Selection::All
        } else {
            selection(&chosen)
        };
        // An empty selection means every unit to phase, so when every unit
        // that could start lacks a secret or needs one that does, nothing
        // goes to phase.
        if chosen.is_empty() && !withheld.is_empty() {
            let rows = self.phase_rows(workspace, Some(manifest))?;
            return Ok(UpOutcome::Withheld {
                statuses: Self::blocked_statuses(workspace, manifest, order, &blocked, &rows),
                withheld,
            });
        }
        let environment = WithSecrets {
            manifest: &built.environment,
            secrets: &secrets,
            unread: &unread,
        };
        let containers = built
            .plan
            .apps()
            .iter()
            .any(|app| app.runner == RunnerKind::Container);
        if containers {
            // The lock no longer creates the run directory, so the note's
            // write creates it.
            self.remember_containers(&workspace.name)?;
        }
        let ready_wait: Duration = starting
            .iter()
            .filter_map(|name| manifest.unit(name.as_str()).and_then(Unit::ready))
            .map(|ready| ready.timeout)
            .sum();
        let backends = u32::try_from(manifest.backends().len()).unwrap_or(u32::MAX);
        let ready_wait = if backends == 0 {
            ready_wait
        } else {
            ready_wait
                + phase_plan::BACKEND_READY_TIMEOUT * backends
                + phase_plan::PROVISION_TIMEOUT
        };
        self.provision_recreated(workspace, manifest, &manifest.backends())?;
        let now = clock::now();
        let deadlines = UpDeadlines::new(now + BUILD_WAIT, now + ready_wait + START_MARGIN);
        let report = self
            .telling_phase(workspace, manifest)
            .up(&built.plan, &selected, &environment, deadlines, &cancel)
            .map_err(|error| self.phase_error(&id, error))?;
        // The plan's notes of the selected units, such as the provided
        // variables it left unset, come before phase's notes.
        let mut planned: BTreeMap<String, Vec<ProcessNote>> = built
            .notes
            .iter()
            .filter(|(name, _)| starting.iter().any(|unit| unit.as_str() == *name))
            .map(|(name, notes)| (name.clone(), notes.clone()))
            .collect();
        for (name, notes) in fell_back {
            planned.entry(name).or_default().extend(notes);
        }
        let reached: BTreeSet<&str> = report.apps.iter().map(|app| app.app.as_str()).collect();
        if reached.contains(POSTGRES_APP) {
            planned.insert(POSTGRES_APP.to_owned(), built.extension_notes);
        }
        let failed = if cancel.is_cancelled() {
            Some(Err(Error::Phase {
                code: "phase::up::cancelled",
                message: "up was cancelled, so phase stopped what it had started".to_owned(),
            }))
        } else {
            *start = self.failed_start(workspace, manifest, &id, order, &report, &environment);
            self.failure(workspace, manifest, &id, &report).transpose()
        };
        if let Some(failed) = failed {
            earlier.extend(planned.into_values().flatten());
            earlier.extend(notes_of(&report).into_values().flatten());
            earlier.extend(self.roll_back_phase(workspace, manifest, &id, &report));
            return failed;
        }
        let rows = self.phase_rows(workspace, Some(manifest))?;
        let mut notes = notes_of(&report);
        // The apps of the services come first, when this `up` reached them.
        let mut shown: Vec<String> = manifest
            .service_apps()
            .into_iter()
            .filter(|name| reached.contains(name.as_str()))
            .collect();
        shown.extend(starting.into_iter().map(String::from));
        let mut statuses: Vec<ProcessStatus> = shown
            .iter()
            .map(|name| {
                let mut status =
                    Self::phase_unit_status(workspace, Some(manifest), name, rows.get(name));
                status.notes = planned.remove(name).unwrap_or_default();
                status.notes.extend(notes.remove(name).unwrap_or_default());
                status
            })
            .collect();
        if withheld.is_empty() {
            return Ok(UpOutcome::Up(statuses));
        }
        statuses.extend(Self::blocked_statuses(
            workspace, manifest, order, &blocked, &rows,
        ));
        Ok(UpOutcome::Withheld { statuses, withheld })
    }
}
