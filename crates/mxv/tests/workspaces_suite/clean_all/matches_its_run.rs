//! What the dry run and the question of `mxv clean` say is what its run does.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;

use super::{Setup, program, reason, row, wait, wait_for_file, write, write_bytes};
use crate::support::{PATH, git};

/// The sentence of the question that says what a refused archive does.
const FALLBACK: &str =
    "When an archive refuses, mxv deletes that workspace's disposable directories instead.";

/// A process that works in a directory. Dropping it stops the process, also
/// when the test fails.
#[expect(
    clippy::disallowed_types,
    reason = "the library's process module is private, and the test only stops the process"
)]
struct Sleeper(std::process::Child);

impl Sleeper {
    /// Starts a process whose working directory is `dir`.
    fn inside(dir: &Path) -> Self {
        Self(
            std::process::Command::new("/bin/sleep")
                .arg("600")
                .current_dir(dir)
                .spawn()
                .unwrap(),
        )
    }
}

impl Drop for Sleeper {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Makes origin unreachable for every checkout of `setup`.
fn without_origin(setup: &Setup) {
    let origin = setup.root().join("origin.git");
    fs::rename(&origin, setup.root().join("elsewhere.git")).unwrap();
}

/// Makes the workspace `name` with a commit of its own that nobody merged.
fn with_commit(setup: &Setup, name: &str) -> PathBuf {
    let checkout = setup.created(name, &[]);
    write(&checkout.join("notes.md"), "text");
    git(&checkout, &["add", "notes.md"]);
    git(&checkout, &["commit", "--quiet", "-m", "Notes"]);
    checkout
}

/// Returns the reason that `mxv sweep --dry-run` gives for keeping the
/// workspace `name`, whose merged check is the one of `mxv clean`.
fn sweep_reason(setup: &Setup, name: &str) -> String {
    let (exit, document) = setup.json(&["sweep", "--dry-run"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(row(&document, name)["state"], "kept", "{document}");
    reason(&document, name)
}

/// Runs a dry run of `mxv clean --all` and then the run itself, checks that
/// both keep the workspace `name` with the same reason, apart from its idle
/// age, and returns it.
fn kept_by_both(setup: &Setup, name: &str) -> String {
    let (exit, planned) = setup.json(&["clean", "--all", "--dry-run"]);
    assert_eq!(exit, 0, "{planned}");
    let (exit, document) = setup.json(&["clean", "--all", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(row(&planned, name)["state"], "kept", "{planned}");
    assert_eq!(row(&document, name)["state"], "kept", "{document}");
    assert_eq!(
        without_age(&reason(&planned, name)),
        without_age(&reason(&document, name))
    );
    reason(&planned, name)
}

/// Returns `why` without the age after "idle for ", because a second can pass
/// between a dry run and its run.
fn without_age(why: &str) -> &str {
    why.strip_prefix("idle for ").map_or(why, |rest| {
        rest.trim_start_matches(|letter: char| letter.is_ascii_alphanumeric())
    })
}

#[test]
fn a_merged_check_that_cannot_fetch_names_why_in_the_kept_row() {
    let setup = Setup::new();
    with_commit(&setup, "billing");
    without_origin(&setup);

    let why = kept_by_both(&setup, "billing");

    assert!(
        why.starts_with("mxv could not fetch origin in \"app\": "),
        "{why}"
    );
    assert_eq!(why, sweep_reason(&setup, "billing"));
}

#[test]
fn a_merged_check_that_cannot_read_a_checkout_names_why_in_the_kept_row() {
    let setup = Setup::new();
    let checkout = with_commit(&setup, "billing");
    write(&checkout.join("notes.md"), "edited");
    git(&checkout, &["stash", "--quiet"]);
    // Only the merged check lists the stashes with this option.
    program(
        &setup.root().join("bin"),
        "git",
        &format!(
            "#!/bin/sh\ncase \"$*\" in *--walk-reflogs*) exit 1;; esac\nPATH={PATH}\nexec git \"$@\"\n"
        ),
    );

    let why = kept_by_both(&setup, "billing");

    assert!(why.starts_with("mxv could not read it: "), "{why}");
    assert_eq!(why, sweep_reason(&setup, "billing"));
}

#[test]
fn a_merged_check_that_gh_cannot_answer_names_why_in_the_kept_row() {
    let setup = Setup::new();
    with_commit(&setup, "billing");
    // A CI runner has a `gh` of its own in `/usr/bin`.
    program(&setup.root().join("bin"), "gh", "#!/bin/sh\nexit 1\n");

    let why = kept_by_both(&setup, "billing");

    assert_eq!(
        why,
        "mxv could not check whether the branch \"billing\" of \"app\" merged, so it keeps the workspace: `gh pr list` exited with an error; `gh auth status` says whether gh is signed in"
    );
    assert_eq!(why, sweep_reason(&setup, "billing"));
}

#[test]
fn an_idle_workspace_whose_merged_check_cannot_fetch_is_archived_as_idle() {
    let setup = Setup::new();
    setup.config("archive_idle = \"1s\"\narchive_max_file = \"4B\"\n");
    with_commit(&setup, "billing");
    let refused = with_commit(&setup, "spike");
    write(&refused.join("big.bin"), "TOKEN=abc");
    without_origin(&setup);
    wait(Duration::from_secs(2));

    let (exit, document) = setup.json(&["clean", "--all", "--dry-run"]);

    assert_eq!(exit, 0, "{document}");
    assert_eq!(row(&document, "billing")["state"], "would_archive");
    let why = reason(&document, "billing");
    assert!(why.starts_with("idle for "), "{why}");
    // A refused archive says more than the failed check.
    assert_eq!(row(&document, "spike")["state"], "kept", "{document}");
    let why = reason(&document, "spike");
    assert!(why.contains("but the archive refuses: "), "{why}");
}

#[test]
fn the_dry_run_keeps_a_merged_workspace_that_a_process_outside_phase_works_in() {
    let setup = Setup::new();
    setup.merged("fix-login", &[]);
    setup.merged("fix-logout", &[]);
    let _inside = Sleeper::inside(&setup.checkout("fix-login"));

    let question = setup.question(&["clean", "--all"]);
    let why = kept_by_both(&setup, "fix-login");

    assert!(question.contains("Archive fix-logout ("), "{question}");
    assert!(!question.contains("fix-login"), "{question}");
    assert!(
        why.starts_with(
            "its branch merged into main, but the archive refuses: the workspace fix-login is in use: process "
        ),
        "{why}"
    );
    assert!(why.contains(" outside phase works in it, in "), "{why}");
    assert_eq!(setup.live(), ["fix-login"]);
}

#[test]
fn the_shell_that_started_the_dry_run_does_not_keep_a_merged_workspace() {
    let setup = Setup::new();
    setup.merged("fix-login", &[]);

    let output = std::process::Command::new("/bin/sh")
        .args(["-c", "\"$0\" clean --all --dry-run --json --full; exit $?"])
        .arg(env!("CARGO_BIN_EXE_mxv"))
        .env_clear()
        .envs(setup.variables())
        .current_dir(setup.checkout("fix-login"))
        .output()
        .unwrap();

    let document: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        row(&document, "fix-login")["state"],
        "would_archive",
        "{document}"
    );
}

#[test]
fn the_question_names_a_workspace_that_the_archive_pass_archives_only_in_the_archive_line() {
    let setup = Setup::new();
    for name in ["fix-login", "reading-list"] {
        if name == "fix-login" {
            setup.merged(name, &[]);
        } else {
            setup.created(name, &[]);
        }
        write_bytes(&setup.checkout(name).join("target/debug/app"), 1024);
    }

    let question = setup.question(&["clean", "--all", "--idle", "0s"]);

    let lines: Vec<&str> = question.lines().collect();
    assert_eq!(
        lines[..2],
        [
            "Delete the disposable directories of 1 workspace?".to_owned(),
            format!(
                "Archive fix-login (its branch merged into main)? `mxv restore NAME` brings each one back. {FALLBACK}"
            ),
        ],
        "{question}"
    );
    assert!(
        lines[2].starts_with("A yes deletes the disposable directories of the workspace reading-list, and archives the workspace fix-login. Go on? [y/N]"),
        "{question}"
    );
    // Neither workspace is idle for a week, so a refused archive of this one
    // would delete nothing, and the question does not say that it would.
    let question = setup.question(&["clean", "--all"]);
    assert!(question.contains("Archive fix-login ("), "{question}");
    assert!(!question.contains("disposable directories"), "{question}");
}

/// Makes the idle workspace `triage` with build output and the directory
/// `data/`, which only its `mxv.toml` declares disposable.
fn idle_with_declared_data(setup: &Setup) -> PathBuf {
    setup.config("archive_idle = \"1s\"\narchive_max_file = \"4B\"\n");
    let checkout = setup.created("triage", &[]);
    write(&checkout.join("mxv.toml"), "disposable = [\"data/\"]\n");
    write(&checkout.join(".gitignore"), "data/\n");
    git(&checkout, &["add", "mxv.toml", ".gitignore"]);
    git(&checkout, &["commit", "--quiet", "-m", "Manifest"]);
    write(&checkout.join("data/pg.db"), "rows");
    write_bytes(&checkout.join("target/debug/app"), 1024);
    wait(Duration::from_secs(2));
    checkout
}

/// Runs `run` with the directory that holds mxv after it checked again that
/// `triage` is idle, and writes a file meanwhile that its archive refuses.
fn refused_at_the_last_moment<T: Send>(
    setup: &Setup,
    checkout: &Path,
    run: impl FnOnce(&Path) -> T + Send,
) -> T {
    let pause = setup.root().join("pause");
    fs::create_dir_all(&pause).unwrap();
    std::thread::scope(|scope| {
        let cleaning = scope.spawn(|| run(&pause));
        wait_for_file(&pause.join("paused"), || cleaning.is_finished());
        write(&checkout.join("big.bin"), "TOKEN=abc");
        write(&pause.join("release"), "");
        cleaning.join().unwrap()
    })
}

/// The arguments of the runs that delete from a workspace changed just now.
const CLEAN_NOW: [&str; 4] = ["clean", "--all", "--idle", "0s"];

#[test]
fn a_refused_archive_never_deletes_a_path_that_only_the_repository_declares() {
    // The question does not list the path of a workspace that it archives by
    // name, so when the archive refuses and falls back to the disposable pass,
    // that pass keeps the declared path, also with `--disposable`.
    for flags in [&[][..], &["--disposable"]] {
        let setup = Setup::new();
        let checkout = idle_with_declared_data(&setup);
        let args = [&CLEAN_NOW[..], flags, &["--json", "--full"]].concat();

        let (question, rest) = refused_at_the_last_moment(&setup, &checkout, |pause| {
            setup.answered("y", &args, &[("MXV_TEST_ARCHIVE_PAUSE", pause)])
        });

        assert!(question.contains("Archive triage ("), "{question}");
        assert!(question.contains(FALLBACK), "{question}");
        assert!(!question.contains("data/"), "{question}");
        assert!(
            question.contains("deletes 1 path that only a mxv.toml declares disposable"),
            "{question}"
        );
        assert!(rest.contains("but the archive refuses: "), "{rest}");
        assert!(rest.contains("\"cleaned\""), "{rest}");
        assert!(rest.contains("no person confirmed it"), "{rest}");
        assert!(checkout.join("data/pg.db").is_file(), "{flags:?}: {rest}");
        assert!(!checkout.join("target").exists(), "{flags:?}: {rest}");
        assert_eq!(setup.live(), ["triage"]);
    }
}

#[test]
fn a_refused_archive_deletes_a_declared_path_with_disposable_and_yes() {
    let setup = Setup::new();
    let checkout = idle_with_declared_data(&setup);

    let output = refused_at_the_last_moment(&setup, &checkout, |pause| {
        setup
            .command(&CLEAN_NOW)
            .args(["--disposable", "--yes", "--json", "--full"])
            .env("MXV_TEST_ARCHIVE_PAUSE", pause)
            .output()
            .unwrap()
    });

    let document: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(row(&document, "triage")["state"], "cleaned", "{document}");
    assert!(
        reason(&document, "triage").contains("but the archive refuses: "),
        "{document}"
    );
    assert!(!checkout.join("data").exists(), "{document}");
    assert!(!checkout.join("target").exists(), "{document}");
}

#[test]
fn a_refused_archive_that_leaves_nothing_to_delete_keeps_the_workspace() {
    let setup = Setup::new();
    let checkout = idle_with_declared_data(&setup);
    fs::remove_dir_all(checkout.join("target")).unwrap();
    wait(Duration::from_secs(2));
    let args = [&CLEAN_NOW[..], &["--json", "--full"]].concat();

    let (question, rest) = refused_at_the_last_moment(&setup, &checkout, |pause| {
        setup.answered("y", &args, &[("MXV_TEST_ARCHIVE_PAUSE", pause)])
    });

    assert!(!question.contains(FALLBACK), "{question}");
    assert!(rest.contains("\"kept\""), "{rest}");
    assert!(!rest.contains("\"cleaned\""), "{rest}");
    assert!(checkout.join("data/pg.db").is_file(), "{rest}");
}

#[test]
fn a_refused_archive_with_a_list_gives_its_reason_on_one_line() {
    let setup = Setup::new();
    setup.config("archive_idle = \"1s\"\narchive_max_file = \"4B\"\n");
    let checkout = setup.created("spike", &[]);
    write(&checkout.join("big.bin"), "TOKEN=abc");
    write(&checkout.join("notes.md"), "many words");
    wait(Duration::from_secs(2));

    let why = kept_by_both(&setup, "spike");

    assert!(!why.contains('\n'), "{why:?}");
    let (_, items) = why
        .split_once(", but the archive refuses: mxv cannot archive spike, because it holds work an archive cannot keep: \"app\": ")
        .unwrap_or_else(|| panic!("{why}"));
    assert!(items.contains("; \"app\": the "), "{why}");
    assert!(!why.contains(".;") && !why.contains(".."), "{why}");
    assert!(
        why.ends_with(". `mxv archive --workspace spike --dry-run` says what an archive of it does, or what stops it"),
        "{why}"
    );
    let (_, printed) = setup.text(&["clean", "--all", "--dry-run"]);
    assert!(!printed.contains("\\n"), "{printed}");
}
