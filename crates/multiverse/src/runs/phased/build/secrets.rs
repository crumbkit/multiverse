//! Finds the secrets that a start needs and that no person has granted, asks
//! for them, and records the yes.

use std::path::PathBuf;

use phase::{AppName, PhaseError, WorkspaceId};

use super::Unapproved;
use crate::clock;
use crate::error::Error;
use crate::manifest::Manifest;
use crate::phase_plan::secrets::{AskedSecret, SecretFailure, UnitSecrets};
use crate::phase_plan::{self, Unrunnable};
use crate::record::Workspace;
use crate::runs::Runs;
use crate::runs::phased::app;
use crate::runs::phased::grants::{Granted, Holding};

mod ask;
#[cfg(test)]
mod tests;

pub use ask::{SecretAsk, SecretAsks};

/// What the check of a start's secret grants found.
pub(super) struct Checked {
    /// The failure of each unit that does not start.
    pub(super) withheld: Vec<SecretFailure>,
    /// Every secret that no person granted, optional ones included, with the
    /// secrets of one unit together, in start order.
    pub(super) missing: Vec<AskedSecret>,
}

/// Returns `missing`, in which the secrets of one unit stand together, by unit,
/// with whether the command starts the unit, as `starts` says, and whether it
/// runs, as `runs` says.
pub(super) fn unapproved<'a>(
    missing: &'a [AskedSecret],
    starts: &[AppName],
    runs: &[String],
) -> Vec<Unapproved<'a>> {
    missing
        .chunk_by(|one, next| one.consumer == next.consumer)
        .map(|secrets| {
            let unit = secrets.first().map_or("", |asked| asked.consumer.entry());
            Unapproved {
                secrets,
                starts: starts.iter().any(|app| app.as_str() == unit),
                runs: runs.iter().any(|name| name == unit),
            }
        })
        .collect()
}

impl Runs {
    /// Returns the secret and generated variables of each host unit of
    /// `order` in `workspace`'s `manifest`, or why they cannot be planned,
    /// such as a starmap file that cannot be read. A unit without any is
    /// left out.
    fn planned_secrets(
        &self,
        workspace: &Workspace,
        id: &WorkspaceId,
        manifest: &Manifest,
        order: &[AppName],
    ) -> Vec<Result<UnitSecrets, Unrunnable>> {
        let inputs = self.inputs(workspace, id, manifest);
        order
            .iter()
            .filter_map(|name| {
                let process = manifest.processes.get(name)?;
                phase_plan::secrets::of_unit(&inputs, name.as_str(), process).transpose()
            })
            .collect()
    }

    /// Returns the secrets of [`Runs::planned_secrets`]. A unit whose
    /// secrets cannot be planned is left out, because the plan reports it.
    pub(super) fn unit_secrets(
        &self,
        workspace: &Workspace,
        id: &WorkspaceId,
        manifest: &Manifest,
        order: &[AppName],
    ) -> Vec<UnitSecrets> {
        let planned = self.planned_secrets(workspace, id, manifest, order);
        planned.into_iter().flatten().collect()
    }

    /// Returns the secrets that the host units `names` of `workspace`'s
    /// `manifest` select, with their dependencies, or every unit when
    /// `names` is empty, read and no person has granted, one ask for each
    /// repository that they belong to, in name order, or the reason that the
    /// secrets of a unit cannot be planned. There is no ask when the grants cover
    /// them. A repository whose secret grant file cannot be read stands apart
    /// with its failure and keeps no other one from its ask. `id` is the workspace's stable id. It writes
    /// nothing and reads no secret. A manifest whose unit names are unknown
    /// asks nothing here, because [`Runs::granting`] names the unknown one.
    ///
    /// # Errors
    ///
    /// Returns [`Unrunnable`] when the secrets of a unit cannot be planned.
    pub fn secret_granting(
        &self,
        id: &WorkspaceId,
        workspace: &Workspace,
        manifest: &Manifest,
        names: &[String],
    ) -> Result<SecretAsks, Unrunnable> {
        let mut found = SecretAsks::default();
        let Ok(selected) = manifest.selection(names) else {
            return Ok(found);
        };
        let planned = self.planned_secrets(workspace, id, manifest, &selected.units);
        let units = planned
            .into_iter()
            .collect::<Result<Vec<UnitSecrets>, _>>()?;
        let mut granted = Granted::new(self);
        for unit in units.iter().filter(|unit| !unit.reads().is_empty()) {
            let Some(app) = app(unit.unit()) else {
                continue;
            };
            let holding = Holding::of_unit(workspace, id, manifest, &app);
            match granted.missing(&holding, unit.reads()) {
                Ok(Some(missing)) => {
                    SecretAsk::of(holding, unit, missing).add_to(&mut found.asks);
                }
                Ok(None) => {}
                Err(error) => found.add_unread(holding.repository, self.phase_error(id, error)),
            }
        }
        found.asks.sort_by(|left, right| {
            let order = left.grant_repository().order();
            order.cmp(&right.grant_repository().order())
        });
        Ok(found)
    }

    /// Adds what `ask` names to the secret grant of its repository, which
    /// mxv calls only after a person at a terminal answered yes. It covers
    /// every workspace that contains the repository, for the unit and the reference
    /// that each entry names.
    ///
    /// # Errors
    ///
    /// Returns [`Error::GrantsBusy`] when another grant holds the secret
    /// grant file's lock, [`Error::Unwritable`] when it cannot be written,
    /// and [`Error::Phase`] when it cannot be read.
    pub fn grant_secrets(&self, ask: &SecretAsk) -> Result<(), Error> {
        self.phase
            .grant_secrets(
                ask.grant_repository().scope(),
                &ask.reads,
                clock::wall_now(),
            )
            .map(drop)
            .map_err(|error| Error::of_phase(error, PathBuf::new()))
    }

    /// Returns the failure of each host unit of `order` whose manifest
    /// `env` writes a value for one of its secrets, then of each other
    /// unit whose required secret no person granted, or that reads a
    /// reference when the secret grant file of its repository cannot be
    /// read. Beside them it returns every secret that no person granted. It
    /// writes nothing.
    pub(super) fn secrets_checked(
        &self,
        workspace: &Workspace,
        id: &WorkspaceId,
        manifest: &Manifest,
        order: &[AppName],
    ) -> Checked {
        let inputs = self.inputs(workspace, id, manifest);
        let withheld = order
            .iter()
            .filter_map(|name| {
                let process = manifest.processes.get(name)?;
                phase_plan::secrets::set_in_manifest(&inputs, name.as_str(), process, manifest)
            })
            .collect();
        let mut checked = Checked {
            withheld,
            missing: Vec::new(),
        };
        let units: Vec<UnitSecrets> = self
            .unit_secrets(workspace, id, manifest, order)
            .into_iter()
            .filter(|unit| {
                !checked
                    .withheld
                    .iter()
                    .any(|failure| failure.consumer.is_unit(unit.unit()))
            })
            .collect();
        let mut granted = Granted::new(self);
        for unit in units.iter().filter(|unit| !unit.reads().is_empty()) {
            let Some(app) = app(unit.unit()) else {
                continue;
            };
            let holding = Holding::of_unit(workspace, id, manifest, &app);
            let missing = match granted.missing(&holding, unit.reads()) {
                Ok(Some(missing)) => missing,
                Ok(None) => continue,
                Err(error) => {
                    let failure = unit.unreadable(&unreadable(&error), manifest);
                    checked.withheld.extend(failure);
                    continue;
                }
            };
            // A warning names the unit as the workspace does.
            let missing = unit.asked(&missing);
            let failure = unit.not_granted(&missing, manifest);
            checked.withheld.extend(failure);
            checked.missing.extend(missing);
        }
        checked
    }
}

/// Returns the reason of a secret whose grant file phase could not read, for
/// `error`.
pub(in crate::runs::phased) fn unreadable(error: &PhaseError) -> String {
    format!("the secret grant file cannot be read: {error}")
}
