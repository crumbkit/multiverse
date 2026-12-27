//! The grant of the permissions that the host units of a workspace's
//! repository ask for: what they ask for beyond it, the person's yes that
//! widens it, and the revoke that removes it.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use phase::{AppName, GrantPlace, GrantRequest, GrantScope, Growth, Revoked, WorkspaceId};

use super::id_of_record;
use crate::error::Error;
use crate::lookup::checkout_prefix;
use crate::manifest::Manifest;
use crate::name::WorkspaceName;
use crate::needs::Holder;
use crate::phase_plan::{self, Unrunnable};
use crate::record::Workspace;
use crate::runs::{Runs, WorkspaceLock};
use crate::store::Store;

mod outside;
mod repository;
mod routine;
#[cfg(test)]
mod tests;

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
    /// The repositories whose grant the units share.
    scope: GrantScope,
    /// What each unit asks for beyond the grant.
    growth: Growth,
    /// Why each write path of `growth` is not routine, by unit and path.
    reasons: BTreeMap<(AppName, String), WriteReason>,
    /// The repository's name as a person knows it, such as its folder.
    repository: String,
}

impl PermissionAsk {
    /// Returns the repository's name, such as its folder name, or the
    /// folder names of a workspace's several checkouts joined by `+`.
    #[must_use]
    pub fn repository(&self) -> &str {
        &self.repository
    }

    /// Returns the source directories of the repositories, sorted.
    #[must_use]
    pub fn paths(&self) -> &[PathBuf] {
        self.scope.paths()
    }

    /// Returns what each unit asks for, whose [`Growth::sentences`] the JSON
    /// documents of a list and of a refusal hold.
    #[must_use]
    pub const fn growth(&self) -> &Growth {
        &self.growth
    }

    /// Adds what `other` asks for when it is the ask of the same
    /// repositories, such as that of another workspace of the repository,
    /// and reports whether it did. The ask of other repositories changes
    /// nothing.
    pub fn merge(&mut self, other: &Self) -> bool {
        if self.scope != other.scope {
            return false;
        }
        self.growth.merge(&other.growth);
        for (write, reason) in &other.reasons {
            self.reasons.entry(write.clone()).or_insert(*reason);
        }
        true
    }
}

/// Whether the grant of a workspace's repository covers the permissions of
/// the units that a command selects, as [`Runs::granting`] finds it.
#[derive(Debug)]
pub enum Granting {
    /// The grant covers every selected host unit, or the selection has
    /// none.
    Covered,
    /// Some selected host unit asks for access that is not routine and that its
    /// grant lacks.
    Asks(PermissionAsk),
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
    /// The routine access of the units, which needs no yes. It is empty when
    /// the manifest cannot be compared.
    pub routine: Routine,
}

/// Returns the grant scope of `workspace`, whose stable id is `id`: the
/// sorted source directories of its checkouts, labelled with their folder
/// names, or its own stable id when it has no checkout. A workspace of
/// several checkouts also names each checkout's source and folder prefix.
/// Every workspace of the same repositories in the same folders shares the
/// scope, and so its grant.
pub(super) fn grant_scope(workspace: &Workspace, id: &WorkspaceId) -> (GrantScope, String) {
    checkouts_scope(workspace).unwrap_or_else(|| {
        let name = workspace.name.as_str().to_owned();
        (GrantScope::new(&name, [PathBuf::from(id.as_str())]), name)
    })
}

/// Returns the grant scope of `workspace`'s checkouts, as [`grant_scope`]
/// does, or `None` when it has no checkout.
fn checkouts_scope(workspace: &Workspace) -> Option<(GrantScope, String)> {
    let mut sources: Vec<&Path> = workspace
        .checkouts
        .iter()
        .map(|checkout| checkout.source.as_path())
        .collect();
    sources.sort();
    sources.dedup();
    if sources.is_empty() {
        return None;
    }
    let names: Vec<String> = sources
        .iter()
        .map(|source| {
            source.file_name().map_or_else(
                || source.display().to_string(),
                |name| name.to_string_lossy().into_owned(),
            )
        })
        .collect();
    // A unit's merged name comes from its checkout's folder, so the scope
    // names the folder.
    let checkouts = workspace
        .has_several_checkouts()
        .then(|| {
            workspace
                .checkouts
                .iter()
                .map(|checkout| (checkout.source.clone(), checkout_prefix(&checkout.name)))
        })
        .into_iter()
        .flatten();
    Some((
        GrantScope::new(
            &names.join("-"),
            sources.iter().map(|source| source.to_path_buf()),
        )
        .with_checkouts(checkouts),
        names.join("+"),
    ))
}

/// Returns the checkout of the unit `unit` of `workspace`'s merged
/// `manifest`, which a grant entry names: the source directory of the
/// checkout whose `mxv.toml` declares it, or the workspace manifest. It is
/// `None` when the manifest names no file for the unit, such as a manifest
/// read from one file, or when no checkout of the workspace is in the
/// folder that it names.
pub(super) fn place_of(
    workspace: &Workspace,
    manifest: &Manifest,
    unit: &str,
) -> Option<GrantPlace> {
    match manifest.declared_by.get(unit)? {
        Holder::Workspace => Some(GrantPlace::Workspace),
        Holder::Checkout(folder) => workspace
            .checkouts
            .iter()
            .find(|checkout| {
                checkout.path.file_name().map_or_else(
                    || checkout.name == *folder,
                    |name| name.to_string_lossy() == folder.as_str(),
                )
            })
            .map(|checkout| GrantPlace::Checkout(checkout.source.clone())),
    }
}

impl Runs {
    /// Returns what the host units `units` of `workspace`'s `manifest`, by
    /// name, ask for beyond the grant of the workspace's repository, whose
    /// stable id is `id`, or `None` when nothing needs a person's yes, and their
    /// routine access beside it. Every command that starts, runs or lists units
    /// compares here, so routine access is left out in one place, each unit
    /// judged in its own checkout. A repository with no grant compares as one
    /// that granted nothing.
    pub(super) fn ask_of(
        &self,
        workspace: &Workspace,
        id: &WorkspaceId,
        manifest: &Manifest,
        units: &[AppName],
    ) -> Result<Result<(Option<PermissionAsk>, Routine), Unrunnable>, Error> {
        let inputs = self.inputs(workspace, id, manifest);
        let requested = match phase_plan::permissions(&inputs, units) {
            Ok(requested) => requested,
            Err(unrunnable) => return Ok(Err(unrunnable)),
        };
        let mut routine = Routine::default();
        if requested.is_empty() {
            return Ok(Ok((None, routine)));
        }
        let (scope, repository) = grant_scope(workspace, id);
        let mut judge = Judge::new(self.caller.inherited());
        let mut asks = BTreeMap::new();
        let mut reasons = BTreeMap::new();
        for (app, grant) in requested {
            let from = place_of(workspace, manifest, app.as_str());
            let process = manifest.processes.get(&app);
            let placed =
                process.and_then(|process| phase_plan::placed(&inputs, app.as_str(), process).ok());
            let judged = judge.judge(
                grant,
                placed.as_ref().map(|(checkout, _)| checkout.as_path()),
            );
            if let Some(allowed) = judged.routine {
                routine.add(app.as_str(), scope.entry_place(from.clone()), allowed);
            }
            let writes = judged.reasons.into_iter();
            reasons.extend(writes.map(|(path, reason)| ((app.clone(), path), reason)));
            if let Some(grant) = judged.asks {
                asks.insert(app, GrantRequest::new(grant, from));
            }
        }
        let growth = self
            .phase
            .granted(&scope)
            .map_err(|error| self.phase_error(id, error))?
            .unwrap_or_default()
            .growth(&asks);
        let ask = (!growth.is_empty()).then_some(PermissionAsk {
            scope,
            growth,
            reasons,
            repository,
        });
        Ok(Ok((ask, routine)))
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

    /// Returns whether the grant of `workspace`'s repository covers the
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
    /// Returns [`Error::Phase`] when the grant file cannot be read.
    pub fn access(
        &self,
        id: &WorkspaceId,
        workspace: &Workspace,
        manifest: &Manifest,
        names: &[String],
    ) -> Result<Access, Error> {
        let without = |granting| Access {
            granting,
            routine: Routine::default(),
        };
        let order = match manifest.selection(names) {
            Ok(selected) => selected.units,
            Err(unknown) => return Ok(without(Granting::UnknownProcess(unknown.into_name()))),
        };
        Ok(match self.ask_of(workspace, id, manifest, &order)? {
            Ok((ask, routine)) => Access {
                granting: ask.map_or(Granting::Covered, Granting::Asks),
                routine,
            },
            Err(unrunnable) => without(Granting::Unrunnable(unrunnable)),
        })
    }

    /// Adds what `ask` names to the grant of its repository, which mxv
    /// calls only after a person at a terminal answered yes. The grant only
    /// grows, and every workspace of the repository shares it.
    ///
    /// # Errors
    ///
    /// Returns [`Error::GrantsBusy`] when another grant holds the grant
    /// file's lock, [`Error::Unwritable`] when it cannot be written, and
    /// [`Error::Phase`] when it cannot be read.
    pub fn grant(&self, ask: &PermissionAsk) -> Result<(), Error> {
        self.phase
            .grant(&ask.scope, &ask.growth)
            .map(drop)
            .map_err(|error| Error::of_phase(error, PathBuf::new()))
    }

    /// Reports whether `repository` holds a permission grant or a secret
    /// grant, counting one that an mxv before checkout folders wrote for
    /// the same repositories. It takes no lock and writes nothing.
    #[must_use]
    pub fn holds(&self, repository: &GrantRepository) -> bool {
        repository.scopes().any(|scope| self.phase.holds(scope))
    }

    /// Removes the permission grant and the secret grant of `repository`,
    /// which mxv calls only when a person asked for it, and reports which
    /// of the two existed. For a workspace of several checkouts it also
    /// removes the grants that an mxv before checkout folders wrote for the
    /// same repositories, which no `up` reads any more. Units that run keep
    /// running, and the next `up` or `restart` asks again.
    ///
    /// # Errors
    ///
    /// Returns [`Error::GrantsBusy`] when another grant holds a grant
    /// file's lock, and [`Error::Unwritable`] when a file cannot be
    /// removed.
    pub fn revoke(&self, repository: &GrantRepository) -> Result<Revoked, Error> {
        let mut revoked = Revoked::default();
        for scope in repository.scopes() {
            let removed = self
                .phase
                .revoke(scope)
                .map_err(|error| Error::of_phase(error, PathBuf::new()))?;
            revoked.permissions |= removed.permissions;
            revoked.secrets |= removed.secrets;
        }
        Ok(revoked)
    }
}
