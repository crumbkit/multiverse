//! Secret grants of a workspace's repositories: the repository/workspace scope
//! ([`GrantRepository`]), which repository's approval each unit or task needs
//! (`Holding` / `Granted`), the stable id that keys them, whether a repository
//! holds a grant, and the revoke that removes it.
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
use std::path::{Path, PathBuf};

use phase::{
    AppName, GrantScope, PhaseError, Revoked, SecretGrants, SecretRead, SecretRequest, WorkspaceId,
};

use super::id_of_record;
use crate::error::Error;
use crate::lookup::checkout_prefix;
use crate::manifest::Manifest;
use crate::name::WorkspaceName;
use crate::needs::Holder;
use crate::phase_plan;
use crate::phase_plan::secrets::TaskSecrets;
use crate::record::{Checkout, Workspace};
use crate::runs::{Runs, WorkspaceLock};
use crate::store::Store;

/// A repository whose units share one grant in every workspace that contains
/// it, or a workspace whose own units belong to no repository. A repository is
/// the source of its checkouts, so a fork and a second clone each have a grant
/// of their own.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GrantRepository {
    /// The scope that names the grant files.
    scope: GrantScope,
    /// The name as a person knows it: the repository's folder, or the
    /// workspace's name.
    name: String,
    /// Whether it is a workspace.
    workspace: bool,
}

/// Returns the name of the repository at `source`, its folder.
fn name_of(source: &Path) -> String {
    source.file_name().map_or_else(
        || source.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    )
}

impl GrantRepository {
    /// Returns each repository of `workspace` once, in name order, and then the
    /// workspace itself when its record holds a stable id. Without one, no grant
    /// can name the workspace.
    #[must_use]
    pub fn of(workspace: &Workspace) -> Vec<Self> {
        let mut all: Vec<Self> = Vec::new();
        for checkout in &workspace.checkouts {
            let repository = Self::of_source(&checkout.source);
            if !all.iter().any(|known| known.same_grant(&repository)) {
                all.push(repository);
            }
        }
        all.sort_by(|left, right| left.order().cmp(&right.order()));
        let id = workspace.id.as_ref();
        all.extend(id.map(|id| Self::of_workspace(workspace, id)));
        all
    }

    /// Returns the repository at `source`.
    fn of_source(source: &Path) -> Self {
        let name = name_of(source);
        Self {
            scope: GrantScope::new(&name, [source.to_path_buf()]),
            name,
            workspace: false,
        }
    }

    /// Returns `workspace` itself, whose stable id is `id`.
    fn of_workspace(workspace: &Workspace, id: &WorkspaceId) -> Self {
        let name = workspace.name.as_str().to_owned();
        Self {
            scope: GrantScope::new(&name, [PathBuf::from(id.as_str())]),
            name,
            workspace: true,
        }
    }

    /// Returns the scope that names the grant files.
    pub(in crate::runs::phased) const fn scope(&self) -> &GrantScope {
        &self.scope
    }

    /// Reports whether `other` names the same grant, so a revoke of the
    /// two removes one.
    #[must_use]
    pub fn same_grant(&self, other: &Self) -> bool {
        self.scope == other.scope
    }

    /// Returns the repository's name, such as its folder name, or the
    /// workspace's name.
    #[must_use]
    pub fn repository(&self) -> &str {
        &self.name
    }

    /// Reports whether this is a workspace, whose grant no other workspace
    /// shares.
    #[must_use]
    pub const fn is_workspace(&self) -> bool {
        self.workspace
    }

    /// Returns the source directory of the repository, or the stable id of the
    /// workspace.
    #[must_use]
    pub fn paths(&self) -> &[PathBuf] {
        self.scope.paths()
    }

    /// Returns what lists and questions order repositories by: the name, and
    /// then the path, with the workspaces after every repository.
    #[must_use]
    pub fn order(&self) -> (bool, &str, &[PathBuf]) {
        (self.workspace, &self.name, self.paths())
    }
}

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
    let names: Vec<String> = sources.iter().map(|source| name_of(source)).collect();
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
    /// The secret grants.
    secrets: Files<SecretGrants>,
}

impl<'r> Granted<'r> {
    /// Returns a comparison that read no file yet.
    pub(in crate::runs::phased) const fn new(runs: &'r Runs) -> Self {
        Self {
            runs,
            secrets: Files(Vec::new()),
        }
    }

    /// Returns those of `reads`, of the unit or task whose approval `holding`
    /// is, that no person granted, or `None` when the grants cover them all.
    ///
    /// # Errors
    ///
    /// Returns the error of a repository's own file that cannot be read. A
    /// combined file that cannot be read covers nothing.
    pub(in crate::runs::phased) fn missing(
        &mut self,
        holding: &Holding,
        reads: Vec<SecretRead>,
    ) -> Result<Option<SecretRequest>, PhaseError> {
        let requested = BTreeMap::from([(holding.entry.clone(), SecretRequest::from(reads))]);
        let mut missing = self.secrets(holding)?.missing(&requested);
        Ok(missing.remove(&holding.entry))
    }

    /// Returns the secret grants that hold for the entry of `holding`.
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

impl Runs {
    /// Returns the stable id of the workspace `name`, which callers pass to
    /// secret-grant checks. When the record in `store` holds no id, it mints
    /// one and saves the record with it while `lock`, the workspace's lock,
    /// is held, so no other command of the workspace writes the record
    /// meanwhile.
    ///
    /// # Errors
    ///
    /// Returns [`Error::WrongLock`] when `lock` holds another workspace,
    /// [`Error::RecordMissing`] when the record is gone, such as when an
    /// `mxv archive` or `mxv remove` held the lock first and deleted it,
    /// and the errors of [`Store::read`] and [`Store::update`].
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

    /// Reports whether `repository` holds a secret grant, in its own file or
    /// in a combined file that an earlier mxv wrote for several checkouts,
    /// one of them of this repository. It takes no lock and writes nothing.
    #[must_use]
    pub fn held(&self, repository: &GrantRepository) -> Revoked {
        self.phase.held(repository.scope())
    }

    /// Removes the secret grant of `repository`, which mxv calls only when a
    /// person asked for it, and reports whether one existed. It first removes
    /// each combined file that names the repository. Units that run keep
    /// running, and the next `up` or `restart` asks again, in every workspace
    /// that contains the repository.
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

#[cfg(test)]
#[path = "grants/tests.rs"]
mod tests;

#[cfg(test)]
#[path = "grants/holding/tests.rs"]
mod holding_tests;
