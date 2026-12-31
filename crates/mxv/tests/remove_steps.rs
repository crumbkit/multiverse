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

/// The step that keeps what stopped the removal.
const ARCHIVE: &str = "mxv archive --workspace triage";

const FILES: &str = "each uncommitted change, stash and ignored file of the workspace";
const COMMITS: &str = "each commit that only the workspace holds";

#[test]
fn a_change_is_committed_and_pushed_or_a_person_removes_the_workspace_with_it() {
    let setup = Setup::new();
    write(&setup.checkout().join("notes.md"), "mine\n");

    let steps = setup.refused(REMOVE, "mxv::workspace::dirty");

    assert_eq!(
        lines(&steps),
        [ARCHIVE, "retry", "mxv remove triage --force"]
    );
    loses(&steps[2], "mxv remove triage --force", FILES);
    git(&setup.checkout(), &["add", "notes.md"]);
    git(&setup.checkout(), &["commit", "--quiet", "-m", "Notes"]);
    // The commit is refused next, and its own step says how to keep it.
    let (exit, next) = setup.take(&steps[1], REMOVE, &[]);
    assert_eq!(exit, 1, "{next}");
    assert_eq!(next["code"], "mxv::checkout::unpushed_commits", "{next}");
    let steps = crate::driver::steps(&next);
    assert_eq!(line(&steps[0]), ARCHIVE);
    loses(&steps[2], "mxv remove triage --delete-unmerged", COMMITS);
    let commit = setup.head();
    run_git(&steps[1], "");
    setup.follow(&steps[1], REMOVE);
    assert!(!setup.workspace().exists());
    let origin = setup.root().join("origin.git");
    git(&origin, &["cat-file", "-e", &commit]);
}

#[test]
fn a_person_who_answers_yes_removes_the_workspace_with_its_changes() {
    let setup = Setup::new();
    write(&setup.checkout().join("notes.md"), "mine\n");
    let steps = setup.refused(REMOVE, "mxv::workspace::dirty");
    setup.follow(&steps[2], REMOVE);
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

    loses(&steps[2], "mxv remove triage --force", FILES);
    run_git(&steps[1], "");
    let notes = setup.moved(&setup.checkout().join("notes.md"));
    setup.follow(&steps[1], REMOVE);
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

/// Commits a `.gitignore` that ignores `.env`, pushes it and writes `.env`.
fn ignore_env(setup: &Setup) {
    write(&setup.checkout().join(".gitignore"), ".env\n");
    git(&setup.checkout(), &["add", ".gitignore"]);
    git(&setup.checkout(), &["commit", "--quiet", "-m", "Ignore"]);
    git(&setup.checkout(), &["push", "--quiet", "origin", "HEAD"]);
    write(&setup.checkout().join(".env"), "TOKEN=1\n");
}

/// Leaves work of one kind in the workspace of `setup`.
type Leave = fn(&Setup);

/// Each kind of work that stops a removal and that an archive keeps, with the
/// code of the refusal.
const KEPT: [(&str, Leave); 4] = [
    ("mxv::workspace::ignored_files", ignore_env),
    ("mxv::workspace::dirty", |setup| {
        write(&setup.checkout().join("notes.md"), "mine\n");
    }),
    ("mxv::checkout::unpushed_commits", |setup| {
        setup.commit();
    }),
    ("mxv::checkout::stashes", |setup| {
        write(&setup.checkout().join("notes.md"), "mine\n");
        let stash = ["stash", "push", "--quiet", "--include-untracked"];
        git(&setup.checkout(), &stash);
    }),
];

/// Returns what the checkout of `setup` holds: its state, its commit, its
/// stash entries and the text of `.env`.
fn held(setup: &Setup) -> (String, String, String, Option<String>) {
    let read = |args: &[&str]| git(&setup.checkout(), args);
    (
        read(&["status", "--porcelain", "--ignored"]),
        setup.head(),
        read(&["stash", "list", "--format=%H"]),
        fs::read_to_string(setup.checkout().join(".env")).ok(),
    )
}

#[test]
fn a_removal_that_work_stops_offers_the_archive_that_keeps_it_and_a_restore_brings_it_back() {
    for (code, leave) in KEPT {
        let setup = Setup::new();
        leave(&setup);
        let before = held(&setup);
        let (_, refusal) = setup.run(REMOVE);
        assert_eq!(refusal["code"], code, "{refusal}");
        let message = refusal["message"].as_str().unwrap();
        let kept = "; an archive of the workspace keeps all of it, and a restore brings it back";
        assert!(message.ends_with(kept), "{message}");
        let steps = crate::driver::steps(&refusal);
        assert_eq!(line(&steps[0]), ARCHIVE, "{refusal}");
        assert_eq!(line(&steps[1]), "retry", "{refusal}");
        for_a_person(&steps[2]);

        // The step runs as it prints, and asks nothing.
        let (exit, document) = setup.run(&["archive", "--workspace", "triage"]);

        assert_eq!(exit, 0, "{code}: {document}");
        assert!(!setup.workspace().exists(), "{code}");
        setup.done(&["restore", "triage", "--yes"]);
        assert_eq!(held(&setup), before, "{code}");
    }
}

#[test]
fn a_removal_names_the_declared_browser_test_output_that_the_offered_archive_deletes() {
    let setup = Setup::new();
    let checkout = setup.checkout();
    write(&checkout.join(".gitignore"), "test-results/\n");
    write(
        &checkout.join("mxv.toml"),
        "disposable = [\"test-results/\"]\n",
    );
    git(&checkout, &["add", ".gitignore", "mxv.toml"]);
    git(&checkout, &["commit", "--quiet", "-m", "Manifest"]);
    git(&checkout, &["push", "--quiet", "origin", "HEAD"]);
    write(&checkout.join("test-results/trace.zip"), "token");
    write(&checkout.join("notes.md"), "mine\n");

    let (_, refusal) = setup.run(REMOVE);

    assert_eq!(refusal["code"], "mxv::workspace::dirty", "{refusal}");
    let message = refusal["message"].as_str().unwrap();
    let kept = "; an archive of the workspace keeps this work, and a restore brings it back, but the archive deletes the browser-test output \"app: test-results/\", which the repository's mxv.toml declares disposable";
    assert!(message.ends_with(kept), "{message}");
    assert!(!message.contains("all of it"), "{message}");
    let steps = crate::driver::steps(&refusal);
    assert_eq!(line(&steps[0]), ARCHIVE, "{refusal}");

    let (exit, document) = setup.run(&["archive", "--workspace", "triage"]);

    assert_eq!(exit, 0, "{document}");
    setup.done(&["restore", "triage", "--yes"]);
    let notes = fs::read_to_string(checkout.join("notes.md")).unwrap();
    assert_eq!(notes, "mine\n");
    assert!(!checkout.join("test-results").exists());
}

#[test]
fn the_archive_step_keeps_the_work_of_a_worktree() {
    let setup = Setup::of(Kind::Worktree);
    write(&setup.checkout().join("notes.md"), "mine\n");
    let before = held(&setup);
    let steps = setup.refused(REMOVE, "mxv::workspace::dirty");
    assert_eq!(line(&steps[0]), ARCHIVE);
    let (exit, document) = setup.run(&["archive", "--workspace", "triage"]);
    assert_eq!(exit, 0, "{document}");
    setup.done(&["restore", "triage", "--yes"]);
    assert_eq!(held(&setup), before);
}

#[test]
fn the_archive_step_keeps_the_work_of_every_checkout() {
    let setup = Setup::new();
    let web = setup.workspace().join("web");
    setup.done(&["add", "-w", "triage", "--repo", "app", "--as", "web"]);
    write(&setup.checkout().join("notes.md"), "mine\n");
    write(&web.join("local.txt"), "only here\n");
    git(&web, &["add", "local.txt"]);
    git(&web, &["commit", "--quiet", "-m", "Local"]);
    let commit = git(&web, &["rev-parse", "HEAD"]);
    let steps = setup.refused(REMOVE, "mxv::checkout::unpushed_commits");
    assert_eq!(line(&steps[0]), ARCHIVE);
    let (exit, document) = setup.run(&["archive", "--workspace", "triage"]);
    assert_eq!(exit, 0, "{document}");
    setup.done(&["restore", "triage", "--yes"]);
    let notes = fs::read_to_string(setup.checkout().join("notes.md")).unwrap();
    assert_eq!(notes, "mine\n");
    assert_eq!(git(&web, &["rev-parse", "HEAD"]), commit);

    // One checkout that the archive would ask about takes the step away.
    write(&web.join(".git/hooks/pre-push"), "#!/bin/sh\n");
    let steps = setup.refused(REMOVE, "mxv::checkout::unpushed_commits");
    assert_eq!(line(&steps[0]), "retry");
}

#[test]
fn a_dry_run_of_a_removal_that_work_stops_offers_the_dry_run_of_the_archive() {
    let setup = Setup::new();
    ignore_env(&setup);
    let dry = &["remove", "triage", "--dry-run"];
    let steps = setup.refused(dry, "mxv::workspace::ignored_files");
    assert_eq!(line(&steps[0]), format!("{ARCHIVE} --dry-run"));
    let (exit, document) = setup.take(&steps[0], dry, &[]);
    assert_eq!(exit, 0, "{document}");
    assert!(setup.checkout().join(".env").is_file());
}

#[test]
fn a_removal_offers_no_archive_that_would_refuse_or_ask() {
    let refuses: Leave = |setup| {
        let nested = setup.checkout().join("nested");
        fs::create_dir_all(&nested).unwrap();
        git(&nested, &["init", "--quiet"]);
    };
    let asks: Leave = |setup| write(&setup.checkout().join(".git/hooks/pre-push"), "#!/bin/sh\n");
    for (code, leave) in KEPT {
        for more in [refuses, asks] {
            let setup = Setup::new();
            leave(&setup);
            more(&setup);
            let (exit, refusal) = setup.run(REMOVE);
            assert_eq!(exit, 1, "{code}: {refusal}");
            assert!(!refusal.to_string().contains("archive"), "{refusal}");
            assert!(setup.checkout().is_dir());
        }
    }
}

/// Returns the stable id of the workspace.
fn id(setup: &Setup) -> String {
    let (_, shown) = setup.run(&["show", "triage", "--full"]);
    let id = shown["data"][0]["id"].as_str();
    id.unwrap_or_else(|| panic!("{shown}")).to_owned()
}

#[test]
fn a_retry_of_a_removal_names_what_goes_in_any_case_and_then_deletes_it() {
    let setup = Setup::new();
    let id = id(&setup);
    let data = setup.root().join("data/mxv/services").join(&id);
    write(&data.join("postgres/PG_VERSION"), "17\n");
    // The directory that stands in for the login Keychain.
    let secret = setup.root().join("state/mxv/test-keychain");
    let secret = secret.join(format!("starmap.mxv-{id}/web/API_TOKEN"));
    write(&secret, "own");
    let manifest = setup.workspace().join("mxv.toml");
    write(&manifest, "# mine\n");
    write(&setup.checkout().join("notes.md"), "mine\n");

    let steps = setup.refused(REMOVE, "mxv::workspace::dirty");

    assert_eq!(
        lines(&steps),
        [ARCHIVE, "retry", "mxv remove triage --force"]
    );
    let steps = &steps[1..];
    let goes = [
        "service data",
        "the secrets that mxv saved for it in the login Keychain",
        "workspace manifest, which a person may have written",
    ];
    for step in steps {
        for goes in goes {
            assert!(repair(step).contains(goes), "{goes}: {step}");
        }
    }
    // Only the removal with --force deletes work that no refusal listed.
    for (step, forced) in steps.iter().zip([false, true]) {
        for goes in [
            "skip-worktree or assume-unchanged, each",
            "ignored file inside a submodule",
        ] {
            assert_eq!(repair(step).contains(goes), forced, "{goes}: {step}");
        }
    }
    let notes = setup.moved(&setup.checkout().join("notes.md"));
    let dry = setup.output(&["remove", "triage", "--dry-run"]);
    let dry = String::from_utf8(dry.stdout).unwrap();
    for goes in [
        data.to_str().unwrap(),
        manifest.to_str().unwrap(),
        "login Keychain",
    ] {
        assert!(dry.contains(goes), "{goes}: {dry}");
    }
    assert!(!dry.contains("skip-worktree"), "{dry}");
    assert!(secret.exists() && data.exists());
    setup.follow(&steps[0], REMOVE);
    assert!(!data.exists() && !secret.exists() && notes.exists());
}

#[test]
fn a_stash_comes_back_with_the_version_of_a_file_that_was_staged() {
    let setup = Setup::new();
    let notes = setup.checkout().join("notes.md");
    write(&notes, "staged\n");
    git(&setup.checkout(), &["add", "notes.md"]);
    write(&notes, "changed\n");
    git(&setup.checkout(), &["stash", "push", "--quiet"]);

    let steps = setup.refused(REMOVE, "mxv::checkout::stashes");

    run_git(&steps[1], "");
    let staged = git(&setup.checkout(), &["show", ":notes.md"]);
    assert_eq!(staged, "staged\n");
    assert_eq!(fs::read_to_string(&notes).unwrap(), "changed\n");
}

#[test]
fn a_path_with_backticks_stands_escaped_in_the_message_and_in_no_step() {
    let setup = Setup::new();
    let name = "out of `print` stock";
    write(
        &setup.checkout().join("mxv.toml"),
        &format!("disposable = [\"{name}/\"]\n"),
    );
    let exclude = "/out*\n/mxv.toml\n";
    write(&setup.checkout().join(".git/info/exclude"), exclude);
    write(&setup.checkout().join(name).join("a"), "1\n");
    git(&setup.checkout(), &["add", "--force", "mxv.toml"]);
    git(&setup.checkout(), &["commit", "--quiet", "-m", "Globs"]);
    git(
        &setup.checkout(),
        &["push", "--quiet", "origin", "HEAD:refs/heads/globs"],
    );

    let (exit, document) = setup.run(REMOVE);

    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["code"], "mxv::workspace::ignored_files");
    let message = document["message"].as_str().unwrap();
    let shown = name.replace('`', "\\u{60}");
    assert!(message.contains(&shown), "{message}");
    assert!(!message.contains('`'), "{message}");
    for step in crate::driver::steps(&document) {
        assert!(repair(&step).contains("the paths that this error lists"));
        assert!(!step.to_string().contains("stock"), "{step}");
    }
}

#[test]
fn an_archive_that_named_no_workspace_gives_a_person_the_name_of_the_one_it_was_in() {
    let setup = Setup::new();
    // A restore brings no hook back, so the archive has something to ask about.
    write(&setup.checkout().join(".git/hooks/pre-push"), "#!/bin/sh\n");
    let lock = setup.root().join("state/mxv/locks/triage.lock");
    fs::create_dir_all(lock.parent().unwrap()).unwrap();
    let held = fs::File::create(&lock).unwrap();
    held.lock().unwrap();
    let document = setup.inside(&["archive", "--force", "--yes"]);

    assert_eq!(document["code"], "mxv::workspace::busy", "{document}");
    let steps = crate::driver::steps(&document);
    assert_eq!(
        lines(&steps),
        [
            "mxv archive --workspace triage --force --dry-run",
            "mxv archive --workspace triage --force",
        ]
    );
    for_a_person(&steps[1]);
    drop(held);
    let caller = &["archive", "-w", "triage", "--force", "--yes"];
    let (exit, document) = setup.take(&steps[1], caller, &[]);
    assert_eq!(exit, 0, "{document}");
    assert!(!setup.workspace().exists());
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

#[test]
fn an_edit_that_the_index_hides_refuses_a_removal_until_the_mark_and_the_edit_are_gone() {
    let setup = Setup::new();
    setup.commit();
    git(&setup.checkout(), &["push", "--quiet", "origin", "HEAD"]);
    let hide = ["update-index", "--skip-worktree", "local.txt"];
    git(&setup.checkout(), &hide);
    write(&setup.checkout().join("local.txt"), "hidden\n");

    let steps = setup.refused(REMOVE, "mxv::workspace::dirty");

    // An archive cannot keep the edit, so no step offers one.
    assert_eq!(lines(&steps), ["retry", "mxv remove triage --force"]);
    assert!(
        repair(&steps[0]).contains("clear a file's skip-worktree"),
        "{steps:?}"
    );
    let dry = setup.output(&["remove", "triage", "--force", "--dry-run"]);
    let dry = String::from_utf8(dry.stdout).unwrap();
    assert!(
        dry.contains("each edit of a file that git's index marks"),
        "{dry}"
    );
    let show = ["update-index", "--no-skip-worktree", "local.txt"];
    git(&setup.checkout(), &show);
    git(&setup.checkout(), &["checkout", "--quiet", "local.txt"]);
    setup.follow(&steps[0], REMOVE);
    assert!(!setup.workspace().exists());
}

/// Clones the origin into the folder `to` of the checkout, which git does not
/// track, and commits on the branch `fix` of the clone. Returns the clone and
/// the commit.
fn untracked(setup: &Setup, to: &str) -> (std::path::PathBuf, String) {
    let folder = setup.checkout().join(to);
    let origin = setup.root().join("origin.git");
    let paths = [origin.to_str().unwrap(), folder.to_str().unwrap()];
    git(&setup.root(), &[&["clone", "--quiet"][..], &paths].concat());
    git(&folder, &["switch", "--quiet", "-c", "fix"]);
    write(&folder.join("book.txt"), "mine\n");
    git(&folder, &["add", "book.txt"]);
    git(&folder, &["commit", "--quiet", "-m", "Mine"]);
    let commit = git(&folder, &["rev-parse", "HEAD"]).trim().to_owned();
    (folder, commit)
}

/// Runs `mxv` with `args`, which refuses for commits, and returns the message
/// and the steps.
fn refused_for_commits(setup: &Setup, args: &[&str]) -> (String, Vec<serde_json::Value>) {
    let (_, refusal) = setup.run(args);
    let code = "mxv::checkout::unpushed_commits";
    assert_eq!(refusal["code"], code, "{refusal}");
    let message = refusal["message"].as_str().unwrap().to_owned();
    (message, crate::driver::steps(&refusal))
}

/// Checks that no repair of `steps`, without what the same command deletes in
/// any case, is longer than 30 words. The steps that a person takes say more.
fn short(steps: &[serde_json::Value]) {
    for step in steps {
        if step["then"]["kind"] == "terminal" {
            continue;
        }
        let own = repair(step).split("; the same command also").next();
        let words = own.unwrap().split_whitespace().count();
        assert!(words <= 30, "{words}: {step}");
    }
}

#[test]
fn a_commit_in_an_untracked_repository_is_pushed_from_its_own_folder() {
    let setup = Setup::new();
    let (folder, commit) = untracked(&setup, "library");

    let (message, steps) = refused_for_commits(&setup, REMOVE);

    let clone = setup.checkout();
    assert_eq!(
        message,
        format!(
            "the clone \"{}\" of the workspace triage holds 1 commit that no remote holds, in a repository that git does not track: \"{} in refs/heads/fix of library\"",
            clone.display(),
            &commit[..12]
        )
    );
    assert_eq!(
        lines(&steps),
        ["retry", "mxv remove triage --delete-unmerged"]
    );
    short(&steps);
    let push = format!("`git -C {} push origin fix`", folder.display());
    assert!(repair(&steps[0]).contains(&push), "{steps:?}");
    run_git(&steps[0], "");
    // The folder itself is an untracked path.
    let next = setup.refused(REMOVE, "mxv::workspace::dirty");
    assert!(!next.is_empty());
    setup.done(&["remove", "triage", "--force", "--yes"]);
    assert!(!setup.workspace().exists());
    let origin = setup.root().join("origin.git");
    git(&origin, &["cat-file", "-e", &commit]);
}

#[test]
fn a_clone_with_commits_and_an_untracked_repository_gets_a_step_for_each() {
    let setup = Setup::new();
    let own = setup.commit();
    let (_, commit) = untracked(&setup, "tools/lint");

    let (message, steps) = refused_for_commits(&setup, REMOVE);

    let first = message.find("that origin did not hold").unwrap();
    let also = message
        .find("it also holds 1 commit that no remote holds")
        .unwrap();
    assert!(first < also, "{message}");
    assert!(message.contains(&own[..12]), "{message}");
    let named = format!("{} in refs/heads/fix of tools/lint", &commit[..12]);
    assert!(message.contains(&named), "{message}");
    assert_eq!(
        lines(&steps),
        ["retry", "retry", "mxv remove triage --delete-unmerged"]
    );
    short(&steps);
    run_git(&steps[0], "");
    run_git(&steps[1], "");
    setup.refused(REMOVE, "mxv::workspace::dirty");
}

#[test]
fn a_commit_without_a_branch_in_an_untracked_repository_gets_one() {
    let setup = Setup::new();
    let (folder, commit) = untracked(&setup, "library");
    git(&folder, &["switch", "--quiet", "--detach"]);
    git(&folder, &["branch", "--quiet", "-D", "fix"]);

    let (_, steps) = refused_for_commits(&setup, REMOVE);

    short(&steps);
    let branch = format!("branch <NAME> {}`", &commit[..12]);
    assert!(repair(&steps[0]).contains(&branch), "{steps:?}");
    run_git(&steps[0], "kept");
    let kept = git(&folder, &["rev-parse", "kept"]);
    assert_eq!(kept.trim(), commit);
}

#[test]
fn an_untracked_repository_without_a_remote_is_moved_out() {
    let setup = Setup::new();
    let (folder, _) = untracked(&setup, "library");
    git(&folder, &["remote", "remove", "origin"]);

    let (_, steps) = refused_for_commits(&setup, REMOVE);

    assert_eq!(
        lines(&steps),
        ["retry", "mxv remove triage --delete-unmerged"]
    );
    short(&steps);
    let text = repair(&steps[0]);
    assert!(text.contains("move"), "{text}");
    assert!(text.contains(folder.to_str().unwrap()), "{text}");
    setup.moved(&folder);
    setup.follow(&steps[0], REMOVE);
    assert!(!setup.workspace().exists());
}

#[test]
fn a_dry_run_a_refusal_and_a_result_count_the_same_commits() {
    let setup = Setup::new();
    setup.commit();
    untracked(&setup, "library");
    let forced = &["remove", "triage", "--force", "--yes"];
    let (_, refusal) = setup.run(forced);
    assert_eq!(refusal["fields"]["commits"], 2, "{refusal}");
    let all = ["remove", "triage", "--force", "--delete-unmerged"];
    let dry = [&all[..], &["--dry-run"]].concat();
    let (_, planned) = setup.run(&dry);
    assert_eq!(planned["data"]["checkouts"][0]["stray_commits"], 2);
    let shown = String::from_utf8(setup.output(&dry).stdout).unwrap();
    let checkout = setup.checkout();
    let checkout = checkout.display();
    for line in [
        format!("mxv would delete 1 commit of the checkout \"{checkout}\" that is not on origin."),
        format!(
            "mxv would delete 1 commit of the repository \"library\" in the checkout \"{checkout}\", which no remote of it holds."
        ),
    ] {
        assert!(shown.contains(&line), "{shown}");
    }
    let (question, exit, done) = setup.asked(&all);
    for commits in [
        format!("It deletes 1 commit of the checkout \"{checkout}\" that is not on origin."),
        format!(
            "It deletes 1 commit of the repository \"library\" in the checkout \"{checkout}\", which no remote of it holds."
        ),
    ] {
        assert!(question.contains(&commits), "{question}");
    }
    assert_eq!(exit, 0, "{done}");
    assert_eq!(done["data"]["checkouts"][0]["stray_commits"], 2);
    assert_eq!(done["data"]["checkouts"][0]["unmerged_commits"], 1);
}

#[test]
fn a_repository_that_git_cannot_read_has_a_field_and_a_step_of_its_own() {
    let setup = Setup::new();
    let (folder, _) = untracked(&setup, "library");
    fs::rename(folder.join(".git/HEAD"), folder.join(".git/HEAD.aside")).unwrap();
    let forced = &["remove", "triage", "--force", "--yes"];

    let (_, refusal) = setup.run(forced);

    let code = "mxv::checkout::unpushed_commits";
    assert_eq!(refusal["code"], code, "{refusal}");
    assert_eq!(refusal["fields"]["unread_repository"], true, "{refusal}");
    assert!(refusal["fields"]["unread_submodule"].is_null(), "{refusal}");
    let message = refusal["message"].as_str().unwrap();
    let named = "has a repository that git does not track and cannot read, \"library\", so mxv cannot tell which commits it holds";
    assert!(message.contains(named), "{message}");
    let steps = crate::driver::steps(&refusal);
    short(&steps);
    assert!(repair(&steps[0]).contains("move"), "{steps:?}");
}

/// Adds the submodule `shelf` to the checkout of `setup`, pushes that, and
/// returns a commit on the branch `fix` of the submodule that no remote holds.
/// Its files are gone afterwards, and the checkout is clean.
fn in_a_submodule_without_files(setup: &Setup) -> String {
    let checkout = setup.checkout();
    let origin = setup.root().join("origin.git");
    let local = ["-c", "protocol.file.allow=always", "submodule", "--quiet"];
    let add = ["add", origin.to_str().unwrap(), "shelf"];
    git(&checkout, &[&local[..], &add].concat());
    git(&checkout, &["commit", "--quiet", "-m", "Add the shelf"]);
    let shelf = checkout.join("shelf");
    git(&shelf, &["switch", "--quiet", "-c", "fix"]);
    write(&shelf.join("book.txt"), "mine\n");
    git(&shelf, &["add", "book.txt"]);
    git(&shelf, &["commit", "--quiet", "-m", "Mine"]);
    let commit = git(&shelf, &["rev-parse", "HEAD"]).trim().to_owned();
    git(&checkout, &["rm", "--quiet", "--force", "shelf"]);
    git(&checkout, &["commit", "--quiet", "-m", "Drop the shelf"]);
    git(&checkout, &["push", "--quiet", "origin", "HEAD"]);
    assert!(!shelf.exists());
    commit
}

#[test]
fn a_commit_in_a_submodule_whose_files_are_gone_is_pushed_from_its_git_directory() {
    let setup = Setup::new();
    in_a_submodule_without_files(&setup);

    let (_, steps) = refused_for_commits(&setup, REMOVE);

    short(&steps);
    let modules = setup.checkout().join(".git/modules/shelf");
    let push = format!(
        "`git -C {} --work-tree=. push origin fix`",
        modules.display()
    );
    assert!(repair(&steps[0]).contains(&push), "{steps:?}");
    run_git(&steps[0], "");
    setup.done(REMOVE);
    assert!(!setup.workspace().exists());
}

#[test]
fn a_commit_without_a_branch_in_a_submodule_whose_files_are_gone_gets_one() {
    let setup = Setup::new();
    let commit = in_a_submodule_without_files(&setup);
    let modules = setup.checkout().join(".git/modules/shelf");
    write(&modules.join("HEAD"), &format!("{commit}\n"));
    fs::remove_file(modules.join("refs/heads/fix")).unwrap();

    let (_, steps) = refused_for_commits(&setup, REMOVE);

    short(&steps);
    run_git(&steps[0], "kept");
    let kept = fs::read_to_string(modules.join("refs/heads/kept")).unwrap();
    assert_eq!(kept.trim(), commit);
}

#[test]
fn no_verb_contacts_the_remote_of_a_repository_inside_a_checkout() {
    use std::os::unix::fs::PermissionsExt as _;

    let setup = Setup::new();
    let (folder, commit) = untracked(&setup, "library");
    let (first, rest) = commit.split_at(2);
    fs::remove_file(folder.join(".git/objects").join(first).join(rest)).unwrap();
    let (marker, program) = (setup.root().join("ran"), setup.root().join("program"));
    write(
        &program,
        &format!("#!/bin/sh\n: > '{}'\n", marker.display()),
    );
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
    for (key, value) in [
        ("core.repositoryFormatVersion", "1"),
        ("extensions.partialClone", "origin"),
        ("remote.origin.promisor", "true"),
        ("remote.origin.uploadpack", program.to_str().unwrap()),
    ] {
        git(&folder, &["config", key, value]);
    }

    let forced = ["remove", "triage", "--force", "--delete-unmerged"];
    for args in [
        &["remove", "triage", "--dry-run"][..],
        &["archive", "--workspace", "triage", "--dry-run"],
        &["archive", "--workspace", "triage", "--yes"],
        &["status", "triage"],
        &[&forced[..], &["--dry-run"]].concat(),
    ] {
        setup.output(args);
        assert!(!marker.exists(), "{args:?}");
    }
    let (_, refusal) = setup.run(&["remove", "triage", "--force", "--yes"]);
    assert_eq!(refusal["fields"]["unread_repository"], true, "{refusal}");
    assert!(!marker.exists());
}
