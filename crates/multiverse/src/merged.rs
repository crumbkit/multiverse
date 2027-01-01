//! Whether a workspace's change has merged, and the board mounts to
//! advance when it has.
//!
//! A checkout's branch counts as merged when its commits are all in the
//! branch that it started from, after a fetch of origin, which a merge
//! commit or a fast-forward gives, or when GitHub holds a merged pull
//! request whose head is the checkout's `HEAD`, which a squash merge gives.
//! A workspace counts as merged when every checkout that holds commits of
//! its own is merged, no checkout holds uncommitted changes or stashes, and
//! at least one checkout holds a commit of its own.

use std::fmt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Deserialize;

use crate::backend::{Backend, ReportedBranch};
use crate::error::Error;
use crate::host_binary::{absolute_path, find_program};
use crate::printable::in_quotes;
use crate::process::{Ran, run_command, run_on_path};
use crate::record::{BoardMount, Workspace, WorkspaceState};
use crate::workspaces::{Workspaces, default_branch};

#[cfg(test)]
mod reported_tests;
#[cfg(test)]
mod tests;
mod tips;

pub use tips::MergeTips;

/// How long `gh` and `board` may run before mxv stops them: 30 seconds.
pub const HELPER_DEADLINE: Duration = Duration::from_secs(30);

/// A source that says whether a branch's pull request merged.
pub trait PullRequests {
    /// Returns whether a merged pull request of the repository that the
    /// checkout in `checkout` belongs to has the branch `branch` with the
    /// head commit `head`, and merged into origin's branch `base`, such as
    /// `main`. A source that cannot tell answers
    /// [`PullRequestAnswer::Unknown`] with the cause.
    fn merged(&self, checkout: &Path, branch: &str, base: &str, head: &str) -> PullRequestAnswer;
}

/// What a source of pull requests answers about a branch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PullRequestAnswer {
    /// A merged pull request has the branch and its head commit.
    Merged,
    /// The source answered, and no merged pull request has the branch and
    /// its head commit.
    NotMerged,
    /// The source could not answer, for the cause it holds.
    Unknown(Unchecked),
}

/// Why mxv could not ask `gh` whether a branch's pull request merged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unchecked {
    /// No absolute directory of the caller's `PATH` holds a `gh` program.
    NoGh,
    /// The `gh` program could not be started.
    Unstartable,
    /// `gh pr list` exited with an error, such as when `gh` is not signed
    /// in.
    Failed,
    /// `gh pr list` was still running at [`HELPER_DEADLINE`].
    TimedOut,
    /// `gh pr list` printed something other than a list of pull requests
    /// that each have a `headRefOid`.
    Unreadable,
}

impl fmt::Display for Unchecked {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoGh => formatter.write_str(
                "no `gh` program is on the PATH; install the GitHub CLI so that mxv can see squash merges",
            ),
            Self::Unstartable => formatter.write_str("`gh` could not be started"),
            Self::Failed => formatter.write_str(
                "`gh pr list` exited with an error; `gh auth status` says whether gh is signed in",
            ),
            Self::TimedOut => write!(
                formatter,
                "`gh pr list` did not finish in {} seconds",
                HELPER_DEADLINE.as_secs()
            ),
            Self::Unreadable => {
                formatter.write_str("mxv could not read the list that `gh pr list` printed")
            }
        }
    }
}

/// The pull requests of GitHub, which the `gh` program lists. mxv runs the
/// `gh` of the first absolute directory of the caller's `PATH` that holds
/// one, with a `PATH` of only the absolute directories, in the checkout,
/// because `gh` reads the repository from the checkout's remote. A
/// relative directory resolves against the checkout, so a repository's own
/// `bin/gh` never runs. `gh` keeps the rest of mxv's environment, which
/// holds the login it lists pull requests with.
#[derive(Clone, Debug, Default)]
pub struct GitHub {
    /// The directories of the caller's `PATH`, in order.
    path: Vec<PathBuf>,
}

impl GitHub {
    /// Returns the pull requests that the `gh` of `path`, the directories
    /// of the caller's `PATH`, lists.
    #[must_use]
    pub fn on_path(path: Vec<PathBuf>) -> Self {
        Self { path }
    }
}

impl PullRequests for GitHub {
    fn merged(&self, checkout: &Path, branch: &str, base: &str, head: &str) -> PullRequestAnswer {
        let Some(gh) = find_program(&self.path, "gh") else {
            return PullRequestAnswer::Unknown(Unchecked::NoGh);
        };
        let words: Vec<String> = [
            gh.to_string_lossy().as_ref(),
            "pr",
            "list",
            "--head",
            branch,
            "--base",
            base,
            "--state",
            "merged",
            "--json",
            "headRefOid",
            "--limit",
            "20",
        ]
        .iter()
        .map(|word| (*word).to_owned())
        .collect();
        let ran = run_on_path(
            &words,
            checkout,
            &absolute_path(&self.path),
            HELPER_DEADLINE,
            true,
        );
        answer(ran, head)
    }
}

/// One pull request of the list that `gh pr list --json headRefOid`
/// prints.
#[derive(Deserialize)]
struct ListedPull {
    /// The pull request's head commit.
    #[serde(rename = "headRefOid")]
    head_ref_oid: String,
}

/// Returns what the run `ran` of `gh pr list` says about the branch whose
/// head commit is `head`.
fn answer(ran: Ran, head: &str) -> PullRequestAnswer {
    let stdout = match ran {
        Ran::Exited {
            success: true,
            stdout,
        } => stdout,
        Ran::Exited { success: false, .. } => {
            return PullRequestAnswer::Unknown(Unchecked::Failed);
        }
        Ran::Unstartable => return PullRequestAnswer::Unknown(Unchecked::Unstartable),
        Ran::TimedOut => return PullRequestAnswer::Unknown(Unchecked::TimedOut),
    };
    match serde_json::from_slice::<Vec<ListedPull>>(&stdout) {
        Ok(listed) if listed.iter().any(|pull| pull.head_ref_oid == head) => {
            PullRequestAnswer::Merged
        }
        Ok(_) => PullRequestAnswer::NotMerged,
        Err(_) => PullRequestAnswer::Unknown(Unchecked::Unreadable),
    }
}

/// Whether a workspace's change has merged.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Every checkout that holds commits of its own is merged.
    Merged,
    /// The workspace stays, for the reason in a sentence.
    Kept(String),
    /// The workspace stays, because a step of the check failed, such as the
    /// fetch of origin or `gh`, which the sentence says. [`Unchecked`] holds
    /// the causes that `gh` gives.
    Unchecked(String),
}

impl<B: Backend> Workspaces<B> {
    /// Decides whether the change of `workspace` has merged, fetching
    /// origin into each checkout that holds commits of its own and asking
    /// `pulls` about a branch that origin's base does not hold. It decides
    /// about the commits of `tips`, which [`Workspaces::merge_tips`] read
    /// before, and keeps a workspace of which a checkout has another branch or
    /// commit checked out, because the archive compares with `tips` too.
    ///
    /// # Errors
    ///
    /// Returns the failure of reading a checkout.
    pub fn merge_verdict(
        &self,
        workspace: &Workspace,
        tips: &MergeTips,
        pulls: &dyn PullRequests,
    ) -> Result<Verdict, Error> {
        if workspace.state() != WorkspaceState::Live {
            return Ok(Verdict::Kept("it is not a live workspace".to_owned()));
        }
        let mut merged_any = false;
        for checkout in &workspace.checkouts {
            let folder = &checkout.name;
            let head = self.backend.head(&checkout.path)?;
            if !tips.holds(folder, &head) {
                return Ok(Verdict::Kept(format!(
                    "the checkout {folder} got another commit or branch checked out while mxv checked it",
                    folder = in_quotes(&folder)
                )));
            }
            let (Some(commit), Some(branch)) = (head.commit, head.branch) else {
                return Ok(Verdict::Kept(format!(
                    "the checkout {folder} has no branch or no commit checked out",
                    folder = in_quotes(&folder)
                )));
            };
            let changes = self.backend.changes(&checkout.path)?;
            if let Some(reason) = tips::unmerged(folder, &changes) {
                return Ok(Verdict::Kept(reason));
            }
            if !self.backend.stashes(&checkout.path)?.is_empty() {
                return Ok(Verdict::Kept(format!(
                    "the checkout {folder} has stashes",
                    folder = in_quotes(&folder)
                )));
            }
            if checkout.commit.as_deref() == Some(commit.as_str()) {
                // No commit of its own, so there is no change to merge.
                continue;
            }
            let report = match self.backend.fetch(&checkout.path) {
                Ok(report) => report,
                Err(error) => {
                    return Ok(Verdict::Unchecked(format!(
                        "mxv could not fetch origin in {folder}: {error}",
                        folder = in_quotes(&folder)
                    )));
                }
            };
            let base = match report.branch(&checkout.base) {
                ReportedBranch::At(commit) => commit,
                ReportedBranch::Unreported => &checkout.base,
                ReportedBranch::Absent | ReportedBranch::OnlyAlike => {
                    return Ok(Verdict::Kept(format!(
                        "a fetch of origin did not name the branch {base}, from which {branch} of {folder} started",
                        base = in_quotes(&default_branch(&checkout.base)),
                        branch = in_quotes(&branch),
                        folder = in_quotes(&folder)
                    )));
                }
            };
            let unmerged = self
                .backend
                .unmerged_commits(&checkout.path, &commit, base)?;
            // A branch that origin's base holds counts as merged only when
            // origin also held the branch under its own name, so a branch
            // that nobody published and that only moved along its base,
            // such as after `git pull`, is not taken for finished work.
            // The clone keeps its copy of a branch that origin has deleted.
            let copy = format!("refs/remotes/origin/{branch}");
            let held = match report.branch(&copy) {
                ReportedBranch::At(commit) => Some(commit),
                ReportedBranch::Absent | ReportedBranch::Unreported => Some(copy.as_str()),
                ReportedBranch::OnlyAlike => None,
            };
            let published = match held {
                Some(held) => {
                    self.backend
                        .unmerged_commits(&checkout.path, &commit, held)?
                        == Some(0)
                }
                None => false,
            };
            if !(unmerged == Some(0) && published) {
                match pulls.merged(
                    &checkout.path,
                    &branch,
                    &default_branch(&checkout.base),
                    &commit,
                ) {
                    PullRequestAnswer::Merged => {}
                    PullRequestAnswer::NotMerged => {
                        return Ok(Verdict::Kept(format!(
                            "the branch {branch} of {folder} is not merged",
                            branch = in_quotes(&branch),
                            folder = in_quotes(&folder)
                        )));
                    }
                    PullRequestAnswer::Unknown(cause) => {
                        return Ok(Verdict::Unchecked(format!(
                            "mxv could not check whether the branch {branch} of {folder} merged, so it keeps the workspace: {cause}",
                            branch = in_quotes(&branch),
                            folder = in_quotes(&folder)
                        )));
                    }
                }
            }
            merged_any = true;
        }
        Ok(if merged_any {
            Verdict::Merged
        } else {
            Verdict::Kept("no checkout holds a commit of its own".to_owned())
        })
    }
}

impl<B: Backend> Workspaces<B> {
    /// Records that `workspace` follows the board mounts `mounts`, which
    /// the sweep advances when it archives the workspace, and returns the
    /// workspace as the record now holds it.
    ///
    /// # Errors
    ///
    /// Returns the failure of writing the record.
    pub fn record_board_mounts(
        &self,
        workspace: &Workspace,
        mounts: Vec<BoardMount>,
    ) -> Result<Workspace, Error> {
        let mut updated = workspace.clone();
        updated.board_mounts = mounts;
        self.store.update(&mut updated)?;
        Ok(updated)
    }
}

/// Advances the board mount `mount` to the commit that it follows, with
/// `board -C <board> mount update <path>`.
///
/// # Errors
///
/// Returns a sentence that says why the update did not happen, such as a
/// board program that is not installed or a command that exited with an
/// error. The sentence holds no output of the program, and neither the
/// board nor the mount, which the caller names.
pub fn update_board_mount(mount: &BoardMount) -> Result<(), String> {
    let words: Vec<String> = [
        "board",
        "-C",
        mount.board.to_string_lossy().as_ref(),
        "mount",
        "update",
        mount.path.as_str(),
    ]
    .iter()
    .map(|word| (*word).to_owned())
    .collect();
    match run_command(&words, &mount.board, HELPER_DEADLINE, false) {
        Ran::Exited { success: true, .. } => Ok(()),
        Ran::Exited { success: false, .. } => {
            Err("`board mount update` exited with an error".to_owned())
        }
        Ran::Unstartable => Err("the board program could not be started".to_owned()),
        Ran::TimedOut => Err(format!(
            "`board mount update` did not finish in {} seconds",
            HELPER_DEADLINE.as_secs()
        )),
    }
}
