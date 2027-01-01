//! Plans the removal of a workspace by reading each of its checkouts.

use std::fs;

use super::concealed_work::{apart_of, sort_concealed};
use super::sorted::{Inside, Sorted};
use super::{Allow, Entry, Fate, Removal, RemovalPlan, Workspaces};
use crate::backend::{Backend, Concealed, Repositories, Unread};
use crate::error::Error;
use crate::name::WorkspaceName;
use crate::overlap::both;
use crate::printable::in_quotes;
use crate::record::{Checkout, Workspace};

/// Returns the refusal of a removal of `workspace` for `changes`.
const fn dirty(
    workspace: Workspace,
    changes: Vec<String>,
    uncounted_submodule: bool,
) -> RemovalPlan {
    RemovalPlan::Dirty {
        workspace,
        changes,
        uncounted_submodule,
    }
}

impl<B: Backend> Workspaces<B> {
    /// Returns what removing the workspace `name` would do, or why it
    /// cannot be removed. It changes nothing.
    ///
    /// The removal stops, unless `allow` permits the loss, when
    ///
    /// - a checkout has uncommitted changes or untracked files
    ///   ([`RemovalPlan::Dirty`]), or ignored files outside [`DISPOSABLE`]
    ///   ([`RemovalPlan::IgnoredFiles`]), and `allow.discard_changes` is
    ///   not set. The same holds for work that `git status` does not show in
    ///   the checkout, which [`Backend::concealed`] reads, such as a stash or
    ///   an ignored file of a submodule. With `allow.discard_changes` the plan
    ///   does not look for it;
    /// - a clone or a submodule of a checkout holds commits that origin does
    ///   not hold, a repository in a checkout that git does not track holds
    ///   commits that no remote of it holds, or a checkout has a part that mxv
    ///   cannot read ([`RemovalPlan::Unpushed`]), and `allow.delete_unmerged`
    ///   is not set.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Store::read`] and of the backend's status
    /// and branch commands.
    ///
    /// [`DISPOSABLE`]: crate::DISPOSABLE
    /// [`Store::read`]: crate::Store::read
    pub fn plan_removal(&self, name: &WorkspaceName, allow: Allow) -> Result<RemovalPlan, Error> {
        self.plan_with(name, allow, false)
    }

    /// Plans as [`Workspaces::plan_removal`] does. `for_archive` is that of
    /// [`Sorted`].
    pub(super) fn plan_with(
        &self,
        name: &WorkspaceName,
        allow: Allow,
        for_archive: bool,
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
        let mut sorted = Sorted {
            for_archive,
            ..Sorted::default()
        };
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
            uncounted_submodule,
            ..
        } = sorted;
        if !allow.discard_changes {
            if !changes.is_empty() {
                return Ok(dirty(workspace, changes, uncounted_submodule));
            }
            if !ignored.is_empty() {
                return Ok(RemovalPlan::IgnoredFiles {
                    workspace,
                    paths: ignored,
                    warnings,
                });
            }
        }
        let ignored_only = ignored.clone();
        changes.append(&mut ignored);
        let workspace_manifest = Some(workspace.manifest_file()).filter(|path| {
            fs::symlink_metadata(path).is_ok_and(|metadata| metadata.file_type().is_file())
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
    /// path. Unless `allow` permits discarding changes, it adds what git's
    /// status does not show in the checkout too, as [`sort_concealed`] does. It
    /// returns what [`Inside`] describes, which is empty but for the disposable
    /// paths when the plan is for an archive.
    pub(super) fn sort(
        &self,
        workspace: &Workspace,
        checkout: &Checkout,
        allow: Allow,
        sorted: &mut Sorted,
    ) -> Result<Inside, Error> {
        let for_archive = sorted.for_archive;
        // Neither read writes anything, and the first failure is the status's.
        let (found, inside) = both(
            || self.backend.changes(&checkout.path),
            || self.read_inside(checkout, allow, for_archive),
        );
        let read = found.and_then(|found| Ok((found, inside?)));
        let (found, concealed) = match read {
            // A submodule that git cannot read stops no removal that may
            // discard what the submodule holds, its commits included. The plan
            // of a clone asks for the leave that is missing.
            Err(error @ Error::CommandFailed { .. }) if allow.discard_changes => {
                let found = self.backend.changes_outside_submodules(&checkout.path)?;
                sorted.warnings.push(format!(
                    "git cannot read a submodule of the checkout {}, so mxv lists nothing that its submodules hold: {error}",
                    in_quotes(&checkout.name)
                ));
                let concealed = (!for_archive).then(|| Concealed {
                    unread: vec![Unread::Submodule],
                    ..Concealed::default()
                });
                (found, concealed)
            }
            read => read?,
        };
        let (set, warning) = self.disposable_set(workspace, checkout);
        sorted.warnings.extend(warning);
        let of_checkout = |item: &String| format!("{}: {item}", checkout.name);
        sorted.changes.extend(found.changed.iter().map(of_checkout));
        let ignored = found.ignored.iter();
        let mut inside = Inside {
            disposable: ignored
                .filter(|path| sorted.add_ignored(checkout, &set, path))
                .cloned()
                .collect(),
            ..Inside::default()
        };
        let Some(mut concealed) = concealed else {
            return Ok(inside);
        };
        let Repositories { held, unread } =
            self.untracked_repositories(workspace, checkout, &found, &set, &concealed)?;
        inside.repositories = held;
        inside.unread = std::mem::take(&mut concealed.unread);
        // Both readings name a folder of a submodule whose `.git` is no repository.
        let twice = |one: &Unread| inside.unread.iter().any(|named| named.stands_for(one));
        let new: Vec<_> = unread.into_iter().filter(|one| !twice(one)).collect();
        inside.unread.extend(new);
        inside.apart = if allow.discard_changes {
            apart_of(concealed)
        } else {
            let (unseen, apart) = sort_concealed(checkout, &set, concealed);
            sorted.add_unseen(unseen);
            // The changes of such a submodule go with the checkout too.
            for one in inside.unread.iter().filter(|one| one.hides_changes()) {
                sorted.changes.push(format!("{}: {one}", checkout.name));
                sorted.uncounted_submodule = true;
            }
            apart
        };
        self.warn_of_commits(checkout, allow, &inside, sorted)?;
        Ok(inside)
    }
}
