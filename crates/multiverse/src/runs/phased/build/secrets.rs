//! Reads the secrets that a start needs, and asks for the ones that no
//! person has granted.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use phase::{AppName, SecretRead, SecretRequest, WorkspaceId};

use crate::clock;
use crate::error::Error;
use crate::manifest::Manifest;
use crate::phase_plan::secrets::{
    HostReader, Resolved, SecretFailure, SecretValues, UnitSecrets, Unlock,
};
use crate::phase_plan::{self, Unrunnable};
use crate::record::Workspace;
use crate::runs::phased::grants::place_of;
use crate::runs::phased::{app, grant_scope};
use crate::runs::{ProcessNote, Runs};

mod ask;
#[cfg(test)]
mod tests;

pub use ask::SecretAsk;

/// Returns each unit of `order` that does not start because a unit it
/// depends on, directly or through others, is one of `withheld`, with the
/// withheld unit it needs. A unit of `withheld` is never in the result. `order` is a start order, so a unit comes after
/// the units it depends on.
pub(in crate::runs::phased) fn blocked(
    manifest: &Manifest,
    order: &[AppName],
    withheld: &[SecretFailure],
) -> BTreeMap<AppName, AppName> {
    let lacks = |unit: &AppName| withheld.iter().any(|failure| failure.unit == unit.as_str());
    let mut blocked: BTreeMap<AppName, AppName> = BTreeMap::new();
    for name in order {
        // A unit that lacks a secret of its own fails as itself.
        let Some(unit) = manifest.unit(name.as_str()).filter(|_| !lacks(name)) else {
            continue;
        };
        let needs = unit.depends_on().iter().find_map(|dependency| {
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
    fn unit_secrets(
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
    /// `names` is empty, read and no person has granted, or `None` when
    /// the grant covers them, or the reason that the secrets of a unit
    /// cannot be planned. `id` is the workspace's stable id. It writes
    /// nothing and reads no secret. A manifest whose unit names are unknown
    /// asks nothing here, because [`Runs::granting`] names the unknown one.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Phase`] when a unit reads a reference and the
    /// secret grant file cannot be read.
    pub fn secret_granting(
        &self,
        id: &WorkspaceId,
        workspace: &Workspace,
        manifest: &Manifest,
        names: &[String],
    ) -> Result<Result<Option<SecretAsk>, Unrunnable>, Error> {
        let Ok(selected) = manifest.selection(names) else {
            return Ok(Ok(None));
        };
        let planned = self.planned_secrets(workspace, id, manifest, &selected.units);
        let units: Vec<UnitSecrets> = match planned.into_iter().collect() {
            Ok(units) => units,
            Err(unrunnable) => return Ok(Err(unrunnable)),
        };
        if units.iter().all(|unit| unit.reads().is_empty()) {
            return Ok(Ok(None));
        }
        let (scope, repository) = grant_scope(workspace, id);
        let granted = self
            .phase
            .secrets_granted(&scope)
            .map_err(|error| self.phase_error(id, error))?
            .unwrap_or_default();
        let mut reads = BTreeMap::new();
        let mut secrets = Vec::new();
        for unit in &units {
            let Some(app) = app(unit.unit()) else {
                continue;
            };
            // The ask names the file that the entry will name, so two units of
            // one name whose approval is one are one in the ask too.
            let from = scope.entry_place(place_of(workspace, manifest, unit.unit()));
            let requested = BTreeMap::from([(app.clone(), SecretRequest::new(unit.reads(), from))]);
            if let Some(missing) = granted.missing(&requested).remove(&app) {
                secrets.extend(unit.asked(&missing));
                reads.insert(app, missing);
            }
        }
        Ok(Ok((!reads.is_empty()).then_some(SecretAsk {
            scope,
            repository,
            reads,
            secrets,
        })))
    }

    /// Adds what `ask` names to the secret grant of its repository, which
    /// mxv calls only after a person at a terminal answered yes. It covers
    /// every workspace of the repository, for the unit and the reference
    /// that each entry names.
    ///
    /// # Errors
    ///
    /// Returns [`Error::GrantsBusy`] when another grant holds the secret
    /// grant file's lock, [`Error::Unwritable`] when it cannot be written,
    /// and [`Error::Phase`] when it cannot be read.
    pub fn grant_secrets(&self, ask: &SecretAsk) -> Result<(), Error> {
        self.phase
            .grant_secrets(&ask.scope, &ask.reads, clock::wall_now())
            .map(drop)
            .map_err(|error| Error::of_phase(error, PathBuf::new()))
    }

    /// Returns the failure of each host unit of `order` whose manifest
    /// `env` writes a value for one of its secrets, then of each other
    /// unit whose required secret no person granted, or of every other
    /// unit that reads a reference when the secret grant file cannot be
    /// read. It writes nothing.
    pub(in crate::runs::phased) fn secrets_withheld(
        &self,
        workspace: &Workspace,
        id: &WorkspaceId,
        manifest: &Manifest,
        order: &[AppName],
    ) -> Vec<SecretFailure> {
        let inputs = self.inputs(workspace, id, manifest);
        let mut withheld: Vec<SecretFailure> = order
            .iter()
            .filter_map(|name| {
                let process = manifest.processes.get(name)?;
                phase_plan::secrets::set_in_manifest(&inputs, name.as_str(), process, manifest)
            })
            .collect();
        let units: Vec<UnitSecrets> = self
            .unit_secrets(workspace, id, manifest, order)
            .into_iter()
            .filter(|unit| !withheld.iter().any(|failure| failure.unit == unit.unit()))
            .collect();
        if units.iter().all(|unit| unit.reads().is_empty()) {
            return withheld;
        }
        let (scope, _) = grant_scope(workspace, id);
        let granted = match self.phase.secrets_granted(&scope) {
            Ok(granted) => granted.unwrap_or_default(),
            Err(error) => {
                let reason = format!("the secret grant file cannot be read: {error}");
                withheld.extend(
                    units
                        .iter()
                        .filter_map(|unit| unit.unreadable(&reason, manifest)),
                );
                return withheld;
            }
        };
        withheld.extend(units.iter().filter_map(|unit| {
            let app = app(unit.unit())?;
            let from = place_of(workspace, manifest, unit.unit());
            let requested = BTreeMap::from([(app.clone(), SecretRequest::new(unit.reads(), from))]);
            let missing = granted.missing(&requested).remove(&app)?;
            unit.not_granted(missing.reads(), manifest)
        }));
        withheld
    }

    /// Reads the secret and generated variables of each host unit of
    /// `order`, the full start order, that `withheld` does not name, each
    /// unit under the deadline that the command's one [`Unlock`] gives, and
    /// returns their values. A unit whose required secret cannot be read is added to
    /// `withheld`, and each variable that fell back adds a warning under
    /// its unit. A unit that depends on a withheld unit, directly or
    /// through other units of `order`, will not start, so its secrets are
    /// not read. A unit whose app `left_alone` names is not read either,
    /// because phase leaves it running, and the result names it as unread.
    pub(in crate::runs::phased) fn read_secrets(
        &self,
        workspace: &Workspace,
        id: &WorkspaceId,
        manifest: &Manifest,
        order: &[AppName],
        left_alone: &BTreeSet<AppName>,
        withheld: &mut Vec<SecretFailure>,
    ) -> ReadSecrets {
        let mut values = SecretValues::default();
        let mut notes: BTreeMap<String, Vec<ProcessNote>> = BTreeMap::new();
        let mut unread = BTreeMap::new();
        let units: Vec<UnitSecrets> = self
            .unit_secrets(workspace, id, manifest, order)
            .into_iter()
            .filter(|unit| !withheld.iter().any(|failure| failure.unit == unit.unit()))
            .collect();
        if units.is_empty() {
            return ReadSecrets::default();
        }
        let (scope, _) = grant_scope(workspace, id);
        let granted = self.phase.secrets_granted(&scope);
        let stores = self.stores.resolvers(&self.caller);
        let resolvers: Vec<&dyn starmap_resolve::Resolver> =
            stores.iter().map(AsRef::as_ref).collect();
        // One reader for every unit, so `up` runs `gh` or `aws` at most once
        // for a host or profile that several units read.
        let host = HostReader::new(&self.caller);
        let unlock = Unlock::new(self.unlock_wait);
        for unit in &units {
            let Some(app) = app(unit.unit()) else {
                continue;
            };
            if left_alone.contains(&app) {
                if let Some(variable) = unit.names().next() {
                    unread.insert(app, variable.to_owned());
                }
                continue;
            }
            // The units are in start order, so `withheld` already names
            // each unit that this one depends on and that lacks a secret.
            if blocked(manifest, order, withheld).contains_key(unit.unit()) {
                continue;
            }
            let reads = unit.reads();
            let allowed: Vec<SecretRead> = match &granted {
                Ok(granted) => {
                    let from = place_of(workspace, manifest, unit.unit());
                    let requested =
                        BTreeMap::from([(app.clone(), SecretRequest::new(reads.clone(), from))]);
                    let missing = granted
                        .as_ref()
                        .map_or_else(|| requested.clone(), |granted| granted.missing(&requested))
                        .remove(&app)
                        .unwrap_or_default();
                    reads
                        .into_iter()
                        .filter(|read| !missing.reads().contains(read))
                        .collect()
                }
                Err(error) => {
                    let reason = format!("the secret grant file cannot be read: {error}");
                    if let Some(failure) = unit.unreadable(&reason, manifest) {
                        withheld.push(failure);
                        continue;
                    }
                    Vec::new()
                }
            };
            match unit.resolve(id, &resolvers, &host, &allowed, &unlock, manifest) {
                Resolved::Ready {
                    values: found,
                    notes: fell_back,
                } => {
                    if !fell_back.is_empty() {
                        notes
                            .entry(unit.unit().to_owned())
                            .or_default()
                            .extend(fell_back);
                    }
                    values.insert(app, found);
                }
                Resolved::Failed(failure) => withheld.push(failure),
            }
        }
        ReadSecrets {
            values,
            notes,
            unread,
        }
    }
}

/// What [`Runs::read_secrets`] read for one `up`.
#[derive(Default)]
pub(in crate::runs::phased) struct ReadSecrets {
    /// The values of each unit that was read.
    pub(in crate::runs::phased) values: SecretValues,
    /// A warning for each variable that fell back, under its unit.
    pub(in crate::runs::phased) notes: BTreeMap<String, Vec<ProcessNote>>,
    /// The apps whose secrets were not read because phase leaves them
    /// running, each with one secret variable it declares.
    pub(in crate::runs::phased) unread: BTreeMap<AppName, String>,
}
