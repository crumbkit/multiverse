//! The tests of the text, the fields and the steps of a refused start.

use std::num::NonZeroU64;

use clap::Parser as _;
use crumbkit::{Failure as _, Recovery};
use multiverse::{BranchName, RepoUrl, StartRefused};

use super::{Given, StartFailure, github_repository};
use crate::cli::{Cli, Verb};
use crate::command::testing::{advice, program_line, run_line};

/// Returns what a caller of `mxv new triage` with `words` gave.
pub(crate) fn given_new(words: &[&str]) -> Given {
    let line = ["mxv", "new", "triage"].iter().chain(words);
    let Verb::New(args) = Cli::try_parse_from(line).unwrap().verb else {
        panic!("{words:?} are not words of mxv new")
    };
    Given::new(&args, words.contains(&"--dry-run"))
}

/// Returns the refusal of the branch named `branch`, which mxv does not take.
pub(crate) fn named(branch: &str) -> StartRefused {
    StartRefused::BranchInvalid {
        branch: branch.to_owned(),
        rule: branch.parse::<BranchName>().unwrap_err(),
    }
}

fn seven() -> NonZeroU64 {
    NonZeroU64::new(7).unwrap()
}

fn url(text: &str) -> RepoUrl {
    RepoUrl::from_remote(text).unwrap().url().clone()
}

fn branch(text: &str) -> BranchName {
    text.parse().unwrap()
}

fn several(branches: &[&str]) -> StartRefused {
    StartRefused::SeveralBranches {
        number: seven(),
        branches: branches.iter().map(|&name| name.to_owned()).collect(),
    }
}

fn failure(origin: &str, reason: StartRefused, words: &[&str]) -> StartFailure {
    StartFailure {
        index: 0,
        origin: Some(Box::new(url(origin))),
        reason,
        given: given_new(words),
    }
}

const GITHUB: &str = "https://github.com/acme/app.git";

/// Returns a refusal of each reason, with `text` in each name that an origin
/// gives, and one for each state that changes the steps.
pub(crate) fn start_cases(text: &str) -> Vec<StartFailure> {
    let words = &["--repo", "app", "--branch", "login", "--no-sweep"];
    let github = |reason| failure(GITHUB, reason, words);
    vec![
        github(StartRefused::BranchNotFound(branch("login"))),
        github(StartRefused::DefaultBranch(branch("main"))),
        github(named(text)),
        github(StartRefused::SharedName {
            branch: branch("fix"),
            other: text.to_owned(),
        }),
        github(StartRefused::PullRequestNotFound(seven())),
        github(StartRefused::NoBranchOfPullRequest(seven())),
        github(several(&["login", text, "login-2"])),
        github(several(&[text, text])),
        failure(
            "ssh://git@git.example.invalid/acme/app.git",
            StartRefused::NoBranchOfPullRequest(seven()),
            words,
        ),
        StartFailure {
            origin: None,
            ..github(named(text))
        },
    ]
}

#[test]
fn a_pull_request_of_a_fork_on_github_names_its_diff_and_then_the_same_command() {
    let refused = failure(
        GITHUB,
        StartRefused::NoBranchOfPullRequest(seven()),
        &["--repo", "app", "--pr", "7"],
    );
    assert_eq!(
        program_line(&refused.recovery(), "gh"),
        "`gh pr diff 7 --repo acme/app`"
    );
    assert_eq!(refused.alternatives(), [Recovery::Retry]);
    assert_eq!(
        refused.to_string(),
        "no branch of \"https://github.com/acme/app.git\", leaving out its default branch, is at the head of pull request 7. The pull request comes from a fork, its branch was deleted, or someone has just pushed to it. mxv does not check out a fork, because a person's grant covers only the origin"
    );
}

#[test]
fn only_a_repository_of_github_gives_a_name_for_gh() {
    for (origin, name) in [
        (GITHUB, Some("acme/app")),
        ("git@github.com:acme/app.git", Some("acme/app")),
        ("ssh://git@GitHub.com/acme/my.app", Some("acme/my.app")),
        ("https://github.com/acme/group/app", None),
        ("https://github.com/acme/a$b", None),
        ("https://github.com/-R/app", None),
        ("https://github.com.example.invalid/acme/app", None),
        ("https://git.example.invalid/acme/app", None),
        ("/srv/acme/app.git", None),
    ] {
        assert_eq!(github_repository(&url(origin)).as_deref(), name, "{origin}");
    }
}

#[test]
fn a_refusal_of_many_branches_names_five_and_counts_the_rest() {
    let names = ["b1", "b2", "b3", "b4", "b5", "b6", "b7"];
    let refused = failure(GITHUB, several(&names), &["--repo", "app", "--pr", "7"]);
    assert!(
        refused
            .to_string()
            .ends_with("7: \"b1\", \"b2\", \"b3\", \"b4\", \"b5\" and 2 more"),
        "{refused}"
    );
    assert_eq!(
        run_line(&refused.recovery()),
        "`mxv new triage --repo app --branch b1 --no-sweep`"
    );
    assert_eq!(refused.alternatives().len(), 4);
}

#[test]
fn a_step_keeps_every_repository_and_flag_that_the_caller_gave() {
    let words = &[
        "--repo",
        "a b",
        "--as",
        "one",
        "--branch",
        "login",
        "--repo",
        "web",
        "--pr",
        "7",
        "--manifest",
        "next.toml",
        "--board-mount",
        "/b:/repos/app",
        "--no-clone",
        "--no-sweep",
        "--dry-run",
    ];
    let mut refused = failure(GITHUB, StartRefused::DefaultBranch(branch("login")), words);
    assert_eq!(
        run_line(&refused.recovery()),
        "`mxv new triage --repo 'a b' --as one --repo web --pr 7 --manifest next.toml --board-mount /b:/repos/app --no-clone --no-sweep --dry-run`"
    );
    refused.index = 1;
    refused.reason = StartRefused::PullRequestNotFound(seven());
    assert_eq!(
        run_line(&refused.recovery()),
        "`mxv new triage --repo 'a b' --as one --branch login --repo web --branch <BRANCH> --manifest next.toml --board-mount /b:/repos/app --no-clone --no-sweep --dry-run`"
    );
}

/// A branch's name that needs quoting in a shell stays one word, and one
/// that mxv does not take is in no step.
#[test]
fn a_step_quotes_a_branch_and_holds_no_name_that_mxv_does_not_take() {
    let refused = failure(
        GITHUB,
        several(&["a`id`", "#12", "=ls"]),
        &["--repo", "app", "--pr", "7"],
    );
    let lines: Vec<String> = std::iter::once(refused.recovery())
        .chain(refused.alternatives())
        .map(|step| run_line(&step))
        .collect();
    assert_eq!(
        lines,
        [
            "`mxv new triage --repo app --branch '#12' --no-sweep`",
            "`mxv new triage --repo app --branch '=ls' --no-sweep`"
        ]
    );
    let refused = failure(GITHUB, named("a`id`"), &["--repo", "app", "--pr", "7"]);
    assert_eq!(
        advice(&refused.recovery()),
        "push the commits under another name with `git push origin <OLD>:refs/heads/<NEW>`"
    );
}
