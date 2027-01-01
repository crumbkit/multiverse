//! The tests of the merge verdict and of the board mount update.

use std::path::{Path, PathBuf};

use tempfile::TempDir;

use super::{
    BoardMount, GitHub, MergeTips, PullRequestAnswer, PullRequests, Unchecked, Verdict, answer,
    update_board_mount,
};
use crate::git::Git;
use crate::name::WorkspaceName;
use crate::process::Ran;
use crate::record::Workspace;
use crate::store::Store;
use crate::testing::{Fixture, fixture, git, write};
use crate::workspaces::{Mode, NewOutcome, Workspaces};

pub(super) struct Setup {
    pub(super) fixture: Fixture,
    root: PathBuf,
    _state: TempDir,
    workspaces: Workspaces<Git>,
}

pub(super) fn setup() -> Setup {
    let fixture = fixture();
    let state = tempfile::tempdir().unwrap();
    let base = state.path().canonicalize().unwrap();
    let workspaces =
        Workspaces::new(Store::new(base.join("state")), Git).with_mirrors(base.join("mirrors"));
    Setup {
        fixture,
        root: base.join("mxv"),
        _state: state,
        workspaces,
    }
}

pub(super) fn created(setup: &Setup) -> Workspace {
    let name: WorkspaceName = "reading-list".parse().unwrap();
    let outcome = setup
        .workspaces
        .create(&setup.root, &name, &setup.fixture.clone, Mode::Change)
        .unwrap();
    let NewOutcome::Created(workspace) = outcome else {
        panic!("{outcome:?}");
    };
    workspace
}

pub(super) fn commit(checkout: &Path, file: &str, text: &str) {
    write(checkout.join(file), text);
    git(checkout, &["add", file]);
    git(checkout, &["commit", "--quiet", "-m", "Change"]);
}

/// A source of pull requests that answers the same for every branch.
struct Answers(PullRequestAnswer);

impl PullRequests for Answers {
    fn merged(&self, _: &Path, _: &str, _: &str, _: &str) -> PullRequestAnswer {
        self.0.clone()
    }
}

fn tips(setup: &Setup, workspace: &Workspace) -> MergeTips {
    setup.workspaces.merge_tips(workspace).unwrap()
}

pub(super) fn verdict(setup: &Setup, workspace: &Workspace, pulls: bool) -> Verdict {
    let answer = if pulls {
        PullRequestAnswer::Merged
    } else {
        PullRequestAnswer::NotMerged
    };
    setup
        .workspaces
        .merge_verdict(workspace, &tips(setup, workspace), &Answers(answer))
        .unwrap()
}

pub(super) fn kept(verdict: &Verdict) -> &str {
    match verdict {
        Verdict::Kept(reason) => reason,
        other @ (Verdict::Merged | Verdict::Unchecked(_)) => panic!("{other:?}"),
    }
}

fn unchecked(verdict: &Verdict) -> &str {
    match verdict {
        Verdict::Unchecked(reason) => reason,
        other @ (Verdict::Merged | Verdict::Kept(_)) => panic!("{other:?}"),
    }
}

/// Pushes the branch to origin under its own name, and to the main branch
/// of origin, as a fast-forward merge of a published branch does.
pub(super) fn merge_by_fast_forward(checkout: &Path) {
    git(
        checkout,
        &[
            "push",
            "--quiet",
            "origin",
            "HEAD:refs/heads/reading-list",
            "HEAD:main",
        ],
    );
}

#[test]
fn a_workspace_without_commits_of_its_own_is_kept() {
    let setup = setup();
    let workspace = created(&setup);
    let verdict = verdict(&setup, &workspace, true);
    assert!(kept(&verdict).contains("no checkout holds a commit"));
}

#[test]
fn a_branch_that_origin_main_holds_is_merged() {
    let setup = setup();
    let workspace = created(&setup);
    let checkout = &workspace.checkouts[0].path;
    commit(checkout, "notes.md", "draft");
    merge_by_fast_forward(checkout);
    assert_eq!(verdict(&setup, &workspace, false), Verdict::Merged);
}

#[test]
fn a_branch_that_only_moved_along_origin_main_is_kept() {
    let setup = setup();
    let workspace = created(&setup);
    let checkout = &workspace.checkouts[0].path;
    // Someone else advances main, and the branch follows it with no
    // commit of its own, as `git pull` does.
    git(checkout, &["checkout", "--quiet", "-b", "other"]);
    commit(checkout, "other.md", "other");
    git(checkout, &["push", "--quiet", "origin", "HEAD:main"]);
    git(checkout, &["checkout", "--quiet", "reading-list"]);
    git(checkout, &["merge", "--quiet", "--ff-only", "other"]);
    let refused = verdict(&setup, &workspace, false);
    assert!(kept(&refused).contains("not merged"), "{refused:?}");
}

#[test]
fn a_branch_that_origin_main_lacks_is_kept_unless_a_pull_request_merged() {
    let setup = setup();
    let workspace = created(&setup);
    let checkout = &workspace.checkouts[0].path;
    commit(checkout, "notes.md", "draft");
    let refused = verdict(&setup, &workspace, false);
    assert!(kept(&refused).contains("reading-list"));
    assert_eq!(verdict(&setup, &workspace, true), Verdict::Merged);
}

/// A source of pull requests that answers yes only for a pull request of
/// the branch `reading-list` merged into the branch `main`, as `gh pr list
/// --base main` names it.
struct MergedIntoMain;

impl PullRequests for MergedIntoMain {
    fn merged(&self, _: &Path, branch: &str, base: &str, _: &str) -> PullRequestAnswer {
        if branch == "reading-list" && base == "main" {
            PullRequestAnswer::Merged
        } else {
            PullRequestAnswer::NotMerged
        }
    }
}

#[test]
fn the_pull_request_source_is_asked_about_the_base_branch_by_its_name() {
    let setup = setup();
    let workspace = created(&setup);
    let checkout = &workspace.checkouts[0].path;
    commit(checkout, "notes.md", "draft");
    let verdict = setup
        .workspaces
        .merge_verdict(&workspace, &tips(&setup, &workspace), &MergedIntoMain)
        .unwrap();
    assert_eq!(verdict, Verdict::Merged);
}

#[test]
fn a_source_that_cannot_answer_gives_an_unchecked_verdict_that_names_the_cause() {
    let setup = setup();
    let workspace = created(&setup);
    let checkout = &workspace.checkouts[0].path;
    commit(checkout, "notes.md", "draft");
    let refused = setup
        .workspaces
        .merge_verdict(
            &workspace,
            &tips(&setup, &workspace),
            &Answers(PullRequestAnswer::Unknown(Unchecked::Failed)),
        )
        .unwrap();
    assert_eq!(
        unchecked(&refused),
        "mxv could not check whether the branch \"reading-list\" of \"app\" merged, so it keeps the workspace: `gh pr list` exited with an error; `gh auth status` says whether gh is signed in"
    );
}

/// Returns a run of `gh` that exited with 0 and printed `stdout`.
fn printed(stdout: &str) -> Ran {
    Ran::Exited {
        success: true,
        stdout: stdout.as_bytes().to_vec(),
    }
}

#[test]
fn answer_reads_each_way_gh_can_end() {
    let unknown = |reason| PullRequestAnswer::Unknown(reason);
    let failed = Ran::Exited {
        success: false,
        stdout: b"[{\"headRefOid\":\"abc123\"}]".to_vec(),
    };
    assert_eq!(answer(failed, "abc123"), unknown(Unchecked::Failed));
    assert_eq!(
        answer(Ran::Unstartable, "abc123"),
        unknown(Unchecked::Unstartable)
    );
    assert_eq!(
        answer(Ran::TimedOut, "abc123"),
        unknown(Unchecked::TimedOut)
    );
    for unreadable in ["not json", "{}", "[{\"number\":1}]"] {
        assert_eq!(
            answer(printed(unreadable), "abc123"),
            unknown(Unchecked::Unreadable),
            "{unreadable}"
        );
    }
    assert_eq!(
        answer(printed("[]"), "abc123"),
        PullRequestAnswer::NotMerged
    );
    assert_eq!(
        answer(printed("[{\"headRefOid\":\"def456\"}]"), "abc123"),
        PullRequestAnswer::NotMerged
    );
    assert_eq!(
        answer(
            printed("[{\"headRefOid\":\"def456\"},{\"headRefOid\":\"abc123\"}]"),
            "abc123"
        ),
        PullRequestAnswer::Merged
    );
}

#[test]
fn each_unchecked_cause_names_what_went_wrong() {
    let said = |reason: Unchecked| reason.to_string();
    assert_eq!(
        said(Unchecked::NoGh),
        "no `gh` program is on the PATH; install the GitHub CLI so that mxv can see squash merges"
    );
    assert_eq!(said(Unchecked::Unstartable), "`gh` could not be started");
    assert_eq!(
        said(Unchecked::Failed),
        "`gh pr list` exited with an error; `gh auth status` says whether gh is signed in"
    );
    assert_eq!(
        said(Unchecked::TimedOut),
        "`gh pr list` did not finish in 30 seconds"
    );
    assert_eq!(
        said(Unchecked::Unreadable),
        "mxv could not read the list that `gh pr list` printed"
    );
}

#[test]
fn uncommitted_changes_keep_a_merged_workspace() {
    let setup = setup();
    let workspace = created(&setup);
    let checkout = &workspace.checkouts[0].path;
    commit(checkout, "notes.md", "draft");
    merge_by_fast_forward(checkout);
    write(checkout.join("scratch.md"), "more");
    let refused = verdict(&setup, &workspace, true);
    assert!(kept(&refused).contains("uncommitted changes"));
}

#[test]
fn an_edit_in_a_submodule_that_git_is_told_to_hide_keeps_a_merged_workspace() {
    let setup = setup();
    let workspace = created(&setup);
    let checkout = &workspace.checkouts[0].path;
    let origin = setup.fixture.origin.to_str().unwrap();
    let allow = ["-c", "protocol.file.allow=always", "submodule", "--quiet"];
    git(
        checkout,
        &[&allow[..], &["add", origin, "library"]].concat(),
    );
    commit(checkout, "notes.md", "draft");
    merge_by_fast_forward(checkout);
    git(checkout, &["config", "diff.ignoreSubmodules", "all"]);
    write(checkout.join("library/new.md"), "more");
    assert_eq!(git(checkout, &["status", "--porcelain"]), "");
    let refused = verdict(&setup, &workspace, true);
    assert!(kept(&refused).contains("uncommitted changes"));
}

#[test]
fn a_submodule_whose_folder_holds_another_repository_keeps_a_merged_workspace() {
    let setup = setup();
    let workspace = created(&setup);
    let checkout = &workspace.checkouts[0].path;
    let origin = setup.fixture.origin.to_str().unwrap();
    git(checkout, &["clone", "--quiet", origin, "library"]);
    let library = checkout.join("library");
    commit(&library, "book.txt", "committed\n");
    let to = ["push", "--quiet", "origin", "HEAD:refs/heads/library"];
    git(&library, &to);
    git(checkout, &["add", "library"]);
    commit(checkout, "notes.md", "draft");
    merge_by_fast_forward(checkout);
    let ran = setup.root.join("ran");
    crate::testing::name_programs(&library.join(".git"), &ran);
    // A new time of the file makes git read it.
    write(library.join("book.txt"), "committed\n");
    let refused = verdict(&setup, &workspace, true);
    assert!(!ran.exists(), "git read the submodule's folder");
    assert_eq!(
        kept(&refused),
        r#"the checkout "app" has a submodule that mxv cannot read, because "library" keeps its git directory in its own folder, so mxv cannot tell whether it has uncommitted changes"#
    );
    crate::testing::filter_runs(&library, &ran);
}

#[test]
fn a_stash_keeps_a_merged_workspace() {
    let setup = setup();
    let workspace = created(&setup);
    let checkout = &workspace.checkouts[0].path;
    commit(checkout, "notes.md", "draft");
    merge_by_fast_forward(checkout);
    write(checkout.join("notes.md"), "edited");
    git(checkout, &["stash", "--quiet"]);
    let refused = verdict(&setup, &workspace, true);
    assert!(kept(&refused).contains("stashes"));
}

#[test]
fn a_detached_head_keeps_a_workspace() {
    let setup = setup();
    let workspace = created(&setup);
    let checkout = &workspace.checkouts[0].path;
    commit(checkout, "notes.md", "draft");
    git(checkout, &["checkout", "--quiet", "--detach"]);
    let refused = verdict(&setup, &workspace, true);
    assert!(kept(&refused).contains("no branch"));
}

#[test]
fn a_failed_fetch_gives_an_unchecked_verdict() {
    let setup = setup();
    let workspace = created(&setup);
    let checkout = &workspace.checkouts[0].path;
    commit(checkout, "notes.md", "draft");
    git(
        checkout,
        &["remote", "set-url", "origin", "/nonexistent/origin.git"],
    );
    let refused = verdict(&setup, &workspace, true);
    assert!(unchecked(&refused).starts_with("mxv could not fetch origin in \"app\": "));
}

#[test]
fn a_board_mount_update_that_cannot_start_says_so() {
    let mount = BoardMount::new(PathBuf::from("/nonexistent-board"), "/repos/app".to_owned());
    let message = update_board_mount(&mount).unwrap_err();
    assert!(message.contains("could not be started"), "{message}");
}

/// Writes the executable shell script `body` as `gh` in `bin`, which
/// appends what it ran as and where to `log` and lists one merged pull
/// request whose head is `abc123`.
fn fake_gh(bin: &Path, log: &Path) {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::create_dir_all(bin).unwrap();
    let path = bin.join("gh");
    write(
        &path,
        format!(
            "#!/bin/sh\necho \"$(pwd) $PATH\" >> '{}'\necho '[{{\"headRefOid\":\"abc123\"}}]'\n",
            log.display()
        ),
    );
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn github_never_runs_a_gh_that_a_relative_path_entry_finds_in_the_checkout() {
    let checkout = tempfile::tempdir().unwrap();
    let checkout = checkout.path().canonicalize().unwrap();
    let log = checkout.join("ran.log");
    fake_gh(&checkout.join("bin"), &log);
    let github = GitHub::on_path(vec![PathBuf::from("bin")]);

    assert_eq!(
        github.merged(&checkout, "topic", "main", "abc123"),
        PullRequestAnswer::Unknown(Unchecked::NoGh)
    );
    assert!(!log.exists(), "the checkout's bin/gh ran");
}

#[test]
fn github_runs_the_gh_of_an_absolute_path_entry_in_the_checkout_with_only_absolute_entries() {
    let place = tempfile::tempdir().unwrap();
    let place = place.path().canonicalize().unwrap();
    let checkout = place.join("checkout");
    std::fs::create_dir_all(&checkout).unwrap();
    let bin = place.join("bin");
    let log = place.join("ran.log");
    fake_gh(&bin, &log);
    let github = GitHub::on_path(vec![PathBuf::from("tools"), bin.clone()]);

    assert_eq!(
        github.merged(&checkout, "topic", "main", "abc123"),
        PullRequestAnswer::Merged
    );
    #[expect(
        clippy::disallowed_methods,
        reason = "the test reads what the fake gh wrote"
    )]
    let ran = std::fs::read_to_string(&log).unwrap();
    assert_eq!(ran, format!("{} {}\n", checkout.display(), bin.display()));
}

/// A source that switches the checkout in `0` to `main` when it is asked, as
/// a person can while `gh` runs, and answers that the branch merged.
struct SwitchesAway(PathBuf);

impl PullRequests for SwitchesAway {
    fn merged(&self, _: &Path, _: &str, _: &str, _: &str) -> PullRequestAnswer {
        git(&self.0, &["checkout", "--quiet", "--detach", "origin/main"]);
        git(&self.0, &["checkout", "--quiet", "-B", "main"]);
        PullRequestAnswer::Merged
    }
}

#[test]
fn a_branch_that_is_switched_away_during_the_check_and_back_after_it_keeps_the_workspace() {
    let setup = setup();
    let mut workspace = created(&setup);
    let first = workspace.checkouts[0].clone();
    commit(&first.path, "notes.md", "draft");
    let origin = git(&first.path, &["remote", "get-url", "origin"]);
    let mut second = first.clone();
    second.name = "other".to_owned();
    second.path = workspace.path.join("other");
    let path = second.path.display().to_string();
    git(&workspace.path, &["clone", "--quiet", origin.trim(), &path]);
    second.commit = Some(git(&second.path, &["rev-parse", "HEAD"]).trim().to_owned());
    git(&second.path, &["checkout", "--quiet", "-b", "unmerged"]);
    commit(&second.path, "open.md", "open");
    workspace.checkouts.push(second.clone());
    let tips = tips(&setup, &workspace);

    let verdict = setup
        .workspaces
        .merge_verdict(&workspace, &tips, &SwitchesAway(second.path.clone()))
        .unwrap();
    git(&second.path, &["checkout", "--quiet", "unmerged"]);

    // The archive would see no change, so only the check can keep it.
    let change = setup.workspaces.changed_since(&workspace, &tips).unwrap();
    assert_eq!(change, None);
    assert_eq!(
        kept(&verdict),
        "the checkout \"other\" got another commit or branch checked out while mxv checked it"
    );
}
