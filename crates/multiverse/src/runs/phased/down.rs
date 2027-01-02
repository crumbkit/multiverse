//! Stops the units of a workspace through phase, tracks running dependants,
//! and selects which units verbs hand to phase.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use phase::{AppName, AppOutcome, Selection, StatusRow, Target, WorkspaceId};

use super::{BuildsPassed, app, errored, left};
use crate::clock;
use crate::error::Error;
use crate::manifest::Manifest;
use crate::phase_plan;
use crate::phase_plan::secrets::SecretFailure;
use crate::record::Workspace;
use crate::runs::{DownOutcome, DownResult, Needed, Runs, StillNeeded, WorkspaceLock};

/// How long `down` gives phase for each unit beyond its grace and kill wait.
const STOP_MARGIN: Duration = Duration::from_secs(30);

/// Returns the selection of the units `names`, or of every unit when
/// `names` is empty.
pub(super) fn selection(names: &[AppName]) -> Selection {
    if names.is_empty() {
        return Selection::All;
    }
    let targets = names.iter().cloned();
    Selection::only(targets.map(|app| Target { app, process: None }).collect())
}

/// Returns the app of each of `names`. It leaves none out, because
/// [`selection`] of no unit is one of every unit.
///
/// # Errors
///
/// Returns the first name that is no app's.
fn apps<'a>(names: impl Iterator<Item = &'a String>) -> Result<Vec<AppName>, String> {
    names
        .map(|name| phase_plan::app_name(name).map_err(|_| name.clone()))
        .collect()
}

/// Returns each unit of `order` that does not start because a unit it
/// depends on, directly or through others, is one of `withheld`, with the
/// withheld unit it needs. A unit of `withheld` is never in the result.
/// `order` is a start order, so a unit comes after the units it depends on.
pub(super) fn blocked(
    manifest: &Manifest,
    order: &[AppName],
    withheld: &[SecretFailure],
) -> BTreeMap<AppName, AppName> {
    let lacks = |unit: &AppName| {
        withheld
            .iter()
            .any(|failure| failure.consumer.is_unit(unit.as_str()))
    };
    let mut blocked: BTreeMap<AppName, AppName> = BTreeMap::new();
    for name in order {
        // A unit that lacks a secret of its own fails as itself.
        let Some(unit) = manifest.unit(name.as_str()).filter(|_| !lacks(name)) else {
            continue;
        };
        let needs = unit.depends_on.iter().find_map(|dependency| {
            if lacks(dependency) {
                Some(dependency.clone())
            } else {
                blocked.get(dependency).cloned()
            }
        });
        if let Some(needs) = needs {
            blocked.insert(name.clone(), needs);
        }
    }
    blocked
}

/// Returns the units that a command builds and starts, in the order of
/// `order`, the start order of the units `names` and their dependencies: each
/// selected unit that is not one of `withheld` and depends on none, with its
/// dependencies. Empty `names` select every unit, so only a withheld unit and
/// what depends on it are left out. With names, a dependency that only units
/// left out need is left out too.
pub(super) fn startable(
    manifest: &Manifest,
    names: &[String],
    order: &[AppName],
    withheld: &[SecretFailure],
) -> Vec<AppName> {
    let blocked = blocked(manifest, order, withheld);
    let selected: Vec<String> = order
        .iter()
        .filter(|unit| names.is_empty() || names.iter().any(|name| name == unit.as_str()))
        .filter(|unit| !blocked.contains_key(*unit))
        .filter(|unit| {
            !withheld
                .iter()
                .any(|failure| failure.consumer.is_unit(unit.as_str()))
        })
        .map(ToString::to_string)
        .collect();
    // An empty list of names would select every unit.
    if selected.is_empty() {
        return Vec::new();
    }
    let needed = manifest.start_order(&selected).unwrap_or_default();
    order
        .iter()
        .filter(|unit| needed.contains(unit))
        .cloned()
        .collect()
}

impl Runs {
    /// Returns how long phase may take to stop `count` units.
    pub(super) fn stop_wait(&self, count: usize) -> Duration {
        let each = self.grace + self.phase.kill_wait() + STOP_MARGIN;
        each.saturating_mul(u32::try_from(count.max(1)).unwrap_or(u32::MAX))
    }

    /// Returns, for each app of the run record of the workspace whose stable
    /// id is `id`, the apps that may run, as phase's status rows `rows` say,
    /// and that depend on it, directly or through other apps, in name order.
    fn needed_by_running(
        &self,
        id: &WorkspaceId,
        rows: &BTreeMap<String, StatusRow>,
    ) -> Result<BTreeMap<AppName, Vec<AppName>>, Error> {
        let running: BTreeSet<AppName> = rows
            .iter()
            .filter(|(_, row)| row.state.may_run())
            .filter_map(|(name, _)| app(name))
            .collect();
        self.phase
            .needed_by(id, &running)
            .map_err(|error| self.phase_error(id, error))
    }

    /// Returns the units of `workspace` that a `mxv down` of `unit` has to
    /// name too, in the order in which its refusal names them: those that may
    /// run and depend on `unit`. The answer goes into the text of a failure,
    /// so a record that cannot be read names none.
    pub(super) fn dependants(
        &self,
        workspace: &Workspace,
        manifest: &Manifest,
        id: &WorkspaceId,
        unit: &str,
    ) -> Vec<String> {
        let needed = self
            .phase_rows(workspace, Some(manifest))
            .and_then(|rows| self.needed_by_running(id, &rows))
            .unwrap_or_default();
        app(unit)
            .and_then(|app| needed.get(&app))
            .into_iter()
            .flatten()
            .map(|dependant| dependant.as_str().to_owned())
            .collect()
    }

    /// Stops the processes and containers `names` of `workspace`, or every
    /// one that phase's run record names when `names` is empty, each before
    /// the units that it depends on, and units that do not depend on each
    /// other at the same time. phase sends each process group its
    /// stop signal, then `KILL` when it outlives the grace, and never
    /// signals a group that it cannot prove its own. A process that phase
    /// left running does not stop the others, and its result says so.
    ///
    /// With [`Needed::Keep`] and named units, `down` keeps each named unit
    /// that a running unit outside the stopped set depends on, directly or
    /// through other units, and returns it as [`DownResult::StillNeeded`].
    /// A kept unit still needs what it depends on, so the rule runs until
    /// nothing more is kept. A unit whose state phase cannot tell counts as
    /// running. The dependencies come from phase's run record, so a broken
    /// manifest does not change them. With no names, or with
    /// [`Needed::Stop`], `down` stops every selected unit.
    ///
    /// # Errors
    ///
    /// Returns [`Error::WrongLock`] when `lock` is not the lock of
    /// `workspace`, the errors of [`Runs::status`], [`Error::Unwritable`]
    /// when a run file cannot be deleted, the docker errors, and [`Error::Phase`]
    /// for another failure of phase.
    pub fn down(
        &self,
        lock: &WorkspaceLock,
        workspace: &Workspace,
        manifest: Option<&Manifest>,
        names: &[String],
        needed: Needed,
    ) -> Result<DownOutcome, Error> {
        lock.check(&workspace.name)?;
        let rows = self.phase_rows(workspace, manifest)?;
        let known = Self::phase_known(manifest, &rows);
        if let Some(unknown) = names.iter().find(|name| !known.contains(name)) {
            return Ok(DownOutcome::UnknownProcess(unknown.clone()));
        }
        let Some(id) = &workspace.id else {
            // A workspace without a stable id has never run under phase, so
            // each unit that `down` names is stopped already.
            return Ok(DownOutcome::Down(
                known
                    .iter()
                    .rev()
                    .filter(|name| names.contains(name))
                    .map(|name| {
                        DownResult::Stopped(Self::phase_unit_status(
                            workspace, manifest, name, None,
                        ))
                    })
                    .collect(),
            ));
        };
        let kept = if needed == Needed::Keep && !names.is_empty() {
            self.still_needed(id, &rows, names)?
        } else {
            BTreeMap::new()
        };
        let stopping = match apps(names.iter().filter(|name| !kept.contains_key(*name))) {
            Ok(stopping) => stopping,
            Err(unknown) => return Ok(DownOutcome::UnknownProcess(unknown)),
        };
        let mut results: BTreeMap<String, DownResult> = kept
            .into_iter()
            .map(|(name, still)| (name, DownResult::StillNeeded(still)))
            .collect();
        // Every named unit may be kept, and then `down` stops nothing.
        if names.is_empty() || !stopping.is_empty() {
            let count = if names.is_empty() {
                known.len()
            } else {
                stopping.len()
            };
            let deadline = clock::now() + self.stop_wait(count);
            let report = self
                .phase
                .down(id, &selection(&stopping), deadline)
                .map_err(|error| self.phase_error(id, error))?;
            for app in &report.apps {
                let name = app.app.as_str();
                let result = Self::stopped(workspace, manifest, name, app, rows.get(name))?;
                results.insert(name.to_owned(), result);
            }
        }
        let mut order: Vec<String> = known
            .iter()
            .filter(|name| results.contains_key(*name))
            .cloned()
            .collect();
        order.reverse();
        order.extend(
            results
                .keys()
                .filter(|name| !known.contains(name))
                .cloned()
                .collect::<Vec<_>>(),
        );
        Ok(DownOutcome::Down(
            order
                .iter()
                .filter_map(|name| results.remove(name))
                .collect(),
        ))
    }

    /// Returns the units that a restart of `names`, or of every unit when
    /// `names` is empty, stops once the builds of `passed` have passed, or
    /// `None` for every unit that phase's run record names. A unit that lacks a
    /// secret, and one that depends on such a unit, could not start again, so
    /// it is not among them and keeps running. The result can hold no unit, and
    /// then the restart stops nothing.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Runs::status`].
    pub fn stopped_by_restart(
        &self,
        passed: &BuildsPassed<'_>,
        workspace: &Workspace,
        manifest: &Manifest,
        names: &[String],
    ) -> Result<Option<Vec<String>>, Error> {
        let withheld = &passed.withheld;
        if withheld.is_empty() {
            return Ok((!names.is_empty()).then(|| names.to_vec()));
        }
        let order = manifest.start_order(names).unwrap_or_default();
        if !names.is_empty() {
            let starts = startable(manifest, names, &order, withheld);
            let starts = |name: &&String| starts.iter().any(|unit| unit.as_str() == *name);
            return Ok(Some(names.iter().filter(starts).cloned().collect()));
        }
        let blocked = blocked(manifest, &order, withheld);
        let kept = |name: &str| {
            withheld
                .iter()
                .any(|failure| failure.consumer.is_unit(name))
                || blocked.keys().any(|unit| unit.as_str() == name)
        };
        let rows = self.phase_rows(workspace, Some(manifest))?;
        Ok(Some(rows.into_keys().filter(|name| !kept(name)).collect()))
    }

    /// Returns each of the units `names` that `down` keeps, because a
    /// running unit outside the stopped set depends on it, by name, from
    /// phase's status rows `rows` of the workspace whose stable id is `id`
    /// and the dependencies of its run record. A kept unit leaves the
    /// stopped set and still needs what it depends on, so the rule runs
    /// until nothing more is kept. A named unit whose row cannot run, such
    /// as one that exited, is never kept, because keeping it would keep
    /// nothing running, and phase's `down` reports it stopped.
    fn still_needed(
        &self,
        id: &WorkspaceId,
        rows: &BTreeMap<String, StatusRow>,
        names: &[String],
    ) -> Result<BTreeMap<String, StillNeeded>, Error> {
        let needed = self.needed_by_running(id, rows)?;
        let named: BTreeSet<&str> = names.iter().map(String::as_str).collect();
        // The running units that need `name` and that `down` does not stop
        // while it keeps `kept`.
        let needing = |name: &str, kept: &BTreeSet<String>| -> Vec<String> {
            app(name)
                .and_then(|app| needed.get(&app))
                .into_iter()
                .flatten()
                .map(|dependant| dependant.as_str().to_owned())
                .filter(|dependant| !named.contains(dependant.as_str()) || kept.contains(dependant))
                .collect()
        };
        let may_run = |name: &str| rows.get(name).is_some_and(|row| row.state.may_run());
        let mut kept: BTreeSet<String> = BTreeSet::new();
        loop {
            let more: Vec<String> = names
                .iter()
                .filter(|name| {
                    !kept.contains(*name) && may_run(name) && !needing(name, &kept).is_empty()
                })
                .cloned()
                .collect();
            if more.is_empty() {
                break;
            }
            kept.extend(more);
        }
        Ok(kept
            .iter()
            .map(|name| {
                let by = needing(name, &kept);
                let unknown = by
                    .iter()
                    .filter(|dependant| {
                        rows.get(*dependant).is_some_and(|row| {
                            matches!(row.state, phase::ProcessState::Unknown { .. })
                        })
                    })
                    .cloned()
                    .collect();
                (
                    name.clone(),
                    StillNeeded {
                        unit: name.clone(),
                        by,
                        unknown,
                    },
                )
            })
            .collect())
    }

    /// Returns the result of `down` for the unit `name`, whose app phase
    /// reported as `app`, and whose status row before `down` was `row`.
    fn stopped(
        workspace: &Workspace,
        manifest: Option<&Manifest>,
        name: &str,
        app: &phase::AppReport,
        row: Option<&StatusRow>,
    ) -> Result<DownResult, Error> {
        match &app.outcome {
            AppOutcome::Left => Ok(DownResult::Unstoppable(left(name, app, row))),
            AppOutcome::StopUncertain => Err(Error::Phase {
                code: "phase::stop::uncertain",
                message: format!(
                    "the deadline of down passed while phase was stopping {name}, so phase does not know whether it has stopped"
                ),
            }),
            AppOutcome::Errored { code, message, .. } => Err(errored(code, message)),
            AppOutcome::Started
            | AppOutcome::AlreadyRunning
            | AppOutcome::Restarted
            | AppOutcome::NotStarted
            | AppOutcome::Failed { .. }
            | AppOutcome::Stopped
            | AppOutcome::Untouched
            | AppOutcome::NotRunning
            | AppOutcome::KeptRunning { .. }
            | AppOutcome::StartUncertain => {
                let mut status = Self::phase_unit_status(workspace, manifest, name, None);
                status.log = row.and_then(|row| row.log.clone());
                Ok(DownResult::Stopped(status))
            }
            _ => {
                let mut status = Self::phase_unit_status(workspace, manifest, name, None);
                status.log = row.and_then(|row| row.log.clone());
                Ok(DownResult::Stopped(status))
            }
        }
    }
}

#[cfg(test)]
#[path = "selection/tests.rs"]
mod selection_tests;
