//! Stops the units of a workspace through phase, and says which it keeps
//! running because a running unit still needs them.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use phase::{AppOutcome, StatusRow, WorkspaceId};

use super::selection::{apps, blocked, selection, startable};
use super::{BuildsPassed, app, errored, left};
use crate::clock;
use crate::error::Error;
use crate::manifest::Manifest;
use crate::record::Workspace;
use crate::runs::{DownOutcome, DownResult, Needed, Runs, StillNeeded, WorkspaceLock};

/// How long `down` gives phase for each unit beyond its grace and kill wait.
const STOP_MARGIN: Duration = Duration::from_secs(30);

impl Runs {
    /// Returns how long phase may take to stop `count` units.
    pub(super) fn stop_wait(&self, count: usize) -> Duration {
        let each = self.grace + self.phase.kill_wait() + STOP_MARGIN;
        each.saturating_mul(u32::try_from(count.max(1)).unwrap_or(u32::MAX))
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
            AppOutcome::Errored {
                code,
                message,
                cause,
                context,
                ..
            } => Err(errored(name, code, message, *cause, context.as_ref())),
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
