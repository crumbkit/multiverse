//! End-to-end tests of the next steps of a refused `mxv remove`, for the
//! states in which a refusal can arise. Each test provokes the refusal,
//! makes the repair that a step names, runs the step as it prints, from
//! outside the workspace, and goes on until the workspace is removed.

#![cfg(test)]
#![expect(
    clippy::disallowed_methods,
    reason = "the tests write, move and delete the files that a person would"
)]

#[path = "support/driver.rs"]
#[expect(dead_code, reason = "the driver also serves the tests of other verbs")]
mod driver;
#[path = "support/grants.rs"]
mod grants;
#[path = "support/git.rs"]
mod support;
#[path = "support/terminal.rs"]
#[expect(
    dead_code,
    reason = "these tests wait for the question before they answer, which the snapshot harness cannot do"
)]
mod terminal;

use std::fs;

use crate::driver::{Kind, Setup, for_a_person, line, lines, repair, run_git, write};
use crate::support::git;

const REMOVE: &[&str] = &["remove", "triage", "--yes"];

/// Checks that `step` is for a person, holds `command` and names `goes`.
fn loses(step: &serde_json::Value, command: &str, goes: &str) {
    assert_eq!(line(step), command);
    for_a_person(step);
    assert!(repair(step).contains(goes), "{step}");
}

const FILES: &str = "each uncommitted change, stash and ignored file of the workspace";
const COMMITS: &str = "each commit that only the workspace holds";

#[test]
fn a_change_is_committed_and_pushed_or_a_person_removes_the_workspace_with_it() {
    let setup = Setup::new();
    write(&setup.checkout().join("notes.md"), "mine\n");

    let steps = setup.refused(REMOVE, "mxv::workspace::dirty");

    assert_eq!(lines(&steps), ["retry", "mxv remove triage --force"]);
    loses(&steps[1], "mxv remove triage --force", FILES);
    git(&setup.checkout(), &["add", "notes.md"]);
    git(&setup.checkout(), &["commit", "--quiet", "-m", "Notes"]);
    // The commit is refused next, and its own step says how to keep it.
    let (exit, next) = setup.take(&steps[0], REMOVE, &[]);
    assert_eq!(exit, 1, "{next}");
    assert_eq!(next["code"], "mxv::checkout::unpushed_commits", "{next}");
    let steps = crate::driver::steps(&next);
    loses(&steps[1], "mxv remove triage --delete-unmerged", COMMITS);
    let commit = setup.head();
    run_git(&steps[0], "");
    setup.follow(&steps[0], REMOVE);
    assert!(!setup.workspace().exists());
    let origin = setup.root().join("origin.git");
    git(&origin, &["cat-file", "-e", &commit]);
}

#[test]
fn a_person_who_answers_yes_removes_the_workspace_with_its_changes() {
    let setup = Setup::new();
    write(&setup.checkout().join("notes.md"), "mine\n");
    let steps = setup.refused(REMOVE, "mxv::workspace::dirty");
    setup.follow(&steps[1], REMOVE);
    assert!(!setup.workspace().exists());
}

#[test]
fn an_ignored_file_is_moved_out_and_the_removal_runs_again() {
    let setup = Setup::new();
    write(&setup.checkout().join(".git/info/exclude"), ".env\n");
    write(&setup.checkout().join(".env"), "TOKEN=1\n");

    let steps = setup.refused(REMOVE, "mxv::workspace::ignored_files");

    loses(&steps[1], "mxv remove triage --force", FILES);
    let kept = setup.moved(&setup.checkout().join(".env"));
    setup.follow(&steps[0], REMOVE);
    assert_eq!(fs::read_to_string(kept).unwrap(), "TOKEN=1\n");
}

#[test]
fn a_stash_is_applied_with_the_command_that_the_step_names() {
    let setup = Setup::new();
    write(&setup.checkout().join("notes.md"), "mine\n");
    let stash = ["stash", "push", "--quiet", "--include-untracked"];
    git(&setup.checkout(), &stash);

    let steps = setup.refused(REMOVE, "mxv::checkout::stashes");

    loses(&steps[1], "mxv remove triage --force", FILES);
    run_git(&steps[0], "");
    let notes = setup.moved(&setup.checkout().join("notes.md"));
    setup.follow(&steps[0], REMOVE);
    assert_eq!(fs::read_to_string(notes).unwrap(), "mine\n");
}

#[test]
fn commits_on_a_detached_head_get_a_branch_while_the_checkout_is_there() {
    let setup = Setup::of(Kind::Worktree);
    git(&setup.checkout(), &["switch", "--quiet", "--detach"]);
    let commit = setup.commit();

    let steps = setup.refused(REMOVE, "mxv::checkout::unreachable_commits");

    loses(&steps[1], "mxv remove triage --delete-unmerged", COMMITS);
    run_git(&steps[0], "kept");
    setup.follow(&steps[0], REMOVE);
    let kept = git(&setup.source(), &["rev-parse", "kept"]);
    assert_eq!(kept.trim(), commit);
}

#[test]
fn commits_on_a_detached_head_of_a_checkout_that_is_gone_wait_for_its_directory() {
    let setup = Setup::of(Kind::Worktree);
    git(&setup.checkout(), &["switch", "--quiet", "--detach"]);
    let commit = setup.commit();
    let moved = setup.moved(&setup.checkout());

    let steps = setup.refused(REMOVE, "mxv::checkout::unreachable_commits");

    assert!(!repair(&steps[0]).contains('`'), "{steps:?}");
    fs::rename(moved, setup.checkout()).unwrap();
    let (_, next) = setup.take(&steps[0], REMOVE, &[]);
    let steps = crate::driver::steps(&next);
    run_git(&steps[0], "kept");
    setup.follow(&steps[0], REMOVE);
    let kept = git(&setup.source(), &["rev-parse", "kept"]);
    assert_eq!(kept.trim(), commit);
}

#[test]
fn a_locked_checkout_is_unlocked_only_while_its_directory_is_there() {
    let setup = Setup::of(Kind::Worktree);
    let checkout = setup.checkout();
    git(
        &setup.source(),
        &["worktree", "lock", checkout.to_str().unwrap()],
    );
    let moved = setup.moved(&checkout);

    let away = setup.refused(REMOVE, "mxv::checkout::locked");

    assert_eq!(lines(&away), ["retry"]);
    assert!(!repair(&away[0]).contains('`'), "{away:?}");
    fs::rename(moved, &checkout).unwrap();
    let steps = setup.refused(REMOVE, "mxv::checkout::locked");
    assert_eq!(lines(&steps), ["retry"]);
    run_git(&steps[0], "");
    setup.follow(&steps[0], REMOVE);
}

#[test]
fn a_caller_with_a_flag_that_loses_work_gets_a_dry_run_and_leaves_the_removal_to_a_person() {
    let setup = Setup::of(Kind::Worktree);
    git(&setup.checkout(), &["switch", "--quiet", "--detach"]);
    setup.commit();
    let forced = &["remove", "triage", "--force", "--yes"];

    let steps = setup.refused(forced, "mxv::checkout::unreachable_commits");

    assert_eq!(
        lines(&steps),
        [
            "mxv remove triage --force --dry-run",
            "mxv remove triage --force",
            "mxv remove triage --force --delete-unmerged",
        ]
    );
    loses(&steps[1], "mxv remove triage --force", FILES);
    loses(
        &steps[2],
        "mxv remove triage --force --delete-unmerged",
        COMMITS,
    );
    run_git(&steps[0], "kept");
    let (exit, document) = setup.take(&steps[0], forced, &[]);
    assert_eq!(exit, 0, "{document}");
    assert!(setup.workspace().exists());
    setup.follow(&steps[1], forced);
    assert!(!setup.workspace().exists());
}

#[test]
fn a_workspace_with_service_data_is_removed_by_a_person_who_reads_that_it_goes() {
    let setup = Setup::new();
    let (_, shown) = setup.run(&["show", "triage", "--full"]);
    let id = shown["data"][0]["id"]
        .as_str()
        .unwrap_or_else(|| panic!("{shown}"));
    let data = setup.root().join("data/mxv/services").join(id);
    write(&data.join("postgres/PG_VERSION"), "17\n");
    write(&setup.checkout().join("notes.md"), "mine\n");

    let steps = setup.refused(REMOVE, "mxv::workspace::dirty");

    assert_eq!(
        lines(&steps),
        [
            "mxv remove triage --dry-run",
            "mxv remove triage",
            "mxv remove triage --force",
        ]
    );
    loses(&steps[1], "mxv remove triage", "its service data");
    let notes = setup.moved(&setup.checkout().join("notes.md"));
    let (exit, document) = setup.take(&steps[0], REMOVE, &[]);
    assert_eq!(exit, 0, "{document}");
    assert!(document.to_string().contains(data.to_str().unwrap()));
    setup.follow(&steps[1], REMOVE);
    assert!(!data.exists() && notes.exists());
}

#[test]
fn a_restore_of_a_worktree_waits_for_its_repository_and_names_no_flag_that_it_lacks() {
    let setup = Setup::of(Kind::Worktree);
    setup.done(&["archive", "-w", "triage", "--yes"]);
    let restore = &["restore", "triage", "--yes"];
    let moved = setup.moved(&setup.source());

    let steps = setup.refused(restore, "mxv::repository::not_found");

    assert_eq!(lines(&steps), ["retry"]);
    assert!(repair(&steps[0]).contains(setup.source().to_str().unwrap()));
    assert!(!repair(&steps[0]).contains("--repo"), "{steps:?}");
    fs::rename(moved, setup.source()).unwrap();
    setup.follow(&steps[0], restore);
    assert!(setup.checkout().is_dir());
}
