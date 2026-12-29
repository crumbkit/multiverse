//! Which repository's approval a unit or a task needs, which decides who gets
//! a secret.
//!
//! - What a checkout's `mxv.toml` declares belongs to that checkout's
//!   repository, under the name that the file gives it. Its `cwd` is not asked,
//!   so a repository can never claim the approval of another one.
//! - What the workspace manifest declares belongs to the repository whose
//!   checkout holds its directory, under its name as written.
//! - It belongs to the workspace itself when its directory is in no checkout,
//!   and when the workspace has several checkouts and its manifest may be another
//!   repository's file, as [`Workspace::manifest_trusted`] says.
//!
//! A workspace with one checkout reads one manifest, whose units all run in that
//! checkout, so all of them belong to its repository. Whatever this module cannot
//! place belongs to the workspace, whose approval no other workspace shares.

use std::collections::BTreeMap;
use std::path::Path;

use phase::{
    AppName, GrantScope, Grants, PhaseError, SecretGrants, SecretRead, SecretRequest, WorkspaceId,
};

use super::GrantRepository;
use crate::lookup::checkout_prefix;
use crate::manifest::Manifest;
use crate::needs::Holder;
use crate::phase_plan;
use crate::phase_plan::secrets::TaskSecrets;
use crate::record::{Checkout, Workspace};
use crate::runs::Runs;

/// Where the approval of one unit or task is.
#[derive(Clone, Debug)]
pub(in crate::runs::phased) struct Holding {
    /// The repository or the workspace whose grant files hold it.
    pub(in crate::runs::phased) repository: GrantRepository,
    /// The name of its entry there.
    pub(in crate::runs::phased) entry: AppName,
    /// For what the workspace manifest of several checkouts declares, the scope
    /// of the combined file that an earlier mxv wrote for exactly these
    /// checkouts. Its entry has the same name.
    combined: Option<GrantScope>,
}

/// What a unit or a task belongs to, which needs no stable id.
struct Owner<'w> {
    /// The checkout whose repository it belongs to, or `None` for the workspace
    /// itself.
    checkout: Option<&'w Checkout>,
    /// The name of its entry.
    entry: AppName,
    /// The scope of the combined file, as [`Holding::combined`] holds it.
    combined: Option<GrantScope>,
}

/// Returns the combined scope that an earlier mxv used for the checkouts of
/// `workspace`, or `None` for a workspace without several checkouts, which had
/// none.
fn combined_scope(workspace: &Workspace) -> Option<GrantScope> {
    if !workspace.has_several_checkouts() {
        return None;
    }
    let mut sources: Vec<&Path> = workspace
        .checkouts
        .iter()
        .map(|checkout| checkout.source.as_path())
        .collect();
    sources.sort();
    sources.dedup();
    let names: Vec<String> = sources
        .iter()
        .map(|source| super::repository::name_of(source))
        .collect();
    let checkouts = workspace
        .checkouts
        .iter()
        .map(|checkout| (checkout.source.clone(), checkout_prefix(&checkout.name)));
    let scope = GrantScope::new(
        &names.join("-"),
        sources.iter().map(|source| source.to_path_buf()),
    );
    Some(scope.with_checkouts(checkouts))
}

impl<'w> Owner<'w> {
    /// Returns what the host unit `unit` of `workspace`'s `manifest` belongs to.
    fn of_unit(workspace: &'w Workspace, manifest: &Manifest, unit: &AppName) -> Self {
        if let Some(only) = only_checkout(workspace) {
            return Self::checkout(only, unit.clone());
        }
        match manifest.declared_by.get(unit) {
            Some(Holder::Checkout(folder)) => own_unit(workspace, folder, unit).map_or_else(
                || Self::workspace(unit),
                |(one, own)| Self::checkout(one, own),
            ),
            Some(Holder::Workspace) => match manifest.processes.get(unit) {
                Some(process) => Self::of_workspace_manifest(workspace, &process.cwd, unit),
                None => Self::workspace(unit),
            },
            None => Self::workspace(unit),
        }
    }

    /// Returns what `task` of `workspace` belongs to.
    fn of_task(workspace: &'w Workspace, task: &TaskSecrets) -> Self {
        let entry = task.consumer().entry();
        if let Some(only) = only_checkout(workspace) {
            return Self::checkout(only, entry.clone());
        }
        match task.consumer().checkout() {
            Some(folder) => {
                let mut checkouts = workspace.checkouts.iter();
                let declares = checkouts.find(|checkout| checkout.name == folder);
                declares.map_or_else(
                    || Self::workspace(entry),
                    |checkout| Self::checkout(checkout, entry.clone()),
                )
            }
            None => Self::of_workspace_manifest(workspace, &task.directory(), entry),
        }
    }

    /// Returns what `name` belongs to, which the workspace manifest of
    /// `workspace`, a workspace without exactly one checkout, runs in
    /// `directory`.
    fn of_workspace_manifest(workspace: &'w Workspace, directory: &Path, name: &AppName) -> Self {
        // A file that may be another repository's would choose what gets the
        // approval of the repository that it names in a `cwd`.
        let checkout = running_in(workspace, directory).filter(|_| workspace.manifest_trusted());
        Self {
            checkout,
            entry: name.clone(),
            combined: combined_scope(workspace),
        }
    }

    /// Returns the owner of `entry` in the repository of `checkout`.
    const fn checkout(checkout: &'w Checkout, entry: AppName) -> Self {
        Self {
            checkout: Some(checkout),
            entry,
            combined: None,
        }
    }

    /// Returns the workspace itself as the owner of `entry`.
    fn workspace(entry: &AppName) -> Self {
        Self {
            checkout: None,
            entry: entry.clone(),
            combined: None,
        }
    }

    /// Returns the repository of the checkout, or `None` for the workspace
    /// itself.
    fn repository(&self) -> Option<GrantRepository> {
        self.checkout
            .map(|checkout| GrantRepository::of_source(&checkout.source))
    }

    /// Returns where the approval is, in `workspace`, whose stable id is `id`.
    fn holding(self, workspace: &Workspace, id: &WorkspaceId) -> Holding {
        let own = || GrantRepository::of_workspace(workspace, id);
        let repository = self.repository().unwrap_or_else(own);
        self.held_by(repository)
    }

    /// Returns the approval in the grant files of `repository`.
    fn held_by(self, repository: GrantRepository) -> Holding {
        Holding {
            repository,
            entry: self.entry,
            combined: self.combined,
        }
    }
}

impl Holding {
    /// Returns where the approval of the host unit `unit` of `workspace`'s
    /// `manifest` is. `id` is the workspace's stable id.
    pub(in crate::runs::phased) fn of_unit(
        workspace: &Workspace,
        id: &WorkspaceId,
        manifest: &Manifest,
        unit: &AppName,
    ) -> Self {
        Owner::of_unit(workspace, manifest, unit).holding(workspace, id)
    }

    /// Returns where the approval of `task` of `workspace`, whose stable id is
    /// `id`, is.
    pub(in crate::runs::phased) fn of_task(
        workspace: &Workspace,
        id: &WorkspaceId,
        task: &TaskSecrets,
    ) -> Self {
        Owner::of_task(workspace, task).holding(workspace, id)
    }

    /// Returns what [`Holding::of_unit`] does for a workspace whose record may
    /// hold no stable id. It is then `None` for a unit that belongs to the
    /// workspace itself, because no grant can name the workspace yet.
    pub(super) fn of_known_unit(
        workspace: &Workspace,
        id: Option<&WorkspaceId>,
        manifest: &Manifest,
        unit: &AppName,
    ) -> Option<Self> {
        let owner = Owner::of_unit(workspace, manifest, unit);
        let own = || Some(GrantRepository::of_workspace(workspace, id?));
        let repository = owner.repository().or_else(own)?;
        Some(owner.held_by(repository))
    }
}

/// Returns the checkout of a workspace that has exactly one.
fn only_checkout(workspace: &Workspace) -> Option<&Checkout> {
    match workspace.checkouts.as_slice() {
        [only] => Some(only),
        _ => None,
    }
}

/// Returns the checkout of `workspace` in the folder `folder`, whose `mxv.toml`
/// declares the unit `unit` of the merged manifest, and the name that the file
/// gives the unit.
fn own_unit<'w>(
    workspace: &'w Workspace,
    folder: &str,
    unit: &AppName,
) -> Option<(&'w Checkout, AppName)> {
    let checkout = workspace.checkouts.iter().find(|checkout| {
        checkout.path.file_name().map_or_else(
            || checkout.name == folder,
            |name| name.to_string_lossy() == folder,
        )
    })?;
    let prefix = checkout_prefix(&checkout.name);
    let own = unit.as_str().strip_prefix(&prefix)?.strip_prefix('-')?;
    Some((checkout, own.parse().ok()?))
}

/// Returns the checkout of `workspace` that holds `directory`, as
/// [`phase_plan::placed`] finds the checkout that a process runs in.
fn running_in<'w>(workspace: &'w Workspace, directory: &Path) -> Option<&'w Checkout> {
    let roots = phase_plan::roots(workspace);
    let (root, _) = phase_plan::root_of(&roots, directory)?;
    let mut checkouts = workspace.checkouts.iter();
    checkouts.find(|checkout| checkout.path == root)
}

/// The grant files that one comparison read, each once. Many units share one.
struct Files<G>(Vec<(GrantScope, G)>);

impl<G: Clone> Files<G> {
    /// Returns what `read` gives for `scope`, from the first call for it.
    ///
    /// # Errors
    ///
    /// Returns the error of `read`, which the next call for `scope` tries again.
    fn get(
        &mut self,
        scope: &GrantScope,
        read: impl FnOnce(&GrantScope) -> Result<G, PhaseError>,
    ) -> Result<G, PhaseError> {
        if let Some((_, grants)) = self.0.iter().find(|(known, _)| known == scope) {
            return Ok(grants.clone());
        }
        let grants = read(scope)?;
        self.0.push((scope.clone(), grants.clone()));
        Ok(grants)
    }
}

/// What persons granted, as one comparison reads it from the grant files.
pub(in crate::runs::phased) struct Granted<'r> {
    /// The runs whose phase reads the files.
    runs: &'r Runs,
    /// The permission grants.
    permissions: Files<Grants>,
    /// The secret grants.
    secrets: Files<SecretGrants>,
}

impl<'r> Granted<'r> {
    /// Returns a comparison that read no file yet.
    pub(in crate::runs::phased) const fn new(runs: &'r Runs) -> Self {
        Self {
            runs,
            permissions: Files(Vec::new()),
            secrets: Files(Vec::new()),
        }
    }

    /// Returns the permission grants that hold for the entry of `holding`. The
    /// caller asks them about that entry alone.
    ///
    /// # Errors
    ///
    /// Returns the error of a repository's own file that cannot be read. A
    /// combined file that cannot be read covers nothing.
    pub(in crate::runs::phased) fn permissions(
        &mut self,
        holding: &Holding,
    ) -> Result<Grants, PhaseError> {
        let read = |scope: &GrantScope| Ok(self.runs.phase.granted(scope)?.unwrap_or_default());
        let own = self.permissions.get(holding.repository.scope(), read)?;
        let combined = holding.combined.as_ref();
        let combined = combined.and_then(|scope| self.permissions.get(scope, read).ok());
        Ok(match combined {
            Some(combined) => own.with_workspace_entry(&holding.entry, &combined),
            None => own,
        })
    }

    /// Returns those of `reads`, of the unit or task whose approval `holding`
    /// is, that no person granted, or `None` when the grants cover them all.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Granted::permissions`], for the secret grants.
    pub(in crate::runs::phased) fn missing(
        &mut self,
        holding: &Holding,
        reads: Vec<SecretRead>,
    ) -> Result<Option<SecretRequest>, PhaseError> {
        let requested = BTreeMap::from([(holding.entry.clone(), SecretRequest::from(reads))]);
        let mut missing = self.secrets(holding)?.missing(&requested);
        Ok(missing.remove(&holding.entry))
    }

    /// Returns the secret grants that hold for the entry of `holding`, as
    /// [`Granted::permissions`] does.
    fn secrets(&mut self, holding: &Holding) -> Result<SecretGrants, PhaseError> {
        let read =
            |scope: &GrantScope| Ok(self.runs.phase.secrets_granted(scope)?.unwrap_or_default());
        let own = self.secrets.get(holding.repository.scope(), read)?;
        let combined = holding.combined.as_ref();
        let combined = combined.and_then(|scope| self.secrets.get(scope, read).ok());
        Ok(match combined {
            Some(combined) => own.with_workspace_entry(&holding.entry, &combined),
            None => own,
        })
    }
}

#[cfg(test)]
mod tests;
