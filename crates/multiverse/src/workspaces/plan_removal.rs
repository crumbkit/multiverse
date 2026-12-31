//! Plans the removal of a workspace by reading each of its checkouts.

use std::fs;

use super::concealed_work::{count_apart, sort_concealed};
use super::sorted::{Inside, Sorted};
use super::{
    Allow, BranchFate, CheckoutRemoval, Entry, Fate, Removal, RemovalKind, RemovalPlan, Workspaces,
};
use crate::archive::named;
use crate::backend::{Backend, INITIALIZING, Listed};
use crate::error::Error;
use crate::name::WorkspaceName;
use crate::overlap::both;
use crate::printable::in_quotes;
use crate::record::{Checkout, Workspace, WorkspaceKind};

/// Reports whether the worktree `checkout`, whose directory exists, has
/// lost its `.git` file, as a `git worktree remove` that stopped partway
/// leaves it. Git cannot read such a checkout, so mxv cannot tell what is
/// left in it.
fn is_partial(checkout: &Checkout) -> Result<bool, Error> {
    Ok(Entry::at(&checkout.path.join(".git"))? == Entry::Absent)
}

/// Returns the refusal of a removal of `workspace` without leave to
/// discard changes, whose worktree named `checkout` [`is_partial`].
fn partial_refusal(workspace: Workspace, checkout: &str) -> RemovalPlan {
    RemovalPlan::Dirty {
        changes: vec![format!(
            "{checkout}: the checkout has no .git, because an earlier removal stopped partway, so mxv cannot tell what is left in it",
            checkout = in_quotes(&checkout)
        )],
        workspace,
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
    ///   not hold, or a clone holds a submodule that git cannot read
    ///   ([`RemovalPlan::Unpushed`]), and `allow.delete_unmerged` is not set;
    /// - a checkout's `HEAD` holds commits that no branch holds
    ///   ([`RemovalPlan::StrayCommits`]), and `allow.delete_unmerged` is not
    ///   set.
    ///
    /// A branch whose commits are all on its base is deleted. A branch
    /// with other commits is deleted only when `allow.delete_unmerged` is
    /// set, and kept otherwise. The comparison reads the base as the
    /// repository last fetched it, so a branch that was merged by
    /// squashing, or merged after the last fetch, reads as unmerged.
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
        self.check_owner(&workspace)?;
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
            if workspace.kind == WorkspaceKind::Clone {
                match self.plan_clone(&workspace, checkout, allow, &mut sorted)? {
                    Ok(planned) => checkouts.push(planned),
                    Err(refusal) => return Ok(refusal.plan(workspace)),
                }
                continue;
            }
            let source = checkout.source.is_dir();
            let entry = Entry::at(&checkout.path)?;
            if entry == Entry::Link {
                return Ok(RemovalPlan::Unowned {
                    checkout: checkout.path.clone(),
                    workspace,
                });
            }
            let listed = if source {
                self.backend
                    .listed_checkout(&checkout.source, &checkout.path)?
            } else {
                None
            };
            if entry == Entry::Present && listed.is_none() {
                return Ok(RemovalPlan::Unowned {
                    checkout: checkout.path.clone(),
                    workspace,
                });
            }
            let mut unlock = false;
            if let Some(reason) = listed.as_ref().and_then(|listed| listed.locked.clone()) {
                if reason != INITIALIZING {
                    return Ok(RemovalPlan::Locked {
                        checkout: checkout.path.clone(),
                        reason,
                        workspace,
                    });
                }
                unlock = true;
            }
            let partial = entry == Entry::Present && is_partial(checkout)?;
            if partial && !allow.discard_changes {
                let checkout = checkout.name.clone();
                return Ok(partial_refusal(workspace, &checkout));
            }
            let (mut disposable, mut apart) = (Vec::new(), Vec::new());
            let stray = if entry == Entry::Present && !partial {
                // With every leave the submodule's warning is enough, and
                // without it an unreadable submodule fails the reading.
                Inside {
                    disposable,
                    apart,
                    unread: _,
                } = self.sort(&workspace, checkout, allow, &mut sorted)?;
                self.backend.stray_commits(&checkout.path, "HEAD")?
            } else {
                self.stray_of_gone(checkout, listed.as_ref())?
            };
            if stray > 0 && !allow.delete_unmerged {
                return Ok(RemovalPlan::StrayCommits {
                    checkout: checkout.path.clone(),
                    commits: stray,
                    workspace,
                });
            }
            if !apart.is_empty() && !allow.delete_unmerged {
                return Ok(RemovalPlan::Unpushed {
                    checkout: checkout.path.clone(),
                    commits: count_apart(&apart),
                    held: self.backend.held_commits(None, &apart, &self.host)?,
                    worktrees: Vec::new(),
                    unread: false,
                    fetched: None,
                    workspace,
                });
            }
            let stray = stray.saturating_add(count_apart(&apart));
            let directory = if entry == Entry::Present {
                Fate::Removed
            } else {
                Fate::Missing
            };
            let (tip, branch) = self.plan_branch(checkout, source, allow)?;
            checkouts.push(CheckoutRemoval {
                checkout: checkout.clone(),
                directory,
                branch,
                tip,
                disposable,
                kind: RemovalKind::Worktree {
                    stray_commits: stray,
                    unlock,
                    partial,
                },
            });
        }
        let Sorted {
            mut changes,
            mut ignored,
            disposables,
            warnings,
            manifest,
            ..
        } = sorted;
        if !allow.discard_changes {
            if !changes.is_empty() {
                return Ok(RemovalPlan::Dirty { workspace, changes });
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
        let workspace_manifest =
            Some(workspace.manifest_file()).filter(|path| fs::symlink_metadata(path).is_ok());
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

    /// Returns the number of commits that no branch holds of the worktree
    /// `checkout`, whose directory is gone. Until a prune the repository still
    /// lists the checkout's `HEAD`, as `listed`, which may name such commits.
    fn stray_of_gone(&self, checkout: &Checkout, listed: Option<&Listed>) -> Result<u32, Error> {
        match listed.and_then(|listed| listed.head.as_deref()) {
            Some(head) => self.backend.stray_commits(&checkout.source, head),
            None => Ok(0),
        }
    }

    /// Returns the tip of the branch of `checkout`, a worktree, and what the
    /// removal does with the branch. `source` says whether its repository is
    /// there.
    fn plan_branch(
        &self,
        checkout: &Checkout,
        source: bool,
        allow: Allow,
    ) -> Result<(Option<String>, BranchFate), Error> {
        let repository = &checkout.source;
        let tip = if source {
            self.backend.branch_tip(repository, &checkout.branch)?
        } else {
            None
        };
        let Some(tip) = tip else {
            return Ok((None, BranchFate::Missing));
        };
        let unmerged = self
            .backend
            .unmerged_commits(repository, &tip, &checkout.base)?;
        let fate = match unmerged {
            Some(0) => BranchFate::Deleted,
            commits if allow.delete_unmerged => BranchFate::DeletedUnmerged { commits },
            commits => BranchFate::KeptUnmerged { commits },
        };
        Ok((Some(tip), fate))
    }

    /// Reads the changes of the checkout `checkout`, whose directory
    /// exists, and adds each to `sorted`: a change, a disposable path, a
    /// path that only the manifest makes disposable, or another ignored
    /// path. Unless `allow` permits discarding changes, it adds what git's
    /// status does not show in the checkout too, as [`sort_concealed`] does. It
    /// returns what [`Inside`] describes.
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
        let mut unread = false;
        let read = found.and_then(|found| Ok((found, inside?)));
        let (found, (mut apart, concealed)) = match read {
            // A submodule that git cannot read stops no removal that may
            // discard what the submodule holds, its commits included. The plan
            // of a clone asks for the leave that is missing.
            Err(error @ Error::CommandFailed { .. })
                if allow.discard_changes
                    && (allow.delete_unmerged || workspace.kind == WorkspaceKind::Clone) =>
            {
                unread = true;
                let found = self.backend.changes_outside_submodules(&checkout.path)?;
                sorted.warnings.push(format!(
                    "git cannot read a submodule of the checkout {}, so mxv lists nothing that its submodules hold: {error}",
                    in_quotes(&checkout.name)
                ));
                (found, (Vec::new(), None))
            }
            read => read?,
        };
        let (set, warning) = self.disposable_set(workspace, checkout);
        sorted.warnings.extend(warning);
        let of_checkout = |item: &String| format!("{}: {item}", checkout.name);
        sorted.changes.extend(found.changed.iter().map(of_checkout));
        let disposable = found
            .ignored
            .into_iter()
            .filter(|path| sorted.add_ignored(checkout, &set, path))
            .collect();
        if let Some(concealed) = concealed {
            let (unseen, held) = sort_concealed(checkout, &set, concealed);
            sorted.add_unseen(unseen);
            apart = held;
        }
        if allow.delete_unmerged && !apart.is_empty() {
            let held = self.backend.held_commits(None, &apart, &self.host)?;
            sorted.warnings.push(format!(
                "the removal deletes commits of the checkout {} that no remote branch holds: {}",
                in_quotes(&checkout.name),
                named(&held)
            ));
        }
        Ok(Inside {
            disposable,
            apart,
            unread,
        })
    }
}
