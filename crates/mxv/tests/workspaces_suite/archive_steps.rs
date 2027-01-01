//! End-to-end tests of the next steps of a refused `mxv archive`, `mxv
//! restore` and `mxv remove --archived`, for each state in which a refusal
//! can arise. Each test provokes the refusal, makes the repair that a step
//! names, runs the step as it prints, from outside the workspace, and goes
//! on until the refused command has done its work.

#![expect(
    clippy::disallowed_methods,
    reason = "the tests write, move and delete the files that a person would"
)]

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use snapbox::cmd::Command;

use crate::driver::{Setup, for_a_person, line, lines, read_json, repair, steps, write};
use crate::support::{GIT_ENV, PATH, git, repository};

const ARCHIVE: &[&str] = &["archive", "-w", "triage", "--yes"];
const RESTORE: &[&str] = &["restore", "triage", "--yes"];

impl Setup {
    /// Takes `step`, a dry run, which succeeds and leaves the archive.
    fn looks(&self, step: &Value) {
        assert!(line(step).ends_with(" --dry-run"), "{step}");
        let (exit, document) = self.take(step, &[], &[]);
        assert_eq!(exit, 0, "{step}: {document}");
        assert!(self.archive_record().exists(), "{step}");
    }

    /// Moves the archived workspace's record, archive and pin back beside
    /// the workspace that a restore rebuilt, as a restore that stopped before
    /// it deleted the archive leaves them.
    fn stop_restore_before_its_deletion(&self) {
        self.done(ARCHIVE);
        let saved = fs::read_to_string(self.archive_record()).unwrap();
        self.done(RESTORE);
        write(&self.archive_record(), &saved);
        let checkout = &read_json(&self.archive_record())["checkouts"][0];
        let mirror = PathBuf::from(checkout["mirror"].as_str().unwrap());
        let text = |key: &str| checkout[key].as_str().unwrap();
        git(&mirror, &["update-ref", text("pin"), text("commit")]);
    }

    /// Returns the directory of the mirrors.
    fn mirrors(&self) -> PathBuf {
        self.root().join("data/mxv/mirrors")
    }
}

const NAME_TAKEN: &str = "mxv::archive::name_taken";
const UNUSABLE: &str = "mxv::archive::checkout_unusable";
const RESTORE_NAME_TAKEN: &str = "mxv::restore::name_taken";
const REMOVE_ARCHIVE: &str = "mxv remove --archived triage";
const LOOK_AT_ARCHIVE: &str = "mxv remove --archived triage --dry-run";
const LOOK_AT_RESTORE: &str = "mxv restore triage --dry-run";

/// Checks that `steps` are one repair in words, which names no command, and
/// then the refused command again.
fn only_words(steps: &[Value]) {
    assert_eq!(lines(steps), ["retry"], "{steps:?}");
    assert!(!repair(&steps[0]).contains('`'), "{steps:?}");
}

#[test]
fn a_name_that_an_older_archive_holds_is_freed_by_the_removal_that_says_what_it_deletes() {
    let setup = Setup::new();
    setup.done(ARCHIVE);
    setup.done(&["new", "triage", "--repo", "app"]);
    // An older mxv wrote archives without the workspace's stable id, which
    // mxv does not move to a dated name.
    let path = setup.archive_record();
    let mut record: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    record.as_object_mut().unwrap().remove("workspace_id");
    fs::write(&path, record.to_string()).unwrap();

    let steps = setup.refused(ARCHIVE, NAME_TAKEN);

    assert_eq!(lines(&steps), [LOOK_AT_ARCHIVE, REMOVE_ARCHIVE]);
    for_a_person(&steps[1]);
    assert!(repair(&steps[1]).contains("deletes the archive with the commits"));
    setup.looks(&steps[0]);
    // The restore that the refusal named before fails for the same name.
    setup.refused(RESTORE, RESTORE_NAME_TAKEN);
    setup.follow(&steps[1], ARCHIVE);
    assert!(!setup.workspace().exists());
}

#[test]
fn a_name_that_a_stopped_restore_left_taken_is_freed_by_the_restore_that_a_person_confirms() {
    for emptied in [false, true] {
        let setup = Setup::new();
        setup.commit();
        setup.stop_restore_before_its_deletion();
        if emptied {
            // The directory is there, so the restore takes the workspace for
            // whole, and only the archive still holds the commit.
            fs::remove_dir_all(setup.checkout()).unwrap();
            fs::create_dir(setup.checkout()).unwrap();
        }

        let steps = setup.refused(ARCHIVE, NAME_TAKEN);

        assert_eq!(lines(&steps), [LOOK_AT_RESTORE, "mxv restore triage"]);
        setup.looks(&steps[0]);
        for_a_person(&steps[1]);
        assert!(repair(&steps[1]).contains("deletes the archive"));
        assert!(repair(&steps[1]).contains("every commit and file that you need"));
        if !emptied {
            setup.follow(&steps[1], ARCHIVE);
        }
    }
}

fn make_executable(path: &Path) {
    use std::os::unix::fs::PermissionsExt as _;
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn an_archive_that_a_process_stops_goes_on_once_the_process_ended() {
    let setup = Setup::new();
    let mut child = std::process::Command::new("sleep")
        .arg("60")
        .current_dir(setup.checkout())
        .spawn()
        .unwrap();
    let steps = setup.refused(ARCHIVE, "mxv::archive::in_use");
    child.kill().unwrap();
    child.wait().unwrap();

    assert_eq!(lines(&steps), ["retry"]);
    let (exit, document) = setup.take(&steps[0], ARCHIVE, &[]);
    assert_eq!(exit, 0, "{document}");
}

#[test]
fn a_clone_whose_git_directory_is_somewhere_else_gets_a_text_of_its_own() {
    let setup = Setup::new();
    let git_dir = setup.checkout().join(".git");
    let aside = setup.moved(&git_dir);
    write(&git_dir, &format!("gitdir: {}\n", aside.display()));
    let steps = setup.refused(ARCHIVE, UNUSABLE);
    only_words(&steps);
    assert!(
        repair(&steps[0]).starts_with("put the .git directory of the clone"),
        "{steps:?}"
    );
    assert!(!repair(&steps[0]).contains("does not list"), "{steps:?}");
    fs::remove_file(&git_dir).unwrap();
    fs::rename(aside, &git_dir).unwrap();
    setup.follow(&steps[0], ARCHIVE);
}

#[test]
fn a_clone_that_cannot_be_read_is_archived_after_the_repair_that_its_state_needs() {
    // The `.git` directory is there, and git cannot read it.
    let setup = Setup::new();
    let head = setup.checkout().join(".git/HEAD");
    let text = fs::read_to_string(&head).unwrap();
    fs::write(&head, "").unwrap();
    let steps = setup.refused(ARCHIVE, UNUSABLE);
    only_words(&steps);
    assert!(repair(&steps[0]).contains("it is there"), "{steps:?}");
    fs::write(&head, text).unwrap();
    setup.follow(&steps[0], ARCHIVE);

    for gone in [".git", ""] {
        let setup = Setup::new();
        let path = setup.checkout().join(gone);
        let aside = setup.moved(&path);
        let steps = setup.refused(ARCHIVE, UNUSABLE);
        assert_eq!(lines(&steps), ["retry"], "{steps:?}");
        assert!(repair(&steps[0]).starts_with("put the "), "{steps:?}");
        fs::rename(aside, path).unwrap();
        setup.follow(&steps[0], ARCHIVE);
    }
}

#[test]
fn a_checkout_that_is_a_link_or_has_no_commit_is_archived_after_its_repair() {
    let setup = Setup::new();
    let aside = setup.moved(&setup.checkout());
    std::os::unix::fs::symlink(&aside, setup.checkout()).unwrap();
    let steps = setup.refused(ARCHIVE, UNUSABLE);
    assert!(repair(&steps[0]).contains("symbolic link"), "{steps:?}");
    fs::remove_file(setup.checkout()).unwrap();
    fs::rename(aside, setup.checkout()).unwrap();
    setup.follow(&steps[0], ARCHIVE);

    let setup = Setup::new();
    git(
        &setup.checkout(),
        &["switch", "--quiet", "--orphan", "empty"],
    );
    let steps = setup.refused(ARCHIVE, UNUSABLE);
    only_words(&steps);
    git(&setup.checkout(), &["switch", "--quiet", "triage"]);
    setup.follow(&steps[0], ARCHIVE);
}

#[test]
fn a_workspace_directory_that_an_archive_cannot_read_is_archived_after_its_repair() {
    // The workspace's directory is a link.
    let setup = Setup::new();
    let aside = setup.moved(&setup.workspace());
    std::os::unix::fs::symlink(&aside, setup.workspace()).unwrap();
    let steps = setup.refused(ARCHIVE, UNUSABLE);
    assert!(
        repair(&steps[0]).contains(setup.workspace().to_str().unwrap()),
        "{steps:?}"
    );
    fs::remove_file(setup.workspace()).unwrap();
    fs::rename(aside, setup.workspace()).unwrap();
    setup.follow(&steps[0], ARCHIVE);

    // The workspace manifest has a second name.
    let setup = Setup::new();
    let manifest = setup.workspace().join("mxv.toml");
    write(&manifest, "disposable = [\"cache/\"]\n");
    fs::hard_link(&manifest, setup.root().join("other.toml")).unwrap();
    let steps = setup.refused(ARCHIVE, UNUSABLE);
    assert!(repair(&steps[0]).contains("put a copy"), "{steps:?}");
    let copy = setup.root().join("copy.toml");
    fs::copy(&manifest, &copy).unwrap();
    fs::rename(&copy, &manifest).unwrap();
    setup.follow(&steps[0], ARCHIVE);
}

#[test]
fn an_archive_of_an_unfinished_checkout_names_the_add_that_finishes_it() {
    let setup = Setup::new();
    let docs = setup.root().join("docs");
    git(&setup.root(), &["clone", "--quiet", "origin.git", "docs"]);
    let shim = setup.root().join("shim/git");
    write(
        &shim,
        &format!(
            "#!/bin/sh\nfor word in \"$@\"; do [ \"$word\" = clone ] && kill -9 $PPID && exit 1; done\nPATH={PATH}\nexec git \"$@\"\n"
        ),
    );
    make_executable(&shim);
    let path = format!("{}:{PATH}", shim.parent().unwrap().display());
    let args = ["add", "-w", "triage", "--repo", "docs", "--as", "docs"];
    let command = Command::new(env!("CARGO_BIN_EXE_mxv")).args(args);
    let output = setup.with_variables(command, &path).output().unwrap();
    assert_eq!(output.status.code(), None, "{output:?}");

    let steps = setup.refused(ARCHIVE, UNUSABLE);

    let add = format!(
        "mxv add --workspace triage --repo {} --as docs",
        docs.display()
    );
    assert_eq!(steps[0], json!({"kind": "run", "call": add}));
    // The record cannot say whether the stopped run had `--branch triage`.
    assert_eq!(
        steps[1]["then"],
        json!({"kind": "run", "call": format!("{add} --branch triage")})
    );
    assert_eq!(steps.len(), 2);
    setup.follow(&steps[0], ARCHIVE);
}

#[test]
fn a_lost_mirror_comes_back_with_a_new_workspace_of_the_repository() {
    for moved in [false, true] {
        let setup = Setup::new();
        let commit = setup.commit();
        fs::remove_dir_all(setup.mirrors()).unwrap();
        let repo = if moved {
            fs::rename(setup.source(), setup.root().join("elsewhere")).unwrap();
            setup.checkout()
        } else {
            setup.source()
        };

        let steps = setup.refused(ARCHIVE, "mxv::archive::mirror_missing");

        assert_eq!(
            lines(&steps),
            [
                "retry",
                format!("mxv new <NAME> --repo {}", repo.display()).as_str()
            ]
        );
        let (exit, document) = setup.take(&steps[1], ARCHIVE, &[("<NAME>", "other")]);
        assert_eq!(exit, 0, "{document}");
        setup.done(ARCHIVE);
        setup.done(&["remove", "other", "--yes"]);
        setup.done(RESTORE);
        assert_eq!(setup.head(), commit);
    }
}

#[test]
fn a_mirror_that_the_repository_no_longer_names_is_made_from_the_clone_and_records_no_address() {
    let setup = Setup {
        dir: tempfile::tempdir().unwrap(),
        path: PATH.to_owned(),
    };
    let source = repository(&setup.root());
    let origin = format!("file://{}", setup.root().join("origin.git").display());
    git(&source, &["remote", "set-url", "origin", &origin]);
    setup.done(&["new", "triage", "--repo", "app"]);
    git(
        &source,
        &["remote", "set-url", "origin", "https://example.invalid/a/b"],
    );
    fs::remove_dir_all(setup.mirrors()).unwrap();

    let steps = setup.refused(ARCHIVE, "mxv::archive::mirror_missing");

    assert_eq!(
        line(&steps[1]),
        format!("mxv new <NAME> --repo {}", setup.checkout().display())
    );
    let (exit, document) = setup.take(&steps[1], ARCHIVE, &[("<NAME>", "other")]);
    assert_eq!(exit, 0, "{document}");
    let other = setup.root().join("mxv/other/app");
    let made = git(&other, &["config", "--local", "remote.origin.url"]);
    assert_eq!(made.trim(), origin);
    let objects = fs::read_to_string(other.join(".git/objects/info/alternates")).unwrap();
    let mirror = Path::new(objects.trim()).parent().unwrap();
    let recorded = git(mirror, &["config", "--default", "", "--get", "mxv.origin"]);
    assert_eq!(recorded.trim(), "");
    setup.done(ARCHIVE);
}

#[test]
fn a_mirror_that_was_moved_is_put_back() {
    let setup = Setup::new();
    let aside = setup.moved(&setup.mirrors());
    let steps = setup.refused(ARCHIVE, "mxv::archive::mirror_missing");
    fs::rename(aside, setup.mirrors()).unwrap();
    setup.follow(&steps[0], ARCHIVE);
}

/// Leaves a merge paused in the checkout of `setup`.
fn pause_merge(setup: &Setup) {
    let checkout = setup.checkout();
    for (branch, text) in [("one", "1\n"), ("two", "2\n")] {
        git(&checkout, &["switch", "--quiet", "-c", branch, "triage"]);
        write(&checkout.join("file"), text);
        git(&checkout, &["add", "file"]);
        git(&checkout, &["commit", "--quiet", "-m", branch]);
    }
    let merge = std::process::Command::new("git")
        .arg("-C")
        .arg(&checkout)
        .args(["merge", "--quiet", "one"])
        .envs(GIT_ENV.iter().copied())
        .output()
        .unwrap();
    assert!(!merge.status.success(), "{merge:?}");
}

#[test]
fn work_that_an_archive_cannot_keep_is_finished_first_or_lost_by_name() {
    let unkeepable = "mxv::archive::unkeepable";
    let setup = Setup::new();
    let results = declare_results(&setup);
    pause_merge(&setup);
    let (_, refusal) = setup.run(ARCHIVE);
    let item = refusal["fields"]["items"][0].as_str().unwrap();
    let message = refusal["message"].as_str().unwrap();
    assert!(
        message.contains("An archive with --force also deletes \"app: test-results/\""),
        "{message}"
    );
    let steps = setup.refused(ARCHIVE, unkeepable);
    assert_eq!(
        lines(&steps),
        ["retry", "mxv archive --workspace triage --force"]
    );
    for_a_person(&steps[1]);
    assert!(repair(&steps[1]).contains("deletes each path that this error says only"));
    let abort = item.split('`').nth(3).unwrap();
    let words: Vec<&str> = abort.split(' ').skip(1).collect();
    git(Path::new("/"), &words);
    setup.moved(&results);
    setup.follow(&steps[0], ARCHIVE);

    let setup = Setup::new();
    pause_merge(&setup);
    for (given, kept) in [(&["--dry-run"][..], " --dry-run"), (&["--yes"][..], "")] {
        let args = [&["archive", "-w", "triage"][..], given].concat();
        let steps = setup.refused(&args, unkeepable);
        assert_eq!(
            line(steps.last().unwrap()),
            format!("mxv archive --workspace triage --force{kept}")
        );
    }
    let steps = setup.refused(ARCHIVE, unkeepable);
    setup.follow(&steps[1], ARCHIVE);
}

#[test]
fn a_paused_merge_whose_resolution_is_staged_is_finished_and_not_aborted() {
    let setup = Setup::new();
    pause_merge(&setup);
    write(&setup.checkout().join("file"), "resolved\n");
    git(&setup.checkout(), &["add", "file"]);
    let (_, refusal) = setup.run(ARCHIVE);
    let item = refusal["fields"]["items"][0].as_str().unwrap();
    let (finish, abort) = item
        .split_once(" Only a person decides to abort it")
        .unwrap();
    assert!(!finish.contains("abort"), "{item}");
    assert!(abort.contains("drops the conflict resolutions"), "{item}");
    let steps = steps(&refusal);
    let first = repair(&steps[0]);
    assert!(
        first.contains("abort, discard or delete nothing without asking a person"),
        "{first}"
    );

    let commit = finish.split('`').nth(1).unwrap();
    let words: Vec<&str> = commit.split(' ').skip(1).chain(["--no-edit"]).collect();
    git(Path::new("/"), &words);
    setup.follow(&steps[0], ARCHIVE);
    setup.done(RESTORE);
    assert_eq!(
        fs::read_to_string(setup.checkout().join("file")).unwrap(),
        "resolved\n"
    );
}

/// Declares `test-results/` disposable in the repository's own `mxv.toml`,
/// and writes a report there.
fn declare_results(setup: &Setup) -> PathBuf {
    let checkout = setup.checkout();
    write(&checkout.join(".git/info/exclude"), "test-results/\n");
    write(
        &checkout.join("mxv.toml"),
        "disposable = [\"test-results/\"]\n",
    );
    git(&checkout, &["add", "mxv.toml"]);
    git(&checkout, &["commit", "--quiet", "-m", "Declare"]);
    let results = checkout.join("test-results");
    write(&results.join("report.html"), "ok\n");
    results
}

#[test]
fn a_restore_whose_mirror_is_gone_says_first_to_put_it_back() {
    let code = "mxv::restore::mirror_missing";
    let setup = Setup::new();
    setup.done(ARCHIVE);
    fs::remove_dir_all(setup.mirrors()).unwrap();
    for (given, expected) in [
        (
            &[][..],
            &["retry", "mxv restore triage --from-origin", REMOVE_ARCHIVE][..],
        ),
        (
            &["--dry-run"],
            &[
                "retry",
                "mxv restore triage --from-origin --dry-run",
                REMOVE_ARCHIVE,
            ],
        ),
        (
            &["--force", "--yes"],
            &[
                "mxv restore triage --force --dry-run",
                "mxv restore triage --force",
                "mxv restore triage --force --from-origin",
                REMOVE_ARCHIVE,
            ],
        ),
    ] {
        let args = [&["restore", "triage"][..], given].concat();
        let steps = setup.refused(&args, code);
        assert_eq!(lines(&steps), expected);
        assert!(repair(&steps[0]).starts_with("put each mirror"));
    }
    let steps = setup.refused(RESTORE, code);
    for_a_person(&steps[1]);
    setup.follow(&steps[1], RESTORE);
}

#[test]
fn a_restore_whose_mirror_holds_the_only_commit_keeps_it_once_the_mirror_is_back() {
    // Origin lacked the commit when mxv archived it, or lost it since.
    for (pushed, back) in [(false, true), (false, false), (true, true), (true, false)] {
        let setup = Setup::new();
        let commit = setup.commit();
        if pushed {
            git(
                &setup.checkout(),
                &["push", "--quiet", "origin", "HEAD:refs/heads/triage"],
            );
        }
        setup.done(ARCHIVE);
        let aside = setup.moved(&setup.mirrors());
        if pushed {
            let origin = setup.root().join("origin.git");
            git(&origin, &["update-ref", "-d", "refs/heads/triage"]);
            git(&origin, &["gc", "--quiet", "--prune=now"]);
        }

        let steps = setup.refused(RESTORE, "mxv::restore::mirror_missing");

        assert_eq!(
            lines(&steps),
            ["retry", "mxv restore triage --from-origin", REMOVE_ARCHIVE]
        );
        for_a_person(&steps[1]);
        let check = repair(&steps[1]);
        assert!(check.contains("each commit that origin no longer holds"));
        assert!(check.contains("deletes the archive"), "{check}");
        if back {
            fs::rename(aside, setup.mirrors()).unwrap();
        }
        setup.follow(&steps[usize::from(!back)], RESTORE);
        assert_eq!(setup.head() == commit, back);
    }
}

#[test]
fn a_restore_goes_on_once_nothing_is_in_the_place_of_the_directory() {
    let setup = Setup::new();
    setup.done(ARCHIVE);
    write(&setup.workspace().join("notes.txt"), "mine\n");
    let steps = setup.refused(RESTORE, RESTORE_NAME_TAKEN);
    let expected = format!("move \"{}\" out of the way", setup.workspace().display());
    assert_eq!(
        steps,
        [json!({"kind": "after", "repair": expected, "then": {"kind": "retry"}})]
    );
    let aside = setup.moved(&setup.workspace());
    setup.follow(&steps[0], RESTORE);
    assert!(aside.join("notes.txt").exists());
}

#[test]
fn a_restore_beside_a_newer_workspace_names_the_removal_of_either_and_what_it_deletes() {
    let setup = Setup::new();
    let commit = setup.commit();
    setup.done(ARCHIVE);
    setup.done(&["new", "triage", "--repo", "app"]);

    let steps = setup.refused(RESTORE, RESTORE_NAME_TAKEN);

    assert_eq!(
        lines(&steps),
        [
            "mxv remove triage --dry-run",
            "mxv remove triage",
            REMOVE_ARCHIVE
        ]
    );
    setup.looks(&steps[0]);
    steps[1..].iter().for_each(for_a_person);
    assert!(repair(&steps[1]).contains("and keeps the archive"));
    setup.follow(&steps[1], RESTORE);
    assert_eq!(setup.head(), commit);
}

#[test]
fn a_restored_workspace_whose_directory_is_gone_is_whole_again_once_it_is_back() {
    let setup = Setup::new();
    setup.stop_restore_before_its_deletion();
    let aside = setup.moved(&setup.workspace());
    let steps = setup.refused(RESTORE, RESTORE_NAME_TAKEN);
    let expected = format!("put the directory \"{}\" back", setup.workspace().display());
    assert!(repair(&steps[0]).starts_with(&expected), "{steps:?}");
    fs::rename(aside, setup.workspace()).unwrap();
    setup.looks(&steps[0]);
    setup.follow(&steps[1], RESTORE);
    setup.done(ARCHIVE);
}

#[test]
fn a_restore_whose_commit_is_gone_goes_on_once_the_mirror_is_back() {
    let code = "mxv::restore::commit_missing";
    // A clone without an origin, whose mirror held the only commit.
    let setup = Setup::new();
    git(&setup.checkout(), &["remote", "remove", "origin"]);
    let commit = setup.commit();
    setup.done(ARCHIVE);
    let aside = setup.moved(&setup.mirrors());
    let steps = setup.refused(RESTORE, code);
    assert!(
        repair(&steps[0]).starts_with("put the mirror "),
        "{steps:?}"
    );
    fs::rename(aside, setup.mirrors()).unwrap();
    setup.follow(&steps[0], RESTORE);
    assert_eq!(setup.head(), commit);
}

#[test]
fn a_restore_whose_record_holds_a_refused_origin_goes_on_once_the_record_has_another() {
    let setup = Setup::new();
    let commit = setup.commit();
    setup.done(ARCHIVE);
    let path = setup.archive_record();
    let whole = fs::read_to_string(&path).unwrap();
    let mut record = read_json(&path);
    record["checkouts"][0]["origin"] = "https://example.invalid/acme/app?x=1".into();
    write(&path, &record.to_string());

    let steps = setup.refused(RESTORE, "mxv::archive::origin_refused");

    assert_eq!(
        lines(&steps),
        ["retry", "mxv new <NAME> --repo <PATH|ORIGIN>"]
    );
    assert_eq!(
        repair(&steps[0]),
        format!(
            "change the origin of the clone \"app\" in the archive's record \"{}\" to a URL without the query and fragment",
            path.display()
        )
    );
    let values = [("<NAME>", "other"), ("<PATH|ORIGIN>", "app")];
    let (exit, document) = setup.take(&steps[1], RESTORE, &values);
    assert_eq!(exit, 0, "{document}");
    assert!(path.exists());
    write(&path, &whole);
    setup.follow(&steps[0], RESTORE);
    assert_eq!(setup.head(), commit);
}
