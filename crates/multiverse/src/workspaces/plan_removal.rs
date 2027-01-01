//! Plans the removal of a workspace by reading each of its checkouts.

use std::fs;

use super::sorted::Sorted;
use super::{Allow, Entry, Fate, Removal, RemovalPlan, Workspaces};
use crate::backend::Backend;
use crate::error::Error;
use crate::name::WorkspaceName;
use crate::printable::in_quotes;
use crate::record::{Checkout, Workspace};

impl<B: Backend> Workspaces<B> {
    /// Returns what removing the workspace `name` would do, or why it
    /// cannot be removed. It changes nothing.
    ///
    /// The removal stops, unless `allow` permits the loss, when
    ///
    /// - a checkout has uncommitted changes or untracked files
    ///   ([`RemovalPlan::Dirty`]), or stashes ([`RemovalPlan::Stashed`]), and
    ///   `allow.discard_changes` is not set;
    /// - a clone holds commits that origin does not hold
    ///   ([`RemovalPlan::Unpushed`]), and `allow.delete_unmerged` is not set.
    ///
    /// Gitignored files do not block removal.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Store::read`] and of the backend's status
    /// and branch commands.
    ///
    /// [`Store::read`]: crate::Store::read
    pub fn plan_removal(&self, name: &WorkspaceName, allow: Allow) -> Result<RemovalPlan, Error> {
        self.plan_with(name, allow, false)
    }

    /// Plans as [`Workspaces::plan_removal`] does, allowing everything, for
    /// [`Workspaces::plan_archive`](crate::Workspaces::plan_archive).
    pub(crate) fn plan_for_archive(&self, name: &WorkspaceName) -> Result<RemovalPlan, Error> {
        let everything = Allow {
            discard_changes: true,
            delete_unmerged: true,
        };
        self.plan_with(name, everything, true)
    }

    /// Plans as [`Workspaces::plan_removal`] does.
    pub(super) fn plan_with(
        &self,
        name: &WorkspaceName,
        allow: Allow,
        _for_archive: bool,
    ) -> Result<RemovalPlan, Error> {
        let Some(workspace) = self.store.read(name)? else {
            return Ok(RemovalPlan::NotFound);
        };
        let directory = match Entry::at(&workspace.path)? {
            Entry::Link => {
                return Ok(RemovalPlan::Unowned {
                    checkout: workspace.path.clone(),
                    workspace,
                });
            }
            Entry::Present => Fate::Removed,
            Entry::Absent => Fate::Missing,
        };
        let mut checkouts = Vec::new();
        let mut sorted = Sorted::default();
        for checkout in &workspace.checkouts {
            match self.plan_clone(&workspace, checkout, allow, &mut sorted)? {
                Ok(planned) => checkouts.push(planned),
                Err(refusal) => return Ok(refusal.plan(workspace)),
            }
        }
        let Sorted {
            mut changes,
            mut ignored,
            disposables,
            warnings,
            manifest,
        } = sorted;
        if !allow.discard_changes && !changes.is_empty() {
            return Ok(RemovalPlan::Dirty { workspace, changes });
        }
        let ignored_only = ignored.clone();
        changes.append(&mut ignored);
        let workspace_manifest = Some(workspace.manifest_file()).filter(|path| {
            fs::symlink_metadata(path).is_ok_and(|metadata| !metadata.file_type().is_dir())
        });
        Ok(RemovalPlan::Ready(Removal {
            workspace,
            checkouts,
            directory,
            allow,
            disposable: disposables,
            discarded: changes,
            ignored: ignored_only,
            manifest,
            warnings,
            workspace_manifest,
        }))
    }

    /// Reads the changes of the checkout `checkout`, whose directory
    /// exists, and adds each to `sorted`: a change, a disposable path, a
    /// path that only the manifest makes disposable, or another ignored
    /// path. Returns the checkout's disposable paths, relative to it.
    pub(super) fn sort(
        &self,
        workspace: &Workspace,
        checkout: &Checkout,
        allow: Allow,
        sorted: &mut Sorted,
    ) -> Result<Vec<String>, Error> {
        let found = match self.backend.changes(&checkout.path) {
            Err(error @ Error::CommandFailed { .. }) if allow.discard_changes => {
                let found = self.backend.changes_outside_submodules(&checkout.path)?;
                sorted.warnings.push(format!(
                    "git cannot read a submodule of the checkout {}, so mxv lists nothing that its submodules hold: {error}",
                    in_quotes(&checkout.name)
                ));
                found
            }
            read => read?,
        };
        let (set, warning) = self.disposable_set(workspace, checkout);
        sorted.warnings.extend(warning);
        let of_checkout = |item: &String| format!("{}: {item}", checkout.name);
        sorted.changes.extend(found.changed.iter().map(of_checkout));
        let disposable = found
            .ignored
            .iter()
            .filter(|path| sorted.add_ignored(checkout, &set, path))
            .cloned()
            .collect();
        Ok(disposable)
    }
}
