//! Plans the removal of a workspace by reading each of its checkouts.

use std::fs;
use std::mem;

use super::concealed_work::{count_apart, sort_concealed};
use super::{
    Allow, BranchFate, CheckoutRemoval, Entry, Fate, Removal, RemovalKind, RemovalPlan, Workspaces,
};
use crate::archive::named;
use crate::backend::{Backend, INITIALIZING, SubmoduleWork};
use crate::disposable::{DisposableSet, DisposableSource};
use crate::error::Error;
use crate::name::WorkspaceName;
use crate::overlap::both;
use crate::printable::in_quotes;
use crate::record::{Checkout, Workspace, WorkspaceKind};

/// The changes and ignored paths of a workspace's checkouts, sorted by what
/// a removal does with them.
#[derive(Debug, Default)]
pub(super) struct Sorted {
    /// The uncommitted changes and untracked paths.
    pub(super) changes: Vec<String>,
    /// The ignored paths outside the disposable set.
    pub(super) ignored: Vec<String>,
    /// The disposable paths.
    pub(super) disposables: Vec<String>,
    /// Why a checkout's disposable set holds fewer globs than its manifest
    /// declares.
    pub(super) warnings: Vec<String>,
    /// The disposable paths that only the manifest makes disposable.
    pub(super) manifest: Vec<String>,
    /// Whether git cannot read a submodule of the checkout that was sorted
    /// last.
    pub(super) unread: bool,
    /// The submodules of the checkout that was sorted last that hold commits
    /// which [`Backend::unpushed_commits`] leaves out.
    pub(super) apart: Vec<SubmoduleWork>,
    /// Whether the plan is for an archive, which reads what the submodules hold
    /// by itself, so the plan does not look for it.
    pub(super) for_archive: bool,
    /// How many of `changes`, and of `ignored`, each at the front, git's status
    /// of the checkout does not show.
    unseen: (usize, usize),
}

/// Puts `new` into `list` after its first `at` items, and counts them in `at`.
fn put(list: &mut Vec<String>, at: &mut usize, new: Vec<String>) {
    let added = new.len();
    list.splice(*at..*at, new);
    *at += added;
}

impl Sorted {
    /// Adds `unseen`, the work of a checkout that git's status does not show.
    /// Its changes and ignored paths go before those that the status shows,
    /// because a refusal names only the first ones.
    fn add_unseen(&mut self, unseen: Self) {
        put(&mut self.changes, &mut self.unseen.0, unseen.changes);
        put(&mut self.ignored, &mut self.unseen.1, unseen.ignored);
        self.disposables.extend(unseen.disposables);
        self.manifest.extend(unseen.manifest);
    }

    /// Adds `path`, an ignored path relative to `checkout`, as `set` sorts it,
    /// and returns whether it is disposable. A directory that holds a `.git`
    /// entry may hold a repository with unpushed work, so it is never deleted
    /// without the caller's leave.
    pub(super) fn add_ignored(
        &mut self,
        checkout: &Checkout,
        set: &DisposableSet,
        path: &str,
    ) -> bool {
        let named = format!("{}: {path}", checkout.name);
        let source = set.source(path);
        if source.is_none() || crate::disk::keep_reason(&checkout.path, path).is_some() {
            self.ignored.push(named);
            return false;
        }
        if source == Some(DisposableSource::Manifest) {
            self.manifest.push(named.clone());
        }
        self.disposables.push(named);
        true
    }
}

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
            let mut disposable = Vec::new();
            let stray = if entry == Entry::Present && !partial {
                disposable = self.sort(&workspace, checkout, allow, &mut sorted)?;
                self.backend.stray_commits(&checkout.path, "HEAD")?
            } else {
                // The directory is gone, but until a prune the repository
                // still holds the checkout's `HEAD`, which may name commits
                // that no branch holds.
                match listed.as_ref().and_then(|listed| listed.head.as_deref()) {
                    Some(head) => self.backend.stray_commits(&checkout.source, head)?,
                    None => 0,
                }
            };
            if stray > 0 && !allow.delete_unmerged {
                return Ok(RemovalPlan::StrayCommits {
                    checkout: checkout.path.clone(),
                    commits: stray,
                    workspace,
                });
            }
            let apart = mem::take(&mut sorted.apart);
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
    /// also adds the submodules whose commits need leave of their own. It returns
    /// the checkout's disposable paths, relative to it, without its submodules'.
    pub(super) fn sort(
        &self,
        workspace: &Workspace,
        checkout: &Checkout,
        allow: Allow,
        sorted: &mut Sorted,
    ) -> Result<Vec<String>, Error> {
        let for_archive = sorted.for_archive;
        // Neither read writes anything, and the first failure is the status's.
        let (found, inside) = both(
            || self.backend.changes(&checkout.path),
            || self.inside(checkout, allow, for_archive),
        );
        let read = found.and_then(|found| Ok((found, inside?)));
        let (found, (apart, concealed)) = match read {
            // A submodule that git cannot read stops no removal that may
            // discard what the submodule holds, its commits included. The plan
            // of a clone asks for the leave that is missing.
            Err(error @ Error::CommandFailed { .. })
                if allow.discard_changes
                    && (allow.delete_unmerged || workspace.kind == WorkspaceKind::Clone) =>
            {
                sorted.unread = true;
                let found = self.backend.changes_outside_submodules(&checkout.path)?;
                sorted.warnings.push(format!(
                    "git cannot read a submodule of the checkout {}, so mxv lists nothing that its submodules hold: {error}",
                    in_quotes(&checkout.name)
                ));
                (found, (Vec::new(), None))
            }
            read => read?,
        };
        if allow.delete_unmerged && !apart.is_empty() {
            let held = self.backend.held_commits(None, &apart, &self.host)?;
            sorted.warnings.push(format!(
                "the removal deletes commits of the checkout {} that no remote branch holds: {}",
                in_quotes(&checkout.name),
                named(&held)
            ));
        }
        sorted.apart = apart;
        let (set, warning) = self.disposable_set(workspace, checkout);
        sorted.warnings.extend(warning);
        let named = |item: &String| format!("{}: {item}", checkout.name);
        sorted.changes.extend(found.changed.iter().map(named));
        let own = found
            .ignored
            .into_iter()
            .filter(|path| sorted.add_ignored(checkout, &set, path))
            .collect();
        if let Some(concealed) = concealed {
            sorted.add_unseen(sort_concealed(checkout, &set, concealed));
        }
        Ok(own)
    }
}
