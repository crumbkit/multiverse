//! The grants of the permissions that the host units of a workspace's
//! repositories ask for: what they ask for beyond it, the person's yes that
//! widens it, and the revoke that removes it.

use std::collections::BTreeMap;
use std::path::PathBuf;

use phase::{AppName, GrantRequest, Growth, Revoked, WorkspaceId};

use super::id_of_record;
use crate::error::Error;
use crate::manifest::Manifest;
use crate::name::WorkspaceName;
use crate::phase_plan::{self, Unrunnable};
use crate::record::Workspace;
use crate::runs::{Runs, WorkspaceLock};
use crate::store::Store;

mod holding;
mod outside;
mod repository;
mod routine;
#[cfg(test)]
mod tests;

pub(super) use holding::{Granted, Holding};
pub use outside::{AskedUnit, Outside};
pub use repository::GrantRepository;
use routine::Judge;
pub use routine::{AskedWrite, Routine, WriteReason};

/// Permissions that the host units of a repository ask for and a person
/// has not granted, which [`Runs::granting`] returns. It holds no routine
/// access, which needs no yes. Only [`Runs::grant`] adds the permissions to the
/// repository's grant.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PermissionAsk {
    /// The repository, whose grant the units share.
    repository: GrantRepository,
    /// What each unit asks for beyond the grant, under the name that the
    /// repository gives it.
    growth: Growth,
    /// Why each write path of `growth` is not routine, by unit and path.
    reasons: BTreeMap<(AppName, String), WriteReason>,
}

impl PermissionAsk {
    /// Returns what each unit asks for, whose [`Growth::sentences`] the JSON
    /// documents of a list and of a refusal hold.
    #[must_use]
    pub const fn growth(&self) -> &Growth {
        &self.growth
    }

    /// Adds what `other` asks for when it is the ask of the same
    /// repository, such as that of another workspace that contains it,
    /// and reports whether it did. The ask of another repository changes
    /// nothing. Two units that share one approval ask for what either asks for.
    pub fn merge(&mut self, other: &Self) -> bool {
        if !self.repository.same_grant(&other.repository) {
            return false;
        }
        self.growth.merge(&other.growth);
        for (write, reason) in &other.reasons {
            self.reasons.entry(write.clone()).or_insert(*reason);
        }
        true
    }
}

/// Whether the grants of a workspace's repositories cover the permissions of
/// the units that a command selects, as [`Runs::granting`] finds it.
#[derive(Debug)]
pub enum Granting {
    /// The grants cover every selected host unit, or the selection has
    /// none.
    Covered,
    /// Some selected host unit asks for access that is not routine and that its
    /// grant lacks: one ask for each repository, at least one, in name order.
    Asks(Vec<PermissionAsk>),
    /// The manifest declares no unit with the name.
    UnknownProcess(String),
    /// phase cannot run the manifest.
    Unrunnable(Unrunnable),
}

/// What [`Runs::access`] finds about the units that a command selects.
#[derive(Debug)]
pub struct Access {
    /// Whether a person's yes is missing.
    pub granting: Granting,
    /// The routine access of the units, which needs no yes, by repository. It is
    /// empty when the manifest cannot be compared.
    pub routine: Vec<(GrantRepository, Routine)>,
}

/// What the units of a command ask for beyond the grants, one ask for each
/// repository, and their routine access.
pub(super) type Compared = (Vec<PermissionAsk>, Vec<(GrantRepository, Routine)>);

/// Adds `ask` to the ask of the same repository in `asks`, or beside them.
fn add_ask(asks: &mut Vec<PermissionAsk>, ask: PermissionAsk) {
    if !asks.iter_mut().any(|mine| mine.merge(&ask)) {
        asks.push(ask);
    }
}

/// Adds the routine access `allowed` of the entry of `holding` to that of the
/// same repository in `routine`, or beside them.
fn add_routine(
    routine: &mut Vec<(GrantRepository, Routine)>,
    holding: &Holding,
    allowed: phase::Permissions,
) {
    let mut listed = routine.iter_mut();
    let known = listed.find(|(repository, _)| repository.same_grant(&holding.repository));
    if let Some((_, known)) = known {
        known.add(holding.entry.as_str(), allowed);
    } else {
        let mut first = Routine::default();
        first.add(holding.entry.as_str(), allowed);
        routine.push((holding.repository.clone(), first));
    }
}

impl Runs {
    /// Returns what the host units `units` of `workspace`'s `manifest`, by
    /// name, ask for beyond the grants of the repositories that they belong to,
    /// as [`Holding`] finds them, and their routine access beside it. `id` is the
    /// workspace's stable id. Every command that starts, runs or lists units
    /// compares here, so routine access is left out in one place, each unit
    /// judged in its own checkout. A repository with no grant compares as one
    /// that granted nothing. Two units whose entry is one are each compared, and
    /// the ask holds what either asks for.
    pub(super) fn ask_of(
        &self,
        workspace: &Workspace,
        id: &WorkspaceId,
        manifest: &Manifest,
        units: &[AppName],
    ) -> Result<Result<Compared, Unrunnable>, Error> {
        let inputs = self.inputs(workspace, id, manifest);
        let requested = match phase_plan::permissions(&inputs, units) {
            Ok(requested) => requested,
            Err(unrunnable) => return Ok(Err(unrunnable)),
        };
        let mut judge = Judge::new(self.caller.inherited());
        let mut granted = Granted::new(self);
        let (mut asks, mut routine) = (Vec::new(), Vec::new());
        for (app, grant) in requested {
            let holding = Holding::of_unit(workspace, id, manifest, &app);
            let process = manifest.processes.get(&app);
            let placed =
                process.and_then(|process| phase_plan::placed(&inputs, app.as_str(), process).ok());
            let judged = judge.judge(
                grant,
                placed.as_ref().map(|(checkout, _)| checkout.as_path()),
            );
            if let Some(allowed) = judged.routine {
                add_routine(&mut routine, &holding, allowed);
            }
            let Some(asked) = judged.asks else {
                continue;
            };
            let request = BTreeMap::from([(holding.entry.clone(), GrantRequest::from(asked))]);
            let growth = granted
                .permissions(&holding)
                .map_err(|error| self.phase_error(id, error))?
                .growth(&request);
            if growth.is_empty() {
                continue;
            }
            let writes = judged.reasons.into_iter();
            let reasons = writes.map(|(path, reason)| ((holding.entry.clone(), path), reason));
            let ask = PermissionAsk {
                growth,
                reasons: reasons.collect(),
                repository: holding.repository,
            };
            add_ask(&mut asks, ask);
        }
        asks.sort_by(|left, right| left.repository.order().cmp(&right.repository.order()));
        routine.sort_by(|(left, _), (right, _)| left.order().cmp(&right.order()));
        Ok(Ok((asks, routine)))
    }

    /// Returns the stable id of the workspace `name`, which the caller
    /// passes to [`Runs::granting`]. When the record in `store` holds no id,
    /// it mints one and saves the record with it while `lock`, the
    /// workspace's lock, is held, so no other command of the workspace
    /// writes the record meanwhile.
    ///
    /// # Errors
    ///
    /// Returns [`Error::WrongLock`] when `lock` holds another workspace,
    /// [`Error::RecordMissing`] when the record is gone, such as when an
    /// `mxv archive` or `mxv remove` held the lock first and deleted it,
    /// [`Error::ArchiveUnfinished`] when an archive record of the name
    /// holds the mint, and the errors of [`Store::read`] and
    /// [`Store::update`].
    pub fn stable_id(
        &self,
        lock: &WorkspaceLock,
        store: &Store,
        name: &WorkspaceName,
    ) -> Result<WorkspaceId, Error> {
        lock.check(name)?;
        let record = store
            .read(name)?
            .ok_or_else(|| Error::RecordMissing { name: name.clone() })?;
        id_of_record(store, record)
    }

    /// Returns whether the host units that `names` select in `manifest`, with
    /// their dependencies, or every unit when `names` is empty, need a person's
    /// yes, as [`Runs::access`] finds it.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Runs::access`].
    pub fn granting(
        &self,
        id: &WorkspaceId,
        workspace: &Workspace,
        manifest: &Manifest,
        names: &[String],
    ) -> Result<Granting, Error> {
        let access = self.access(id, workspace, manifest, names)?;
        Ok(access.granting)
    }

    /// Returns whether the grants of `workspace`'s repositories cover the
    /// permissions of the host units that `names` select in `manifest`,
    /// with their dependencies, or of every unit when `names` is empty, and the
    /// routine access of those units, which needs no grant. A unit asks for a
    /// yes when it would run outside the sandbox and its grant does not say so,
    /// or when its permissions hold a secret or a write path outside the build
    /// folders that the grant lacks. Permissions that stay the same or shrink
    /// ask for nothing. `id` is the workspace's
    /// stable id, which [`Runs::stable_id`] returns. It writes nothing.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Phase`] when the grant file of a repository whose unit
    /// asks for more than routine access cannot be read.
    pub fn access(
        &self,
        id: &WorkspaceId,
        workspace: &Workspace,
        manifest: &Manifest,
        names: &[String],
    ) -> Result<Access, Error> {
        let without = |granting| Access {
            granting,
            routine: Vec::new(),
        };
        let order = match manifest.selection(names) {
            Ok(selected) => selected.units,
            Err(unknown) => return Ok(without(Granting::UnknownProcess(unknown.into_name()))),
        };
        Ok(match self.ask_of(workspace, id, manifest, &order)? {
            Ok((asks, routine)) => Access {
                granting: if asks.is_empty() {
                    Granting::Covered
                } else {
                    Granting::Asks(asks)
                },
                routine,
            },
            Err(unrunnable) => without(Granting::Unrunnable(unrunnable)),
        })
    }

    /// Adds what `ask` names to the grant of its repository, which mxv
    /// calls only after a person at a terminal answered yes. The grant only
    /// grows, and every workspace that contains the repository shares it.
    ///
    /// # Errors
    ///
    /// Returns [`Error::GrantsBusy`] when another grant holds the grant
    /// file's lock, [`Error::Unwritable`] when it cannot be written, and
    /// [`Error::Phase`] when it cannot be read.
    pub fn grant(&self, ask: &PermissionAsk) -> Result<(), Error> {
        self.phase
            .grant(ask.repository.scope(), &ask.growth)
            .map(drop)
            .map_err(|error| Error::of_phase(error, PathBuf::new()))
    }

    /// Reports which grants `repository` holds: a permission grant or a secret
    /// grant, in its own files or in a combined file that an earlier mxv wrote
    /// for several checkouts, one of them of this repository. It takes no lock
    /// and writes nothing.
    #[must_use]
    pub fn held(&self, repository: &GrantRepository) -> Revoked {
        self.phase.held(repository.scope())
    }

    /// Removes the permission grant and the secret grant of `repository`,
    /// which mxv calls only when a person asked for it, and reports which
    /// of the two existed. It first removes each combined file that names the
    /// repository. Units that run keep running, and the next `up` or `restart`
    /// asks again, in every workspace that contains the repository.
    ///
    /// # Errors
    ///
    /// The list is never empty. It holds [`Error::GrantsBusy`] alone when
    /// another grant holds a grant file's lock. Otherwise it holds
    /// [`Error::Unwritable`] for each file that cannot be removed, and
    /// [`Error::Phase`] for each file that may name the repository and cannot
    /// be opened.
    pub fn revoke(&self, repository: &GrantRepository) -> Result<Revoked, Vec<Error>> {
        self.phase.revoke(repository.scope()).map_err(|failed| {
            let failed = failed.into_iter();
            failed
                .map(|error| Error::of_phase(error, PathBuf::new()))
                .collect()
        })
    }
}
