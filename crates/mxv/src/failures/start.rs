//! The refusals of the branch that `--branch` or `--pr` of `mxv new` and
//! `mxv add` names, each with a stable code and a next step (KIT-3).
//!
//! An origin's branch names are text that other people wrote, so a message
//! quotes each one, and a step holds only a name that mxv takes.

use std::fmt;

use crumbkit::{Code, Failure, Field, FieldValue, Program, Recovery, Then};
use multiverse::{
    BadBranchName, BranchName, RepoUrl, StartRefusal, StartRefused, each_in_quotes, in_quotes,
};

use super::codes::{
    BRANCH_INVALID, BRANCH_IS_DEFAULT, BRANCH_NOT_FOUND, BRANCH_SHARED_NAME,
    PULL_REQUEST_NO_BRANCH, PULL_REQUEST_NOT_FOUND, PULL_REQUEST_SEVERAL_BRANCHES,
};
use super::recovery::ls_remote;
use super::steps::Steps;
use crate::cli::StartArg;
pub(crate) use given::{Given, GivenNew, GivenRepo};

mod given;
#[cfg(test)]
pub(crate) mod tests;

/// The GitHub CLI, whose `gh pr diff` a step names.
const GH: Program = Program::new("gh");

/// The most branches of a pull request that a message and the steps name.
const MOST_BRANCHES: usize = 5;

/// The refusal of a branch to start on. The run made nothing.
#[derive(Debug)]
pub(crate) struct StartFailure {
    /// The place of the refused `--repo`, counted from 0.
    pub(crate) index: usize,
    /// The origin, or `None` for a `--branch` that mxv refused before it
    /// read the repository.
    pub(crate) origin: Option<Box<RepoUrl>>,
    /// Why mxv refuses the branch.
    pub(crate) reason: StartRefused,
    /// What the caller gave.
    pub(crate) given: Given,
}

impl StartFailure {
    /// Returns the failure of `refusal` for the command `given`.
    pub(crate) fn new(refusal: StartRefusal, given: Given) -> Self {
        Self {
            index: refusal.index,
            origin: Some(refusal.origin),
            reason: refusal.reason,
            given,
        }
    }

    /// Returns the failure of the `--branch` named `branch` after the
    /// `--repo` at the place `index`, whose name breaks `rule`.
    pub(crate) fn invalid(index: usize, branch: &str, rule: BadBranchName, given: Given) -> Self {
        Self {
            index,
            origin: None,
            reason: StartRefused::BranchInvalid {
                branch: branch.to_owned(),
                rule,
            },
            given,
        }
    }

    /// Returns the origin as a message names it.
    fn origin(&self) -> String {
        self.origin
            .as_ref()
            .map_or_else(|| "the origin".to_owned(), in_quotes)
    }

    /// Returns the command that the caller typed, with a `--branch` whose
    /// value the caller chooses.
    fn with_another_branch(&self) -> Recovery {
        Recovery::Run(self.given.with_another_branch(self.index))
    }

    /// Returns the command that the caller typed, on `branch`.
    fn on(&self, branch: &BranchName) -> Recovery {
        let start = StartArg::Branch(branch.to_string());
        Recovery::Run(self.given.starting_on(self.index, Some(start)))
    }

    /// Returns the next steps.
    fn steps(&self) -> Steps {
        match &self.reason {
            StartRefused::BranchNotFound(_) => {
                let new = Recovery::hint("leave out `--branch` to start a new branch");
                match &self.origin {
                    Some(origin) => ls_remote(&origin.to_string(), &[], &["refs/heads/*"], new),
                    None => new.into(),
                }
            }
            StartRefused::DefaultBranch(_) => {
                Recovery::Run(self.given.starting_on(self.index, None)).into()
            }
            StartRefused::BranchInvalid { .. } | StartRefused::SharedName { .. } => Recovery::after(
                "push the commits under another name with `git push origin <OLD>:refs/heads/<NEW>`",
                Then::Run(self.given.with_another_branch(self.index)),
            )
            .into(),
            StartRefused::PullRequestNotFound(_) => self.with_another_branch().into(),
            StartRefused::NoBranchOfPullRequest(number) => {
                match self.origin.as_deref().and_then(github_repository) {
                    Some(repository) => {
                        let number = number.to_string();
                        let words = ["pr", "diff", &number, "--repo", &repository];
                        Steps::from(Recovery::program(GH, words)).or(Recovery::Retry)
                    }
                    None => Recovery::Retry.into(),
                }
            }
            StartRefused::SeveralBranches { branches, .. } => {
                let mut taken = branches
                    .iter()
                    .filter_map(|branch| branch.parse::<BranchName>().ok())
                    .take(MOST_BRANCHES);
                match taken.next() {
                    Some(first) => {
                        taken.fold(self.on(&first).into(), |steps: Steps, branch| {
                            steps.or(self.on(&branch))
                        })
                    }
                    None => self.with_another_branch().into(),
                }
            }
            StartRefused::NoMirrors | _ => Recovery::hint(
                "this is a defect of mxv, and no command should reach it; report it with the command that you ran",
            )
            .into(),
        }
    }
}

/// Returns `origin` as `gh --repo` names a repository of github.com, such as
/// `acme/app`, or `None` for any other origin and for a name that holds a
/// character that GitHub's names never hold.
fn github_repository(origin: &RepoUrl) -> Option<String> {
    let RepoUrl::Remote { host, path, .. } = origin else {
        return None;
    };
    if !host.eq_ignore_ascii_case("github.com") {
        return None;
    }
    let path = path.trim_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    let (owner, name) = path.split_once('/')?;
    let plain = |part: &str| {
        !part.is_empty()
            && !part.starts_with('-')
            && part
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
    };
    (plain(owner) && plain(name)).then(|| format!("{owner}/{name}"))
}

impl fmt::Display for StartFailure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let origin = self.origin();
        match &self.reason {
            StartRefused::BranchNotFound(branch) => write!(
                formatter,
                "the origin {origin} has no branch {}",
                in_quotes(branch)
            ),
            StartRefused::DefaultBranch(branch) => write!(
                formatter,
                "{} is the default branch of {origin}, and `--branch` takes only another branch",
                in_quotes(branch)
            ),
            StartRefused::BranchInvalid { branch, rule } => write!(
                formatter,
                "mxv does not take the branch name {}: {rule}",
                in_quotes(branch)
            ),
            StartRefused::SharedName { branch, other } => write!(
                formatter,
                "the origin {origin} also has the branch {}, whose name is {} but for letter case. A file system that ignores case keeps both in one file, so mxv starts on neither",
                in_quotes(other),
                in_quotes(branch)
            ),
            StartRefused::PullRequestNotFound(number) => write!(
                formatter,
                "the origin {origin} lists no pull request {number}, so check the number, or name the branch"
            ),
            StartRefused::NoBranchOfPullRequest(number) => write!(
                formatter,
                "no branch of {origin}, leaving out its default branch, is at the head of pull request {number}. The pull request comes from a fork, its branch was deleted, or someone has just pushed to it. mxv does not check out a fork, because a person's grant covers only the origin"
            ),
            StartRefused::SeveralBranches { number, branches } => {
                let named = branches.get(..MOST_BRANCHES).unwrap_or(branches);
                write!(
                    formatter,
                    "these branches of {origin} are at the head of pull request {number}: {}",
                    each_in_quotes(named, ", ")
                )?;
                match branches.len().saturating_sub(named.len()) {
                    0 => Ok(()),
                    more => write!(formatter, " and {more} more"),
                }
            }
            StartRefused::NoMirrors | _ => {
                formatter.write_str("mxv keeps no mirror, so it starts only on a new branch")
            }
        }
    }
}

impl std::error::Error for StartFailure {}

impl Failure for StartFailure {
    fn code(&self) -> Code<'_> {
        match &self.reason {
            StartRefused::DefaultBranch(_) => BRANCH_IS_DEFAULT,
            StartRefused::BranchInvalid { .. } => BRANCH_INVALID,
            StartRefused::SharedName { .. } => BRANCH_SHARED_NAME,
            StartRefused::PullRequestNotFound(_) => PULL_REQUEST_NOT_FOUND,
            StartRefused::NoBranchOfPullRequest(_) => PULL_REQUEST_NO_BRANCH,
            StartRefused::SeveralBranches { .. } => PULL_REQUEST_SEVERAL_BRANCHES,
            StartRefused::BranchNotFound(_) | StartRefused::NoMirrors | _ => BRANCH_NOT_FOUND,
        }
    }

    fn recovery(&self) -> Recovery {
        self.steps().recovery
    }

    fn alternatives(&self) -> Vec<Recovery> {
        self.steps().alternatives
    }

    fn fields(&self) -> Vec<Field<'_>> {
        let mut fields = Vec::new();
        if let Some(origin) = &self.origin {
            fields.push(Field::new("origin", origin.to_string()));
        }
        match &self.reason {
            StartRefused::BranchNotFound(branch) | StartRefused::DefaultBranch(branch) => {
                fields.push(Field::new("branch", branch.as_str()));
            }
            StartRefused::BranchInvalid { branch, rule } => {
                // The field is not `branch`, because the step takes another
                // name than this one as its `--branch`.
                fields.push(Field::new("refused_branch", branch));
                fields.push(Field::new("rule", rule.to_string()));
            }
            StartRefused::SharedName { branch, other } => {
                fields.push(Field::new("refused_branch", branch.as_str()));
                fields.push(Field::new("other", other));
            }
            StartRefused::PullRequestNotFound(number)
            | StartRefused::NoBranchOfPullRequest(number) => {
                fields.push(Field::new("pull_request", number.get()));
            }
            StartRefused::SeveralBranches { number, branches } => {
                fields.push(Field::new("pull_request", number.get()));
                fields.push(Field::new("branches", FieldValue::list(branches)));
            }
            StartRefused::NoMirrors | _ => {}
        }
        fields
    }
}
