//! Plans the removal of a clone from what it holds that no other repository
//! holds.

use std::path::PathBuf;
use std::time::SystemTime;

use super::leftover::Leftover;
use super::removal::count;
use super::sorted::{Inside, Sorted};
use super::untracked::{commit_warnings, unread_warnings};
use super::{
    Allow, BranchFate, CheckoutRemoval, Entry, Fate, RemovalKind, RemovalPlan, Workspaces,
};
use crate::archive::stops_working;
use crate::backend::{Backend, Files, HeldCommits, OwnSubmodules, Unread};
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
        /// Each part of the clone that mxv cannot read.
        unread: Vec<Unread>,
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
                unread,
                fetched,
            } => RemovalPlan::Unpushed {
                workspace,
                checkout,
                commits,
                held,
                worktrees,
                unread,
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

/// Returns each commit of `held`.
fn commits_of(held: &[HeldCommits]) -> impl Iterator<Item = String> {
    held.iter()
        .flat_map(|one| &one.commits)
        .map(|one| one.commit.clone())
}

impl<B: Backend> Workspaces<B> {
    /// Plans the removal of `checkout`, a clone, for
    /// [`Workspaces::plan_removal`], and adds its changes to `sorted`.
    ///
    /// A clone's branch and commits live only in its own `.git`, so
    /// deleting the clone loses each commit that `origin` does not hold.
    /// Unless `allow` permits deleting unmerged commits, the plan first
    /// fetches the clone's `origin`, deleting the remote branches that
    /// `origin` no longer has, and then refuses a clone with commits that
    /// no remote branch holds, one with a repository that git does not track and
    /// whose commits no remote of it holds, and one with a part that mxv cannot
    /// read, which may hold some. It refuses a clone with stashes unless
    /// `allow` permits discarding changes. A directory whose `.git` is not
    /// a directory of its own is not the workspace's clone. A clone that an
    /// unfinished `add` left with nothing but `.git` is deleted without a
    /// fetch, and one that git cannot read but that holds other files is
    /// deleted only when `allow` permits discarding changes.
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
            kind: RemovalKind::Clone {
                lost: Vec::new(),
                stashes: Vec::new(),
            },
            apart: Vec::new(),
            unread: Vec::new(),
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
            // would, and fetches nothing.
            match self.leftover(workspace, checkout, None)? {
                Leftover::Debris => {
                    planned.directory = Fate::Removed;
                    return Ok(Ok(planned));
                }
                Leftover::Kept(reason) if self.own_head(&checkout.path).is_none() => {
                    sorted.changes.push(format!("{}: {reason}", checkout.name));
                    return self.plan_unreadable(workspace, planned, allow, sorted);
                }
                Leftover::Absent | Leftover::Finished(_) | Leftover::Kept(_) => {}
            }
        }
        let inside = self.sort(workspace, checkout, allow, sorted)?;
        planned.apart = inside.apart_commits();
        let Inside {
            disposable,
            apart,
            repositories,
            unread,
        } = inside;
        planned.disposable = disposable;
        let stashes = self.backend.stashes(&checkout.path)?;
        if !stashes.is_empty() && !allow.discard_changes {
            return refused(CloneRefusal::Stashed {
                checkout: checkout.path.clone(),
                stashes: count(&stashes),
            });
        }
        let mut lost = self.backend.unpushed_commits(&checkout.path, &self.host)?;
        let own = count(&lost);
        lost.extend(apart.iter().flat_map(|work| work.commits.iter().cloned()));
        lost.extend(commits_of(&repositories));
        let unpushed = count(&lost);
        let worktrees = self.backend.linked_worktrees(&checkout.path)?;
        let leave = unpushed > 0 || !unread.is_empty();
        if sorted.refuses(allow, unpushed, leave) {
            let mut held = self
                .backend
                .held_commits(Some(&checkout.path), &apart, &self.host)?;
            // A git directory that names no folder is that of a replaced one too.
            for one in held.iter_mut().filter(|one| one.files == Files::Gone) {
                if let Some(path) = unread.iter().find_map(|it| it.replaced(&one.dir)) {
                    one.path = path.to_owned();
                    one.files = Files::Replaced;
                }
            }
            held.extend(repositories);
            return refused(CloneRefusal::Unpushed {
                checkout: checkout.path.clone(),
                commits: unpushed,
                held,
                worktrees: worktrees
                    .into_iter()
                    .filter(|one| one.head.as_ref().is_some_and(|head| lost.contains(head)))
                    .map(|one| one.path)
                    .collect(),
                unread,
                fetched: checkout.mirror().and_then(crate::mirror::fetched_at),
            });
        }
        let folder = in_quotes(&checkout.name);
        let linked = worktrees.iter();
        let warned = linked.map(|worktree| stops_working(&worktree.path, &folder));
        sorted.warnings.extend(warned);
        planned.directory = Fate::Removed;
        planned.unread = unread;
        planned.kind = RemovalKind::Clone { lost, stashes };
        planned.branch = if own == 0 {
            BranchFate::Deleted
        } else {
            BranchFate::DeletedUnmerged { commits: Some(own) }
        };
        Ok(Ok(planned))
    }

    /// Plans the removal of the clone of `planned`, which holds files and which
    /// git cannot read. The files go with the leave to discard changes, and the
    /// commits of its submodules and of a repository among them need leave of their
    /// own.
    fn plan_unreadable(
        &self,
        workspace: &Workspace,
        mut planned: CheckoutRemoval,
        allow: Allow,
        sorted: &mut Sorted,
    ) -> Result<Result<CheckoutRemoval, CloneRefusal>, Error> {
        planned.directory = Fate::Removed;
        if !allow.discard_changes {
            return Ok(Ok(planned));
        }
        let checkout = &planned.checkout;
        let found = self.repositories_anywhere(workspace, checkout, OwnSubmodules::OfClone)?;
        let inside = Inside {
            repositories: found.held,
            unread: found.unread,
            ..Inside::default()
        };
        if inside.needs_leave() && !allow.delete_unmerged {
            return Ok(Err(CloneRefusal::Unpushed {
                checkout: checkout.path.clone(),
                commits: inside.count(),
                held: inside.repositories,
                worktrees: Vec::new(),
                unread: inside.unread,
                fetched: checkout.mirror().and_then(crate::mirror::fetched_at),
            }));
        }
        let warnings = commit_warnings(checkout, &inside.repositories);
        sorted.warnings.extend(warnings);
        let warnings = unread_warnings(checkout, &inside.unread);
        sorted.warnings.extend(warnings);
        planned.apart = inside.apart_commits();
        planned.kind = RemovalKind::Clone {
            lost: commits_of(&inside.repositories).collect(),
            stashes: Vec::new(),
        };
        planned.unread = inside.unread;
        Ok(Ok(planned))
    }
}
