//! The tests of the text and the steps of the refusals of `mxv new --from`.

use std::path::PathBuf;

use clap::Parser as _;
use crumbkit::{Failure as _, Recovery, Then};

use super::{ListedFolder, NoTable};
use crate::cli::{Cli, RepoArg, Verb};
use crate::command::testing::run_line;
use crate::failures::MxvFailure;
use crate::failures::start::GivenNew;

/// Returns the workspace `triage` of `repos` that a caller with `words`
/// beside a `--from` asked for.
pub(crate) fn given_listed(repos: &[&str], words: &[&str]) -> GivenNew {
    let line = ["mxv", "new", "triage", "--from", "dev"]
        .iter()
        .chain(words);
    let Verb::New(args) = Cli::try_parse_from(line).unwrap().verb else {
        panic!("{words:?} are not words of mxv new")
    };
    let repos = repos
        .iter()
        .map(|repo| RepoArg::of(PathBuf::from(repo)).into())
        .collect();
    GivenNew::of(&args, repos, words.contains(&"--dry-run"))
}

fn no_table(empty: bool, words: &[&str]) -> NoTable {
    NoTable {
        origin: "github.com/acme/dev".to_owned(),
        commit: "0123456789012345678901234567890123456789".to_owned(),
        empty,
        given: given_listed(&["github.com/acme/dev"], words),
    }
}

#[test]
fn a_repository_without_the_table_names_the_commit_and_the_same_workspace_of_it_alone() {
    let refused = no_table(false, &["--no-clone", "--dry-run"]);
    assert_eq!(
        refused.to_string(),
        "\"github.com/acme/dev\" has no `[workspace]` table in its mxv.toml at 0123456789012345678901234567890123456789, so `--from` has no repositories to add"
    );
    assert_eq!(
        run_line(&refused.recovery()),
        "`mxv new triage --repo github.com/acme/dev --no-clone --dry-run`"
    );
    assert_eq!(
        refused.alternatives(),
        [Recovery::after(
            "push the table to the default branch of \"github.com/acme/dev\"",
            Then::Retry
        )]
    );
}

#[test]
fn an_empty_list_says_that_the_table_is_there() {
    assert_eq!(
        no_table(true, &[]).to_string(),
        "\"github.com/acme/dev\" lists no repository in the `[workspace]` table of its mxv.toml at 0123456789012345678901234567890123456789, so `--from` has no repositories to add"
    );
}

#[test]
fn a_path_with_a_comma_stays_a_placeholder_because_repo_splits_it() {
    let mut refused = no_table(false, &["--dry-run"]);
    refused.given = given_listed(&["work,old/dev"], &["--dry-run"]);
    assert_eq!(
        run_line(&refused.recovery()),
        "`mxv new triage --repo <PATH|ORIGIN> --dry-run`"
    );
}

/// `--from` takes no `--as`, so the step of a taken folder names every
/// repository.
#[test]
fn a_taken_folder_names_each_repository_and_leaves_the_folder_to_the_caller() {
    let refused = ListedFolder {
        refused: MxvFailure::FolderTaken {
            repository: "github.com/other/auth".into(),
            folder: "auth".to_owned(),
        },
        index: 2,
        given: given_listed(
            &["dev", "github.com/acme/auth", "github.com/other/auth"],
            &["--manifest", "next.toml"],
        ),
    };
    assert_eq!(
        run_line(&refused.recovery()),
        "`mxv new triage --repo dev --repo github.com/acme/auth --repo github.com/other/auth --as <FOLDER> --manifest next.toml --no-sweep`"
    );
}
