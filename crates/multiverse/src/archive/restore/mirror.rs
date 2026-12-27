//! Finding the commits that a restore needs, and fetching a mirror that is
//! gone from its origin.

use std::path::Path;

use crate::address::{Address, ChosenBy};
use crate::archive::{ArchivedCheckout, Kept, LostPin, RestoreRefusal};
use crate::backend::{Backend, RefHolder};
use crate::error::Error;
use crate::printable::in_quotes;
use crate::repo_url::GitRemote;
use crate::workspaces::{Workspaces, default_branch, delete_directory};

impl<B: Backend> Workspaces<B> {
    /// Fetches the origin of the clone `checkout` into its mirror, as a
    /// person asked with `--from-origin`, and returns whether the mirror
    /// holds none of the archive's pins, so the caller restores only what
    /// the origin holds. A mirror that is gone is made again, and a failed
    /// fetch deletes the empty mirror that the run made. A mirror that
    /// still holds the archive's pins is fetched when the origin answers,
    /// because its branches are what the clone starts with, and the pin
    /// keeps the commit when it does not. An archived origin can come from a
    /// committed file, so the mirror's record of its address stays as it is.
    pub(super) fn ensure_mirror(
        &self,
        checkout: &ArchivedCheckout,
        mirror: &Path,
        warnings: &mut Vec<String>,
    ) -> Result<bool, Error> {
        let _lock = self.lock_mirror(mirror)?;
        let exists = mirror.join("HEAD").is_file();
        let fresh = !exists || self.pins_gone(checkout)?;
        let Some(origin) = checkout
            .origin
            .as_ref()
            .and_then(|origin| origin.url().ok())
        else {
            return Ok(false);
        };
        self.backend.prepare_mirror(mirror)?;
        let origin = Address {
            url: GitRemote::from(origin.clone()),
            chosen_by: ChosenBy::Committed,
        };
        let fetched = self
            .backend
            .fetch_mirror(mirror, &origin, &default_branch(&checkout.base));
        match fetched {
            Ok(()) => {}
            Err(error) if !fresh => warnings.push(format!(
                "mxv could not fetch the origin of {}, so the restored clone starts from what its mirror last fetched: {error}", in_quotes(&checkout.folder)
            )),
            Err(error) => {
                if !exists {
                    delete_directory(mirror)?;
                }
                return Err(error);
            }
        }
        Ok(fresh)
    }

    /// Reports whether the mirror of `checkout` no longer holds the pin of
    /// its `HEAD`, so every pin that the archive kept there is gone.
    pub(super) fn pins_gone(&self, checkout: &ArchivedCheckout) -> Result<bool, Error> {
        Ok(self
            .backend
            .resolve_commit(checkout.pin_holder(), &checkout.pin)?
            .is_none())
    }

    /// Changes `checkout`, whose mirror was made again from the origin, to
    /// what that mirror holds: it starts at the archived commit when the
    /// origin holds it, else at the tip of the archived branch on the
    /// origin, else at the origin's default branch, and it keeps only the
    /// pins whose objects the mirror holds. It adds each thing it leaves
    /// out to `lost`, and returns the refusal when the origin holds no
    /// branch to start from.
    pub(super) fn salvage(
        &self,
        checkout: &mut ArchivedCheckout,
        lost: &mut Vec<LostPin>,
    ) -> Result<Option<RestoreRefusal>, Error> {
        let Some(mirror) = checkout.mirror.clone() else {
            return Ok(None);
        };
        let holder = RefHolder::Mirror(&mirror);
        let holds = |object: &str| -> Result<bool, Error> {
            Ok(self.backend.resolve_commit(holder, object)?.is_some())
        };
        let folder = checkout.folder.clone();
        let mut lose = |what: String| {
            lost.push(LostPin {
                folder: folder.clone(),
                what,
            });
        };
        if !holds(&checkout.commit)? {
            let archived = checkout.commit.clone();
            let default = default_branch(&checkout.base);
            let mut start = None;
            for branch in [checkout.branch.as_str(), default.as_str()] {
                if let Some(tip) = self
                    .backend
                    .resolve_commit(holder, &format!("refs/heads/{branch}"))?
                {
                    start = Some((branch.to_owned(), tip));
                    break;
                }
            }
            let Some((branch, tip)) = start else {
                return Ok(Some(missing_commit(checkout)));
            };
            lose(format!(
                "the archived commit {archived}, so the checkout starts at {tip}, the tip of {branch} on origin",
                branch = in_quotes(&branch)
            ));
            checkout.commit = tip;
            checkout.upstream = None;
        }
        // The destructuring has no `..`, so a field added to `Kept` fails to
        // compile here until this decides what to keep of it.
        let Kept {
            wip,
            stashes,
            branches,
            tags,
            worktree,
            orphans,
        } = std::mem::take(&mut checkout.kept);
        let mut now = Kept::default();
        if let Some(wip) = wip {
            if holds(&wip.index)? && holds(&wip.worktree)? {
                now.wip = Some(wip);
            } else {
                lose("the uncommitted work".to_owned());
            }
        }
        for stash in stashes {
            if holds(&stash.commit)? {
                now.stashes.push(stash);
            } else {
                lose(format!("the stash {}", in_quotes(&stash.message)));
            }
        }
        let named = [
            ("the local branch", branches, &mut now.branches),
            ("the tag", tags, &mut now.tags),
            ("the per-worktree reference", worktree, &mut now.worktree),
        ];
        for (label, names, keep) in named {
            for (name, object) in names {
                if holds(&object)? {
                    keep.insert(name, object);
                } else {
                    lose(format!("{label} {name}", name = in_quotes(&name)));
                }
            }
        }
        for commit in orphans {
            if holds(&commit)? {
                now.orphans.push(commit);
            } else {
                lose(format!("the commit {commit}, which no branch reaches"));
            }
        }
        checkout.kept = now;
        Ok(None)
    }

    /// Returns the refusal of `checkout` when the repository that holds its
    /// pins lacks its commit or a commit that the archive kept.
    pub(super) fn missing(
        &self,
        checkout: &ArchivedCheckout,
    ) -> Result<Option<RestoreRefusal>, Error> {
        let mut commits = vec![checkout.commit.clone()];
        commits.extend(checkout.kept.commits());
        for commit in commits {
            if self
                .backend
                .resolve_commit(checkout.pin_holder(), &commit)?
                .is_none()
            {
                return Ok(Some(RestoreRefusal::CommitMissing {
                    folder: checkout.folder.clone(),
                    commit,
                }));
            }
        }
        Ok(None)
    }
}

/// Returns the refusal of a checkout whose commit is gone.
pub(super) fn missing_commit(checkout: &ArchivedCheckout) -> RestoreRefusal {
    RestoreRefusal::CommitMissing {
        folder: checkout.folder.clone(),
        commit: checkout.commit.clone(),
    }
}
