//! Plans the removal of a clone from what it holds that no other repository
//! holds.

use std::path::PathBuf;
use std::time::SystemTime;

use super::leftover::Leftover;
use super::removal::count;
use super::sorted::Sorted;
use super::{Allow, BranchFate, CheckoutRemoval, Entry, Fate, RemovalPlan, Workspaces};
use crate::archive::stops_working;
use crate::backend::{Backend, HeldCommits};
use crate::error::Error;
use crate::printable::in_quotes;
use crate::record::{Checkout, Workspace};

/// Why a clone cannot be removed without the caller's leave.
#[derive(Debug)]
pub(super) enum CloneRefusal {
    /// The directory is not the workspace's clone.
    Unowned(PathBuf),
    /// The clone holds commits that `origin` does not hold.
    Unpushed {
        /// The clone's directory.
        checkout: PathBuf,
        /// The number of such commits.
        commits: u32,
        /// Those commits, by the repository that holds them.
        held: Vec<HeldCommits>,
        /// Each linked worktree made from the clone whose `HEAD` is one of them.
        worktrees: Vec<String>,
        /// When the clone's mirror last fetched from origin.
        fetched: Option<SystemTime>,
    },
    /// The clone holds stash entries.
    Stashed {
        /// The clone's directory.
        checkout: PathBuf,
        /// The number of stash entries.
        stashes: u32,
    },
}

impl CloneRefusal {
    /// Returns the plan that refuses the removal of `workspace`.
    pub(super) fn plan(self, workspace: Workspace) -> RemovalPlan {
        match self {
            Self::Unowned(checkout) => RemovalPlan::Unowned {
                workspace,
                checkout,
            },
            Self::Unpushed {
                checkout,
                commits,
                held,
                worktrees,
                fetched,
            } => RemovalPlan::Unpushed {
                workspace,
                checkout,
                commits,
                held,
                worktrees,
                fetched,
            },
            Self::Stashed { checkout, stashes } => RemovalPlan::Stashed {
                workspace,
                checkout,
                stashes,
            },
        }
    }
}

impl<B: Backend> Workspaces<B> {
    /// Plans the removal of `checkout`, a clone, for
    /// [`Workspaces::plan_removal`], and adds its changes to `sorted`.
    ///
    /// A clone's branch and commits live only in its own `.git`, so
    /// deleting the clone loses each commit that `origin` does not hold.
    /// Unless `allow` permits deleting unmerged commits, the plan refuses a
    /// clone with commits that no remote branch holds. It refuses a clone with
    /// stashes unless `allow` permits discarding changes. A directory whose
    /// `.git` is not a directory of its own is not the workspace's clone. A
    /// clone that an unfinished `add` left with nothing but `.git` is deleted,
    /// and one that git cannot read but that holds other files is deleted only
    /// when `allow` permits discarding changes.
    pub(super) fn plan_clone(
        &self,
        workspace: &Workspace,
        checkout: &Checkout,
        allow: Allow,
        sorted: &mut Sorted,
    ) -> Result<Result<CheckoutRemoval, CloneRefusal>, Error> {
        let entry = Entry::at(&checkout.path)?;
        let refused = |refusal| Ok(Err(refusal));
        let mut planned = CheckoutRemoval {
            checkout: checkout.clone(),
            directory: Fate::Missing,
            branch: BranchFate::Missing,
            tip: None,
            disposable: Vec::new(),
            lost: Vec::new(),
            stashes: Vec::new(),
        };
        match entry {
            Entry::Link => return refused(CloneRefusal::Unowned(checkout.path.clone())),
            Entry::Absent => return Ok(Ok(planned)),
            Entry::Present => {}
        }
        let dot_git = checkout.path.join(".git");
        let owned = Entry::at(&dot_git)? == Entry::Present && dot_git.is_dir();
        if !owned {
            return refused(CloneRefusal::Unowned(checkout.path.clone()));
        }
        if workspace.is_unfinished(checkout) {
            // An `add` that stopped partway can leave a clone that git
            // cannot read yet, so the plan judges it as the resumed `add`
            // would.
            match self.leftover(workspace, checkout, None)? {
                Leftover::Debris => {
                    planned.directory = Fate::Removed;
                    return Ok(Ok(planned));
                }
                Leftover::Kept(reason) if self.own_head(&checkout.path).is_none() => {
                    sorted.changes.push(format!("{}: {reason}", checkout.name));
                    planned.directory = Fate::Removed;
                    return Ok(Ok(planned));
                }
                Leftover::Absent | Leftover::Finished(_) | Leftover::Kept(_) => {}
            }
        }
        planned.disposable = self.sort(workspace, checkout, allow, sorted)?;
        let stashes = self.backend.stashes(&checkout.path)?;
        if !stashes.is_empty() && !allow.discard_changes {
            return refused(CloneRefusal::Stashed {
                checkout: checkout.path.clone(),
                stashes: count(&stashes),
            });
        }
        let lost = self.backend.unpushed_commits(&checkout.path)?;
        let unpushed = count(&lost);
        let worktrees = self.backend.linked_worktrees(&checkout.path)?;
        if unpushed > 0 && !allow.delete_unmerged {
            let held = self.backend.held_commits(&checkout.path)?;
            return refused(CloneRefusal::Unpushed {
                checkout: checkout.path.clone(),
                commits: unpushed,
                held,
                worktrees: worktrees
                    .into_iter()
                    .filter(|one| one.head.as_ref().is_some_and(|head| lost.contains(head)))
                    .map(|one| one.path)
                    .collect(),
                fetched: crate::mirror::fetched_at(&checkout.mirror),
            });
        }
        let folder = in_quotes(&checkout.name);
        let linked = worktrees.iter();
        let warned = linked.map(|worktree| stops_working(&worktree.path, &folder));
        sorted.warnings.extend(warned);
        planned.directory = Fate::Removed;
        planned.lost = lost;
        planned.stashes = stashes;
        planned.branch = if unpushed == 0 {
            BranchFate::Deleted
        } else {
            BranchFate::DeletedUnmerged {
                commits: Some(unpushed),
            }
        };
        Ok(Ok(planned))
    }
}
