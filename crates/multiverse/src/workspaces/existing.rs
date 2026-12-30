//! The branch of an origin that a new clone starts on, in place of a new
//! branch: which one the caller names, and why mxv refuses one.
//!
//! mxv checks the branch before the record is written, so a refusal leaves
//! no workspace. It takes a branch only by its name below `refs/heads/`. The
//! commit at the head of a pull request is compared with the branches that
//! the origin lists, and is never fetched and never given to git.

use std::num::NonZeroU64;
use std::path::Path;

use super::repo::{Found, Placed};
use super::start::{default_branch, no_branch};
use super::{Mode, Workspaces};
use crate::address::Address;
use crate::backend::{Backend, OriginHeads, RefHolder};
use crate::branch_name::{BadBranchName, BranchName};
use crate::error::Error;
use crate::git::FETCH_DEADLINE;
use crate::repo_url::{GitRemote, RepoUrl};

/// The branch of an origin that a [`Repo`](super::Repo)'s clone starts on,
/// which the clone then tracks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Start {
    /// The branch with this name.
    Branch(BranchName),
    /// The one branch at the head of the pull request with this number. The
    /// origin names that head `refs/pull/<number>/head`, as GitHub does.
    PullRequest(NonZeroU64),
}

/// Why a clone cannot start on the branch that its [`Start`] names. The run
/// that returns it wrote no record and made no directory.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct StartRefusal {
    /// The place of the refused repository in the repositories that the
    /// caller gave, counted from 0.
    pub index: usize,
    /// The origin's URL, which holds no password.
    pub origin: Box<RepoUrl>,
    /// Why mxv refuses the start.
    pub reason: StartRefused,
}

impl StartRefusal {
    /// Returns the refusal, for `reason`, of the repository at the place
    /// `index`, whose origin is at `url`.
    pub(super) fn of(index: usize, url: &GitRemote, reason: StartRefused) -> Self {
        Self {
            index,
            origin: Box::new(url.url().clone()),
            reason,
        }
    }
}

/// The reason of a [`StartRefusal`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum StartRefused {
    /// The workspaces keep no mirrors, so they make git worktrees of new
    /// branches only. mxv always keeps mirrors.
    NoMirrors,
    /// The origin has no such branch.
    BranchNotFound(BranchName),
    /// The branch is the origin's default branch.
    DefaultBranch(BranchName),
    /// Another branch of the origin has the same name but for letter case.
    /// On a file system that ignores case, git keeps both in one file, so a
    /// clone could hold the commit of the other one.
    SharedName {
        /// The branch.
        branch: BranchName,
        /// The name of the other branch, which is the origin's own text.
        other: String,
    },
    /// The branch at the head of the pull request has a name that mxv does
    /// not take. The name is the origin's own text.
    BranchInvalid {
        /// The branch's name.
        branch: String,
        /// The rule that it breaks.
        rule: BadBranchName,
    },
    /// The origin lists no such pull request.
    PullRequestNotFound(NonZeroU64),
    /// No branch of the origin but its default branch is at the head of the
    /// pull request, as for one from a fork.
    NoBranchOfPullRequest(NonZeroU64),
    /// Several branches of the origin are at the head of the pull request.
    SeveralBranches {
        /// The pull request's number.
        number: NonZeroU64,
        /// The name of each branch, which is the origin's own text.
        branches: Vec<String>,
    },
}

/// The branch that a clone starts on, once mxv has checked it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Existing {
    /// The remote branch of the clone that names the origin's default
    /// branch, such as `refs/remotes/origin/main`.
    pub(super) base: String,
    /// The branch.
    pub(super) branch: BranchName,
}

/// Returns the one branch of `heads` at the head of the pull request
/// `number`, leaving out the default branch, which the origin's `HEAD` or
/// `default` names.
fn branch_of(
    heads: &OriginHeads,
    number: NonZeroU64,
    default: &str,
) -> Result<BranchName, StartRefused> {
    let Some(head) = &heads.pull_request else {
        return Err(StartRefused::PullRequestNotFound(number));
    };
    let mut found: Vec<&str> = heads
        .at(head)
        .filter(|name| *name != default && Some(*name) != heads.default.as_deref())
        .collect();
    match (found.pop(), found.is_empty()) {
        (None, _) => Err(StartRefused::NoBranchOfPullRequest(number)),
        (Some(name), true) => name.parse().map_err(|rule| StartRefused::BranchInvalid {
            branch: name.to_owned(),
            rule,
        }),
        (Some(last), false) => Err(StartRefused::SeveralBranches {
            number,
            branches: found.into_iter().chain([last]).map(str::to_owned).collect(),
        }),
    }
}

/// Checks that `held`, the name and commit of each branch that the origin or
/// its mirror lists, holds `branch` by its exact name, and no other name that
/// differs from it only in letter case. A lookup of the one reference would
/// not tell, because the file system can answer it with another file. mxv
/// refuses the second case on every file system, so a branch starts a
/// workspace on every machine or on none.
fn check_name(held: &[(String, String)], branch: &BranchName) -> Result<(), StartRefused> {
    let wanted = branch.as_str();
    if !held.iter().any(|(name, _)| name == wanted) {
        return Err(StartRefused::BranchNotFound(branch.clone()));
    }
    let mut others = held.iter().filter(|(name, _)| name != wanted);
    match others.find(|(name, _)| name.eq_ignore_ascii_case(wanted)) {
        Some((other, _)) => Err(StartRefused::SharedName {
            branch: branch.clone(),
            other: other.clone(),
        }),
        None => Ok(()),
    }
}

impl<B: Backend> Workspaces<B> {
    /// Returns the branch that `start` names on the origin at `address`, or why
    /// mxv refuses it. `base` is the default branch as the person's
    /// repository names it, or `None` for an origin.
    ///
    /// A change fetches the mirror and looks for the branch there, so the
    /// clone that follows needs no fetch. A pull request asks the origin for
    /// its branches first, and a refusal of it fetches nothing. A dry run
    /// asks the origin in both cases, and fetches nothing.
    pub(super) fn existing(
        &self,
        mirror: &Path,
        address: &Address,
        base: Option<String>,
        start: &Start,
        mode: Mode,
    ) -> Result<Result<Existing, StartRefused>, Error> {
        let url = &address.url;
        let number = match start {
            Start::Branch(_) => None,
            Start::PullRequest(number) => Some(*number),
        };
        let heads = if mode == Mode::DryRun || number.is_some() {
            Some(
                self.backend
                    .origin_heads(mirror, url, number, FETCH_DEADLINE)?,
            )
        } else {
            None
        };
        // `origin_base` fetches the mirror on a change.
        let fetched = base.is_none() && heads.is_none();
        let base = match (base, &heads) {
            (Some(base), _) => base,
            (None, Some(heads)) => {
                let default = heads
                    .default
                    .as_deref()
                    .ok_or_else(|| no_branch(mirror, url))?;
                format!("refs/remotes/origin/{default}")
            }
            (None, None) => self.origin_base(mirror, address, mode)?,
        };
        let default = default_branch(&base);
        let branch = match (start, &heads) {
            (Start::PullRequest(number), Some(heads)) => {
                match branch_of(heads, *number, &default) {
                    Ok(branch) => branch,
                    Err(refused) => return Ok(Err(refused)),
                }
            }
            (Start::PullRequest(number), None) => {
                return Ok(Err(StartRefused::PullRequestNotFound(*number)));
            }
            (Start::Branch(branch), _) => branch.clone(),
        };
        if branch.as_str() == default {
            return Ok(Err(StartRefused::DefaultBranch(branch)));
        }
        if let Some(heads) = &heads
            && let Err(refused) = check_name(&heads.branches, &branch)
        {
            return Ok(Err(refused));
        }
        if mode == Mode::Change {
            let _lock = if fetched {
                self.lock_mirror(mirror)?
            } else {
                self.lock_fetched(mirror, address, &default)?
            };
            let held = self
                .backend
                .refs_under(RefHolder::Mirror(mirror), "refs/heads/")?;
            if let Err(refused) = check_name(&held, &branch) {
                return Ok(Err(refused));
            }
        }
        Ok(Ok(Existing { base, branch }))
    }

    /// Returns the refusal of the first of `placed` that has a start, for
    /// workspaces that keep no mirrors.
    pub(super) fn start_without_mirrors(
        &self,
        placed: &[Placed],
    ) -> Result<Option<StartRefusal>, Error> {
        for (index, placed) in placed.iter().enumerate() {
            if let (Found::Repository(repository), Some(_)) = (&placed.found, &placed.start) {
                let url = self.backend.origin_url(&repository.root)?;
                return Ok(Some(StartRefusal::of(index, &url, StartRefused::NoMirrors)));
            }
        }
        Ok(None)
    }
}
