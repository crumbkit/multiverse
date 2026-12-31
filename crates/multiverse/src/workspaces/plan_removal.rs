//! Plans the removal of a workspace by reading each of its checkouts.

use std::fs;

use super::concealed_work::{apart_of, sort_concealed};
use super::sorted::{Inside, Sorted};
use super::{
    Allow, BranchFate, CheckoutRemoval, Entry, Fate, Removal, RemovalKind, RemovalPlan, Workspaces,
};
use crate::backend::{Backend, Concealed, INITIALIZING, Listed, Repositories, Unread};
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
    let change = format!(
        "{checkout}: the checkout has no .git, because an earlier removal stopped partway, so mxv cannot tell what is left in it",
        checkout = in_quotes(&checkout)
    );
    dirty(workspace, vec![change], false)
}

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
    ///   is not set;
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
            let inside = match entry {
                Entry::Present if partial => {
                    self.inside_partial(&workspace, checkout, allow, &mut sorted)?
                }
                Entry::Present => self.sort(&workspace, checkout, allow, &mut sorted)?,
                Entry::Absent | Entry::Link => Inside::default(),
            };
            let readable = entry == Entry::Present && !partial;
            let stray = self.stray_of(checkout, listed.as_ref(), readable)?;
            if stray > 0 && !allow.delete_unmerged {
                return Ok(RemovalPlan::StrayCommits {
                    checkout: checkout.path.clone(),
                    commits: stray,
                    workspace,
                });
            }
            let commits = inside.count();
            if sorted.refuses(allow, commits, inside.needs_leave()) {
                return Ok(RemovalPlan::Unpushed {
                    checkout: checkout.path.clone(),
                    commits,
                    held: self.held_inside(&inside)?,
                    worktrees: Vec::new(),
                    unread: inside.unread,
                    fetched: None,
                    workspace,
                });
            }
            let stray = stray.saturating_add(commits);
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
                kind: RemovalKind::Worktree {
                    stray_commits: stray,
                    unlock,
                    partial,
                },
                apart: inside.apart_commits(),
                disposable: inside.disposable,
                unread: inside.unread,
            });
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
    /// `checkout`. When git cannot read its directory, because the directory or
    /// its `.git` is gone, the repository still lists the checkout's `HEAD` until
    /// a prune, as `listed`, which may name such commits.
    fn stray_of(
        &self,
        checkout: &Checkout,
        listed: Option<&Listed>,
        readable: bool,
    ) -> Result<u32, Error> {
        if readable {
            return self.backend.stray_commits(&checkout.path, "HEAD");
        }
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
            Err(error @ Error::CommandFailed { .. })
                if allow.discard_changes
                    && (allow.delete_unmerged || workspace.kind == WorkspaceKind::Clone) =>
            {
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
