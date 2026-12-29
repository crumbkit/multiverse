//! End-to-end tests of when `mxv archive` asks a question, and of what an
//! archive that asks none keeps.

use super::test_output::{NAMES, deleted, ignoring, kept, restore, text};
use super::*;

const ARCHIVE: &[&str] = &["archive", "-w", "triage"];
const PLAN: &[&str] = &["archive", "-w", "triage", "--dry-run"];

/// What a state of a workspace does to a new one.
type Prepare<'a> = &'a dyn Fn(&Setup);

/// Installs a hook in the clone, which a restore does not bring back, so an
/// archive has a warning to ask about.
pub(super) fn install_hook(setup: &Setup) {
    write(&setup.checkout().join(".git/hooks/pre-push"), "#!/bin/sh\n");
}

/// Checks that an archive with `flags` asks: the dry run says so, and without
/// a person the archive refuses and the workspace stays.
fn asks(setup: &Setup, flags: &[&str]) {
    let (exit, planned) = setup.run(&[PLAN, flags].concat());
    assert_eq!(exit, 0, "{planned}");
    assert_eq!(planned["data"]["would_ask"], true, "{planned}");
    let (exit, document) = setup.run(&[ARCHIVE, flags].concat());
    assert_eq!(exit, 1, "{document}");
    assert_eq!(
        document["code"], "mxv::confirmation::needs_yes",
        "{document}"
    );
    assert!(setup.checkout().is_dir());
}

/// Returns every file below `dir` with its bytes, without git's own.
fn files(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut found = Vec::new();
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.file_name().unwrap() == ".git" {
            continue;
        }
        if path.is_dir() {
            found.extend(files(&path));
        } else {
            found.push((path.clone(), fs::read(&path).unwrap()));
        }
    }
    found.sort();
    found
}

#[test]
fn an_archive_that_a_restore_undoes_asks_nothing_and_the_restore_brings_back_every_byte() {
    let clean = |_: &Setup| {};
    let dirty = |setup: &Setup| {
        write(&setup.checkout().join("staged.txt"), "staged\n");
        git(&setup.checkout(), &["add", "staged.txt"]);
        write(&setup.checkout().join("staged.txt"), "changed\n");
        write(&setup.checkout().join("draft.txt"), "draft\n");
    };
    let unpushed = |setup: &Setup| {
        setup.commit_locally();
    };
    let stashed = |setup: &Setup| {
        write(&setup.checkout().join("idea.txt"), "idea\n");
        let stash = ["stash", "push", "--quiet", "--include-untracked"];
        git(&setup.checkout(), &stash);
    };
    let ignored = |setup: &Setup| setup.ignore_env();
    let states: [(&str, Prepare<'_>); 5] = [
        ("clean", &clean),
        ("dirty", &dirty),
        ("unpushed", &unpushed),
        ("stashed", &stashed),
        ("ignored", &ignored),
    ];
    for (state, prepare) in states {
        let setup = Setup::new();
        prepare(&setup);
        let checkout = setup.checkout();
        let read = || {
            (
                files(&checkout),
                git(&checkout, &["status", "--porcelain", "--ignored"]),
                git(&checkout, &["stash", "list", "--format=%H"]),
                setup.head(),
            )
        };
        let before = read();
        let (exit, planned) = setup.run(PLAN);
        assert_eq!(exit, 0, "{state}: {planned}");
        assert_eq!(planned["data"]["would_ask"], false, "{state}: {planned}");

        let (exit, document) = setup.run(ARCHIVE);

        assert_eq!(exit, 0, "{state}: {document}");
        assert_eq!(document["data"]["would_ask"], Value::Null, "{document}");
        assert!(!setup.workspace().exists(), "{state}");
        restore(&setup);
        assert_eq!(read(), before, "{state}");
    }
}

#[test]
fn an_archive_asks_about_a_path_that_only_the_repository_manifest_declares() {
    let setup = Setup::new();
    setup.declare_manifest_disposable();
    asks(&setup, &[]);
}

#[test]
fn an_archive_deletes_declared_browser_test_output_without_a_question() {
    for name in NAMES {
        for folder in [format!("{name}/"), format!("web/{name}/")] {
            let setup = Setup::new();
            ignoring(&setup, &format!(".env\n{name}/\n"), &[&folder]);
            let output = setup.checkout().join(&folder);
            write(&output.join("trace.zip"), "token");
            write(&setup.checkout().join(".env"), "KEY=1\n");
            let (exit, planned) = setup.run(PLAN);
            assert_eq!(exit, 0, "{folder}: {planned}");
            assert_eq!(planned["data"]["would_ask"], false, "{folder}: {planned}");

            let (exit, document) = setup.run(ARCHIVE);

            assert_eq!(exit, 0, "{folder}: {document}");
            assert_eq!(deleted(&document), [format!("app/{folder}")]);
            assert_eq!(kept(&document), ["app/.env"], "{folder}");
            restore(&setup);
            assert!(!output.exists(), "{folder}");
            let env = fs::read_to_string(setup.checkout().join(".env")).unwrap();
            assert_eq!(env, "KEY=1\n", "{folder}");
        }
    }
}

#[test]
fn an_archive_asks_about_another_declared_path_beside_browser_test_output() {
    let setup = Setup::new();
    let declared = ["data/", "test-results/"];
    ignoring(&setup, "data/\ntest-results/\n", &declared);
    let rows = setup.checkout().join("data/rows.db");
    let trace = setup.checkout().join("test-results/trace.zip");
    write(&rows, "rows");
    write(&trace, "token");
    asks(&setup, &[]);
    assert!(rows.is_file() && trace.is_file());
}

#[test]
fn an_archive_asks_about_a_declared_path_inside_a_folder_named_like_test_output() {
    let setup = Setup::new();
    let checkout = setup.checkout();
    write(&checkout.join("test-results/baseline.txt"), "tracked");
    git(&checkout, &["add", "test-results/baseline.txt"]);
    let inside = "test-results/data/";
    ignoring(&setup, &format!("{inside}\n"), &[inside]);
    let rows = checkout.join(inside).join("rows.db");
    write(&rows, "rows");
    asks(&setup, &[]);
    assert!(rows.is_file());
}

#[test]
fn an_archive_asks_about_what_force_loses_and_force_alone_asks_nothing() {
    let setup = Setup::new();
    let nested = setup.checkout().join("nested");
    fs::create_dir_all(&nested).unwrap();
    git(&nested, &["init", "--quiet"]);
    asks(&setup, &["--force"]);
    fs::remove_dir_all(&nested).unwrap();
    let (exit, document) = setup.run(&[ARCHIVE, &["--force"]].concat());
    assert_eq!(exit, 0, "{document}");
}

#[test]
fn an_archive_asks_about_a_warning() {
    let setup = Setup::new();
    install_hook(&setup);
    asks(&setup, &[]);
}

#[test]
fn an_archive_asks_before_it_stops_a_unit() {
    let setup = Setup::new();
    setup.start_process();
    asks(&setup, &[]);
    let (exit, document) = setup.run(&["down", "-w", "triage"]);
    assert_eq!(exit, 0, "{document}");
    // The file that declares the unit is uncommitted work, which stays.
    let (exit, document) = setup.run(ARCHIVE);
    assert_eq!(exit, 0, "{document}");
}

/// Commits a change in the checkout of `setup`, pushes it with an upstream, and
/// writes the marks that the GitHub CLI and editors leave.
fn work_as_usual(setup: &Setup) {
    let checkout = setup.checkout();
    setup.commit_locally();
    git(&checkout, &["push", "--quiet", "-u", "origin", "HEAD"]);
    let branch = git(&checkout, &["branch", "--show-current"]);
    let mark = |name: &str| format!("branch.{}.{name}", branch.trim());
    for (key, value) in [
        ("remote.origin.gh-resolved".to_owned(), "base"),
        (mark("gh-merge-base"), "main"),
        (mark("vscode-merge-base"), "origin/main"),
        (mark("github-pr-owner-number"), "acme#app#7"),
    ] {
        git(&checkout, &["config", &key, value]);
    }
}

#[test]
fn an_ordinary_workspace_on_a_new_or_an_existing_branch_is_archived_without_a_question() {
    for start in [&[][..], &["--branch", "topic"][..], &["--pr", "7"][..]] {
        let setup = Setup::new();
        let source = setup.root().join("app");
        git(&source, &["switch", "--quiet", "-c", "topic"]);
        git(
            &source,
            &["commit", "--quiet", "--allow-empty", "-m", "Topic"],
        );
        git(
            &source,
            &[
                "push",
                "--quiet",
                "origin",
                "HEAD:refs/heads/topic",
                "HEAD:refs/pull/7/head",
            ],
        );
        git(&source, &["switch", "--quiet", "main"]);
        let (exit, document) = setup.run(&["remove", "triage", "--yes"]);
        assert_eq!(exit, 0, "{document}");
        let new = [&["new", "triage", "--repo", "app"], start].concat();
        let (exit, document) = setup.run(&new);
        assert_eq!(exit, 0, "{start:?}: {document}");
        work_as_usual(&setup);
        write(&setup.checkout().join("notes.txt"), "mine\n");

        let (exit, document) = setup.run(ARCHIVE);

        assert_eq!(exit, 0, "{start:?}: {document}");
        assert_eq!(document["data"]["warnings"], serde_json::json!([]));
    }
}

#[test]
fn an_archive_asks_about_a_file_that_a_restore_would_write_otherwise() {
    use std::os::unix::fs::PermissionsExt as _;
    let setup = Setup::new();
    let checkout = setup.checkout();
    write(&checkout.join(".gitattributes"), "* text=auto\n");
    git(&checkout, &["add", ".gitattributes"]);
    git(&checkout, &["commit", "--quiet", "-m", "Attributes"]);
    let notes = checkout.join("notes.txt");
    write(&notes, "one\r\n");
    asks(&setup, &[]);
    write(&notes, "one\n");
    fs::set_permissions(&notes, fs::Permissions::from_mode(0o600)).unwrap();
    asks(&setup, &[]);
    fs::set_permissions(&notes, fs::Permissions::from_mode(0o644)).unwrap();
    let (exit, document) = setup.run(ARCHIVE);
    assert_eq!(exit, 0, "{document}");
}

/// Returns a fake docker that holds `volumes` of the workspace, whose
/// containers ran, and `extra` from the second listing on.
fn docker(setup: &Setup, volumes: &[&str], extra: Option<&str>) -> FakeDocker {
    let state = setup.root().join("state/mxv");
    write(&state.join("runs/triage/.containers"), "");
    FakeDocker::new(&setup.root(), &state, &setup.workspace_id(), volumes, extra)
}

#[test]
fn an_archive_asks_about_a_docker_volume_only_when_it_deletes_it() {
    let setup = Setup::new();
    let docker = docker(&setup, &["data"], None);
    let deletes = [ARCHIVE, &["--delete-volumes"]].concat();
    let plan = [PLAN, &["--delete-volumes"]].concat();
    let (exit, planned) = setup.run_with_docker(&docker, &plan);
    assert_eq!(exit, 0, "{planned}");
    assert_eq!(planned["data"]["would_ask"], true, "{planned}");
    let (exit, document) = setup.run_with_docker(&docker, &deletes);
    assert_eq!(exit, 1, "{document}");
    assert_eq!(
        document["code"], "mxv::confirmation::needs_yes",
        "{document}"
    );
    assert!(setup.checkout().is_dir());
    let (exit, document) = setup.run_with_docker(&docker, ARCHIVE);
    assert_eq!(exit, 0, "{document}");
    assert!(!docker.logged().contains("volume rm"));
}

#[test]
fn a_volume_that_docker_gains_after_an_unasked_plan_keeps_the_workspace() {
    let setup = Setup::new();
    let docker = docker(&setup, &[], Some("search"));
    let deletes = [ARCHIVE, &["--delete-volumes"]].concat();

    let (exit, document) = setup.run_with_docker(&docker, &deletes);

    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["code"], "mxv::archive::changed", "{document}");
    assert!(!docker.logged().contains("volume rm"));
    assert!(setup.checkout().is_dir());
}

#[test]
fn a_unit_that_starts_after_an_unasked_plan_keeps_the_workspace_and_runs_on() {
    let setup = Setup::new();
    let state = setup.root().join("state/mxv");
    write(
        &setup.checkout().join("mxv.toml"),
        "[processes.sleeper]\nargv = [\"sh\", \"-c\", \"exec sleep 600\"]\n",
    );
    write(&state.join("runs/triage/.containers"), "");
    let blocked = setup.root().join("docker-blocked");
    let release = setup.root().join("docker-release");
    // The archive lists the volumes after it read which units run, so the
    // blocked listing stands for the time between the plan and the lock.
    let id = setup.workspace_id();
    let docker = FakeDocker::new_blocking(&setup.root(), &state, &id, &[], (&blocked, &release));
    let deletes = [ARCHIVE, &["--delete-volumes"]].concat();

    let (archived, started) = std::thread::scope(|scope| {
        let archiving = scope.spawn(|| setup.run_with_docker(&docker, &deletes));
        let released = Release(release.clone());
        wait_for_file(&blocked, || archiving.is_finished());
        let started = setup.run(&["up", "-w", "triage"]);
        drop(released);
        (archiving.join().unwrap(), started)
    });
    let (_, status) = setup.run(&["status", "-w", "triage"]);
    let _ = setup.run(&["down", "-w", "triage"]);

    assert_eq!(started.0, 0, "{}", started.1);
    let (exit, document) = archived;
    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["code"], "mxv::archive::changed", "{document}");
    assert_eq!(status["data"][0]["state"], "running", "{status}");
    assert!(setup.checkout().is_dir());
}

#[test]
fn an_unasked_archive_keeps_browser_test_output_and_yes_deletes_it() {
    for (yes, kept) in [(false, true), (true, false)] {
        let setup = Setup::new();
        ignoring(&setup, "test-results/\n", &[]);
        let trace = setup.checkout().join("test-results/trace.zip");
        write(&trace, "token");
        let flags: &[&str] = if yes { &["--yes"] } else { &[] };
        let (exit, document) = setup.run(&[ARCHIVE, flags].concat());
        assert_eq!(exit, 0, "{document}");
        restore(&setup);
        assert_eq!(trace.exists(), kept, "yes: {yes}");
    }
}

#[test]
fn the_text_names_the_workspace_first_and_says_how_it_comes_back() {
    let setup = Setup::new();
    setup.ignore_env();
    let (exit, planned) = text(&setup, PLAN);
    assert_eq!(exit, 0, "{planned}");
    assert!(
        planned.starts_with("mxv would archive the workspace triage.\n"),
        "{planned}"
    );
    let unasked = "Without --dry-run, the command archives the workspace and asks no question.\n";
    assert!(planned.contains(unasked), "{planned}");
    install_hook(&setup);
    let (_, planned) = text(&setup, PLAN);
    let asked =
        "Without --dry-run, the command asks a question before it archives the workspace.\n";
    assert!(planned.contains(asked), "{planned}");
    // With `--yes`, the real run asks nothing.
    let (_, planned) = text(&setup, &[PLAN, &["--yes"]].concat());
    assert!(planned.contains(unasked), "{planned}");
    fs::remove_file(setup.checkout().join(".git/hooks/pre-push")).unwrap();

    let (exit, printed) = text(&setup, ARCHIVE);

    assert_eq!(exit, 0, "{printed}");
    assert!(
        printed.starts_with("mxv archived the workspace triage.\n"),
        "{printed}"
    );
    assert!(printed.contains("mxv kept 1 ignored file"), "{printed}");
    assert!(
        printed.contains("`mxv restore triage` brings the workspace back.\n"),
        "{printed}"
    );
}
