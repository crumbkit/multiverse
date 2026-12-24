//! End-to-end tests of the next steps and commands in the results of
//! `mxv list`, `status`, `sweep`, `repair`, `remove`, `clean` and
//! `definition`, for the states in which a result has one. Each test provokes
//! the state, takes the command from the result, runs it from outside the
//! workspace as it prints, and goes on until it has done its work.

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
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::driver::{Kind, Setup, read_json, write};
use crate::support::git;

const LIST: &[&str] = &["list"];
const ARCHIVED: &[&str] = &["list", "--archived"];
const STATUS: &[&str] = &["status", "-w", "triage"];

/// One next step of a result, or one command that its text names.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Next {
    /// The sentence of the step.
    text: String,
    /// The command line, or nothing for a step in words.
    line: String,
}

impl Next {
    /// Reports whether the step is for a person at a terminal.
    fn for_a_person(&self) -> bool {
        self.text.contains("let a person at a terminal")
    }
}

/// Returns the entries of `next` in `document`.
fn next(document: &Value) -> Vec<Next> {
    let steps = document["next"].as_array().cloned().unwrap_or_default();
    let step = |step: &Value| {
        let commands = step["commands"].as_array().unwrap();
        assert!(commands.len() < 2, "{step}");
        Next {
            text: step["text"].as_str().unwrap().to_owned(),
            line: commands.first().map_or_else(String::new, |command| {
                command["call"].as_str().unwrap().to_owned()
            }),
        }
    };
    steps.iter().map(step).collect()
}

/// Returns the command lines of `steps`, those of a person after `person: `.
fn lines(steps: &[Next]) -> Vec<String> {
    let line = |step: &Next| {
        let who = if step.for_a_person() { "person: " } else { "" };
        format!("{who}{}", step.line)
    };
    steps.iter().map(line).collect()
}

/// Returns each command of mxv or git between backticks in `text`.
fn commands(text: &str) -> Vec<String> {
    let parts = text.split('`').skip(1).step_by(2);
    parts
        .filter(|part| part.starts_with("mxv ") || part.starts_with("git "))
        .map(str::to_owned)
        .collect()
}

impl Setup {
    /// Runs `args`, which print a listing, and returns its next steps.
    fn next(&self, args: &[&str]) -> Vec<Next> {
        next(&self.run(args).1)
    }

    /// Takes `step`, which succeeds, a person's at a terminal, and returns
    /// the document.
    fn takes(&self, step: &Next) -> Value {
        assert!(!step.line.contains("--yes"), "{step:?}");
        let kind = if step.for_a_person() {
            assert!(step.text.contains("because the command"), "{step:?}");
            "terminal"
        } else {
            "run"
        };
        let (exit, document) = self.take(&json!({"kind": kind, "call": step.line}), &[], &[]);
        assert_eq!(exit, 0, "{step:?}: {document}");
        document
    }

    /// Takes the command `line` of a text, as an agent does.
    fn takes_line(&self, line: &str) -> Value {
        self.takes(&Next {
            text: String::new(),
            line: line.to_owned(),
        })
    }

    /// Takes the command `line` of a text, as a person at a terminal does.
    fn person_takes(&self, line: &str) -> Value {
        self.takes(&Next {
            text: "let a person at a terminal, because the command".to_owned(),
            line: line.to_owned(),
        })
    }

    /// Checks that `args` list nothing broken.
    fn whole(&self, args: &[&str]) {
        let (exit, document) = self.run(args);
        assert_eq!(exit, 0, "{args:?}: {document}");
    }

    fn archives(&self) -> PathBuf {
        self.root().join("state/mxv/archives")
    }

    fn archive_record(&self) -> PathBuf {
        self.archives().join("triage/archive.json")
    }

    /// Writes `value` at `key` of the record at `path`.
    fn set(&self, path: &Path, key: &str, value: Value) {
        let mut record = read_json(path);
        record[key] = value;
        write(path, &serde_json::to_string_pretty(&record).unwrap());
    }

    fn archive(&self) {
        self.done(&["archive", "-w", "triage", "--yes"]);
    }

    /// Returns the mirror that holds the archive's pins.
    fn mirror(&self) -> PathBuf {
        let record = read_json(&self.archive_record());
        PathBuf::from(record["checkouts"][0]["mirror"].as_str().unwrap())
    }

    fn delete_pin(&self) {
        let record = read_json(&self.archive_record());
        let pin = record["checkouts"][0]["pin"].as_str().unwrap().to_owned();
        git(&self.mirror(), &["update-ref", "-d", &pin]);
    }

    /// Archives the workspace, and puts its record back in the state
    /// `retiring` beside an archive in `state`, as an archive that stopped
    /// after it deleted the checkout leaves the two.
    fn stop_archive(&self, state: &str) {
        let mut kept = read_json(&self.record());
        self.archive();
        let id = read_json(&self.archive_record())["id"].clone();
        kept["state"] = json!({"retiring": {"archive": id}});
        write(&self.record(), &kept.to_string());
        self.set(&self.archive_record(), "state", state.into());
    }

    /// Archives and restores the workspace, and writes the archive back as
    /// one that stopped before it deleted a checkout.
    fn stop_archive_before_a_checkout(&self) {
        self.archive();
        let saved = fs::read_to_string(self.archive_record()).unwrap();
        self.done(&["restore", "triage", "--yes"]);
        write(&self.archive_record(), &saved);
        self.set(&self.archive_record(), "state", "retiring".into());
        self.pin_back();
        let id = read_json(&self.archive_record())["id"].clone();
        let state = json!({"retiring": {"archive": id}});
        self.set(&self.record(), "state", state);
    }

    /// Writes the archive's pin again.
    fn pin_back(&self) {
        let checkout = read_json(&self.archive_record())["checkouts"][0].clone();
        let text = |key: &str| checkout[key].as_str().unwrap().to_owned();
        git(
            &self.mirror(),
            &["update-ref", &text("pin"), &text("commit")],
        );
    }
}

#[test]
fn an_empty_list_gives_the_command_that_makes_a_workspace() {
    let setup = Setup::new();
    setup.done(&["remove", "triage", "--yes"]);

    let steps = setup.next(LIST);

    assert_eq!(
        lines(&steps),
        ["mxv new <NAME> --repo <PATH|ORIGIN> --no-sweep"]
    );
    let (_, text) = setup.run_text(LIST);
    assert!(text.contains("note: no workspace exists yet\n"), "{text}");
    let step = json!({"kind": "run", "call": steps[0].line});
    let values = [("<NAME>", "triage"), ("<PATH|ORIGIN>", "app")];
    let (exit, document) = setup.take(&step, &[], &values);
    assert_eq!(exit, 0, "{document}");
    assert!(setup.checkout().is_dir());
    assert_eq!(lines(&setup.next(LIST)), ["mxv show <NAME>..."]);
    // No archive is there, so no step restores one.
    assert_eq!(setup.next(ARCHIVED), []);
}

#[test]
fn a_stopped_archive_is_finished_by_the_step_of_each_listing() {
    for args in [LIST, ARCHIVED] {
        let setup = Setup::new();
        setup.archive();
        setup.set(&setup.archive_record(), "state", "retired".into());

        let (exit, document) = setup.run(args);

        assert_eq!(exit, 1, "{document}");
        let steps = next(&document);
        assert_eq!(lines(&steps), ["mxv archive --workspace triage"]);
        assert_eq!(document["data"][0]["repair"], steps[0].line);
        setup.takes(&steps[0]);
        setup.whole(ARCHIVED);
        assert_eq!(lines(&setup.next(ARCHIVED)), ["mxv restore <NAME>"]);
    }
}

#[test]
fn the_text_prints_each_step_as_the_json_holds_it() {
    let setup = Setup::new();
    setup.archive();
    setup.set(&setup.archive_record(), "state", "retired".into());
    let steps = setup.next(LIST);
    let (_, text) = setup.run_text(LIST);
    let expected = format!("Next: {}\n  {}\n", steps[0].text, steps[0].line);
    assert!(text.contains(&expected), "{text}");
}

#[test]
fn an_archive_that_deleted_its_checkout_is_finished_by_the_step_of_the_list_and_of_the_status() {
    for args in [LIST, STATUS] {
        let setup = Setup::new();
        setup.stop_archive("retiring");
        let steps = setup.next(args);
        assert_eq!(lines(&steps), ["mxv archive --workspace triage"]);
        setup.takes(&steps[0]);
        setup.whole(LIST);
        assert!(!setup.workspace().exists());
    }
}

#[test]
fn a_workspace_that_mxv_new_did_not_finish_is_removed_by_the_step() {
    for args in [LIST, STATUS] {
        let setup = Setup::new();
        setup.set(&setup.record(), "state", "creating".into());
        let steps = setup.next(args);
        assert_eq!(lines(&steps), ["mxv remove triage"], "{args:?}");
        // The step names the workspace for a caller who stands in it too.
        assert_eq!(next(&setup.inside(&["status"])), setup.next(STATUS));
        setup.takes(&steps[0]);
        assert!(!setup.workspace().exists());
        setup.whole(LIST);
    }
}

#[test]
fn a_workspace_without_its_checkouts_is_removed_by_a_person_who_saw_the_dry_run() {
    for args in [LIST, STATUS] {
        for kind in [Kind::Clone, Kind::Worktree] {
            let setup = Setup::of(kind);
            fs::remove_dir_all(setup.checkout()).unwrap();
            let steps = setup.next(args);
            assert_eq!(
                lines(&steps),
                ["mxv remove triage --dry-run", "person: mxv remove triage"],
                "{args:?}"
            );
            assert!(steps[1].text.contains("service data"), "{steps:?}");
            setup.takes(&steps[0]);
            assert!(setup.record().exists());
            setup.takes(&steps[1]);
            setup.whole(LIST);
        }
    }
}

#[test]
fn an_archive_that_deleted_no_checkout_is_carried_on_or_abandoned_by_a_person() {
    for args in [LIST, ARCHIVED, STATUS] {
        for abandon in [false, true] {
            let setup = Setup::new();
            setup.stop_archive_before_a_checkout();
            let steps = setup.next(args);
            assert_eq!(
                lines(&steps),
                [
                    "mxv archive --workspace triage",
                    "mxv repair triage --dry-run",
                    "person: mxv repair triage",
                ],
                "{args:?}"
            );
            if abandon {
                let looked = setup.takes(&steps[1]);
                assert_eq!(looked["data"]["state"], "would_abandon");
                setup.takes(&steps[2]);
                assert_eq!(read_json(&setup.record())["state"], "live");
            } else {
                setup.takes(&steps[0]);
                assert!(!setup.workspace().exists());
            }
            setup.whole(LIST);
            setup.whole(ARCHIVED);
        }
    }
}

#[test]
fn an_archive_whose_workspace_was_removed_is_moved_aside_by_the_step() {
    for args in [LIST, ARCHIVED] {
        let setup = Setup::new();
        setup.archive();
        setup.set(&setup.archive_record(), "state", "retiring".into());
        let steps = setup.next(args);
        assert_eq!(lines(&steps), ["mxv repair triage"], "{args:?}");
        let document = setup.takes(&steps[0]);
        assert_eq!(document["data"]["state"], "moved_aside");
        setup.whole(ARCHIVED);
    }
}

#[test]
fn an_archive_without_its_pins_is_moved_aside_or_finished_once_the_mirror_is_back() {
    for back in [true, false] {
        let setup = Setup::new();
        setup.archive();
        setup.set(&setup.archive_record(), "state", "retired".into());
        let mirror = setup.mirror();
        let away = setup.moved(&mirror);
        let steps = setup.next(LIST);
        assert_eq!(
            lines(&steps),
            ["mxv archive --workspace triage", "mxv repair triage"]
        );
        let put = format!("put \"{}\" back", mirror.display());
        assert!(steps[0].text.contains(&put), "{steps:?}");
        if back {
            fs::rename(&away, &mirror).unwrap();
            setup.takes(&steps[0]);
            assert_eq!(read_json(&setup.archive_record())["state"], "archived");
        } else {
            let document = setup.takes(&steps[1]);
            assert_eq!(document["data"]["state"], "moved_aside");
        }
        setup.whole(ARCHIVED);
    }

    let setup = Setup::new();
    setup.archive();
    setup.set(&setup.archive_record(), "state", "retired".into());
    setup.delete_pin();
    let steps = setup.next(LIST);
    assert_eq!(lines(&steps), ["mxv repair triage"]);
    let document = setup.takes(&steps[0]);
    assert_eq!(document["data"]["state"], "moved_aside");
    setup.whole(ARCHIVED);
}

#[test]
fn an_older_archive_beside_a_newer_workspace_is_finished_or_moved_aside_by_the_step() {
    for (state, done) in [("retired", "finished"), ("retiring", "moved_aside")] {
        let setup = Setup::new();
        setup.archive();
        setup.set(&setup.archive_record(), "state", state.into());
        setup.done(&["new", "triage", "--repo", "app"]);
        let steps = setup.next(ARCHIVED);
        assert_eq!(lines(&steps), ["mxv repair triage"], "{state}");
        let document = setup.takes(&steps[0]);
        assert_eq!(document["data"]["state"], done);
        setup.whole(ARCHIVED);
        // The status reads the newer workspace, which is whole.
        assert_eq!(setup.next(STATUS), []);
    }
}

#[test]
fn a_stopped_rename_has_one_step_for_its_two_rows() {
    let setup = Setup::new();
    setup.archive();
    setup.set(&setup.archive_record(), "state", "retired".into());
    let mut record = read_json(&setup.archive_record());
    let days = i64::try_from(record["time"].as_u64().unwrap() / 86_400).unwrap();
    let (year, month, day) = multiverse::phase::calendar::civil_from_days(days);
    let dated = format!("triage-{year:04}-{month:02}-{day:02}");
    let path = setup.workspace().with_file_name(&dated);
    record["name"] = dated.clone().into();
    record["path"] = path.display().to_string().into();
    record["checkouts"][0]["path"] = path.join("app").display().to_string().into();
    let file = setup.archives().join(&dated).join("archive.json");
    write(&file, &serde_json::to_string_pretty(&record).unwrap());

    let (_, document) = setup.run(ARCHIVED);

    assert_eq!(document["total"], 2, "{document}");
    let steps = next(&document);
    assert_eq!(lines(&steps), ["mxv repair triage"]);
    let document = setup.takes(&steps[0]);
    assert_eq!(document["data"]["archive"], dated.as_str());
    // The text of the repair names the command that brings the archive back.
    setup.takes_line(&format!("mxv restore {dated}"));
    assert!(path.join("app").is_dir());
}

#[test]
fn the_archive_of_a_finished_restore_is_deleted_by_a_person_who_saw_the_dry_run() {
    for args in [LIST, ARCHIVED, STATUS] {
        let setup = Setup::new();
        setup.archive();
        let saved = fs::read_to_string(setup.archive_record()).unwrap();
        setup.done(&["restore", "triage", "--yes"]);
        write(&setup.archive_record(), &saved);
        setup.pin_back();
        let steps = setup.next(args);
        assert_eq!(
            lines(&steps),
            ["mxv repair triage --dry-run", "person: mxv repair triage"],
            "{args:?}"
        );
        assert!(steps[1].text.contains("deletes the archive"), "{steps:?}");
        setup.takes(&steps[0]);
        assert!(setup.archive_record().exists());
        setup.takes(&steps[1]);
        assert!(!setup.archive_record().exists());
        assert!(setup.checkout().is_dir());
    }
}

#[test]
fn what_a_stopped_restore_made_is_deleted_by_a_person_who_saw_the_dry_run() {
    for args in [LIST, ARCHIVED] {
        let setup = Setup::new();
        setup.archive();
        let mark = json!({"directory": true, "branches": []});
        setup.set(&setup.archive_record(), "restoring", mark);
        fs::create_dir_all(setup.workspace()).unwrap();
        let steps = setup.next(args);
        assert_eq!(
            lines(&steps),
            ["mxv repair triage --dry-run", "person: mxv repair triage"],
            "{args:?}"
        );
        assert!(steps[1].text.contains("files that you changed"));
        setup.takes(&steps[0]);
        assert!(setup.workspace().exists());

        // An archive of the name has nothing to do, and says what a restore
        // then deletes first.
        let (_, text) = printed(&setup, &["archive", "-w", "triage", "--yes"]);
        assert_eq!(
            commands(&text),
            ["mxv restore triage --dry-run", "mxv restore triage"],
            "{text}"
        );
        assert!(text.contains("let a person run `mxv restore triage`"));

        setup.takes(&steps[1]);
        assert!(!setup.workspace().exists());
        setup.takes_line("mxv restore triage");
        assert!(setup.checkout().is_dir());
    }
}

#[test]
fn a_record_that_mxv_cannot_read_has_a_step_in_words() {
    let setup = Setup::new();
    write(&setup.record(), "{");
    let (_, document) = setup.run(LIST);
    let steps = next(&document);
    assert_eq!(lines(&steps), [""], "{steps:?}");
    let record = format!("move \"{}\" aside by hand", setup.record().display());
    assert!(steps[0].text.contains(&record), "{steps:?}");
    setup.moved(&setup.record());
    setup.whole(LIST);
}

/// Runs `mxv` with `args`, which finishes, and returns its exit code and what
/// it printed on both streams.
fn printed(setup: &Setup, args: &[&str]) -> (i32, String) {
    let output = setup.output(args);
    let text = [output.stdout, output.stderr].map(|text| String::from_utf8(text).unwrap());
    (output.status.code().unwrap(), text.concat())
}

#[test]
fn a_repair_that_moves_an_archive_aside_names_the_deletion_as_a_persons() {
    let setup = Setup::new();
    setup.archive();
    setup.set(&setup.archive_record(), "state", "retiring".into());

    let (exit, text) = printed(&setup, &["repair", "triage", "--yes"]);

    assert_eq!(exit, 0, "{text}");
    let look = "mxv repair --orphans --delete-aside --dry-run";
    let delete = "mxv repair --orphans --delete-aside";
    assert_eq!(commands(&text), [look, delete], "{text}");
    assert!(text.contains(&format!(
        "let a person run `{delete}`, because the command deletes"
    )));
    let aside = || fs::read_dir(setup.archives()).unwrap().count();
    setup.takes_line(look);
    assert_eq!(aside(), 1);
    setup.person_takes(delete);
    assert_eq!(aside(), 0);
}

#[test]
fn a_repair_that_is_another_commands_names_that_command_as_the_list_does() {
    // An archive that another command finishes.
    let setup = Setup::new();
    setup.stop_archive("retired");
    let (exit, text) = printed(&setup, &["repair", "triage", "--yes"]);
    assert_eq!(exit, 0, "{text}");
    assert_eq!(
        commands(&text),
        ["mxv archive --workspace triage"],
        "{text}"
    );
    let (_, document) = setup.run(&["repair", "triage", "--yes"]);
    assert_eq!(document["data"]["repair"], "mxv archive --workspace triage");
    setup.takes_line("mxv archive --workspace triage");
    setup.whole(ARCHIVED);

    // A workspace that a removal deletes.
    let setup = Setup::new();
    fs::remove_dir_all(setup.checkout()).unwrap();
    let (exit, text) = printed(&setup, &["repair", "triage", "--yes"]);
    assert_eq!(exit, 0, "{text}");
    assert_eq!(
        commands(&text),
        ["mxv remove triage --dry-run", "mxv remove triage"],
        "{text}"
    );
    assert!(text.contains("let a person run `mxv remove triage`, because the command deletes"));
    setup.takes_line("mxv remove triage --dry-run");
    setup.person_takes("mxv remove triage");
    setup.whole(LIST);
}

#[test]
fn a_dry_run_of_a_removal_leaves_the_deletion_of_a_branch_to_a_person() {
    let setup = Setup::of(Kind::Worktree);
    let commit = setup.commit();
    write(&setup.checkout().join("notes.md"), "mine\n");

    let (exit, text) = printed(&setup, &["remove", "triage", "--force", "--dry-run"]);

    assert_eq!(exit, 0, "{text}");
    let remove = "mxv remove triage --force --delete-unmerged";
    assert_eq!(commands(&text), [remove], "{text}");
    assert!(text.contains(&format!("let a person run `{remove}`, because the command")));
    assert!(!text.contains("--yes"), "{text}");
    setup.person_takes(remove);
    assert!(!setup.workspace().exists());
    let held = git(&setup.source(), &["branch", "--contains", &commit]);
    assert_eq!(held, "", "the branch is gone");
}

#[test]
fn a_branch_that_a_removal_kept_is_shown_by_git_log_and_deleted_by_a_person() {
    let setup = Setup::of(Kind::Worktree);
    let commit = setup.commit();

    let (exit, text) = printed(&setup, &["remove", "triage", "--yes"]);

    assert_eq!(exit, 0, "{text}");
    let source = setup.source().display().to_string();
    let log = format!("git -C {source} log triage");
    let delete = format!("git -C {source} branch -D triage");
    assert_eq!(commands(&text), [log.clone(), delete.clone()], "{text}");
    assert!(text.contains(&format!("let a person run `{delete}`, because the command")));
    let run = |line: &str| {
        let words: Vec<&str> = line.split(' ').skip(3).collect();
        git(&setup.source(), &words)
    };
    assert!(run(&log).contains(&commit), "{commit}");
    run(&delete);
    assert_eq!(git(&setup.source(), &["branch", "--list", "triage"]), "");
}

#[test]
fn a_removal_names_the_repair_of_the_archive_that_it_leaves_as_the_list_does() {
    for (state, pinned, line) in [
        ("retiring", true, "mxv repair triage"),
        ("retired", true, "mxv archive --workspace triage"),
        ("retired", false, "mxv repair triage"),
    ] {
        let setup = Setup::new();
        setup.stop_archive(state);
        if !pinned {
            setup.delete_pin();
        }
        let (exit, document) = setup.run(&["remove", "triage", "--yes"]);
        assert_eq!(exit, 0, "{document}");
        let warned = document["data"]["warnings"].to_string();
        assert_eq!(commands(&warned), [line], "{state} {pinned}: {warned}");
        assert_eq!(lines(&setup.next(LIST)), [line]);
        setup.takes_line(line);
        setup.whole(ARCHIVED);
    }
}

#[test]
fn a_clean_names_the_look_and_the_persons_clean_for_a_path_that_only_a_repository_declares() {
    let setup = Setup::new();
    let checkout = setup.checkout();
    write(&checkout.join(".git/info/exclude"), "data/\n.env\n");
    write(&checkout.join("mxv.toml"), "disposable = [\"data/\"]\n");
    write(&checkout.join("data/pg.db"), "rows");

    let clean = &["clean", "triage", "--idle", "0s", "--yes"];
    let (exit, document) = setup.run(clean);

    assert_eq!(exit, 0, "{document}");
    let reason = document["data"][0]["reason"].as_str().unwrap();
    let look = "mxv clean triage --idle 0s --dry-run --long";
    let delete = "mxv clean triage --idle 0s";
    assert_eq!(commands(reason), [look, delete], "{reason}");
    assert!(reason.contains(&format!("let a person run `{delete}`, because the command")));
    let looked = setup.takes_line(look);
    assert!(
        looked["data"][0]["manifest_paths"]
            .to_string()
            .contains("data/"),
        "{looked}"
    );
    let words: Vec<&str> = look.split(' ').skip(1).collect();
    let (exit, text) = printed(&setup, &words);
    assert_eq!(exit, 0, "{text}");
    assert!(text.contains("data/"), "{text}");
    assert!(checkout.join("data/pg.db").exists());
    setup.person_takes(delete);
    assert!(!checkout.join("data").exists());
    assert!(checkout.is_dir());
}

#[test]
fn a_reclaim_names_the_look_and_the_persons_clean_for_a_path_that_only_a_repository_declares() {
    let setup = Setup::new();
    write(
        &setup.root().join("config/mxv/config.toml"),
        "clean_idle = \"0s\"\n",
    );
    let checkout = setup.checkout();
    write(&checkout.join(".git/info/exclude"), "data/\n");
    write(&checkout.join("mxv.toml"), "disposable = [\"data/\"]\n");
    write(&checkout.join("data/pg.db"), "rows");

    let (exit, document) = setup.run(&["reclaim", "--need", "disk=1K"]);

    assert_eq!(exit, 0, "{document}");
    let reason = document["data"][0]["reason"].as_str().unwrap();
    let look = "mxv clean triage --dry-run --long";
    let delete = "mxv clean triage";
    assert_eq!(commands(reason), [look, delete], "{reason}");
    assert!(reason.contains(&format!("let a person run `{delete}`, because the command")));
    let looked = setup.takes_line(look);
    assert!(
        looked["data"][0]["manifest_paths"]
            .to_string()
            .contains("data/"),
        "{looked}"
    );
    assert!(checkout.join("data/pg.db").exists());
    setup.person_takes(delete);
    assert!(!checkout.join("data").exists());
}

#[test]
fn a_clean_of_every_workspace_leaves_the_broken_records_to_the_steps_of_the_lists() {
    let setup = Setup::new();
    setup.done(&["new", "docs", "--repo", "app"]);
    fs::remove_dir_all(setup.checkout()).unwrap();

    let (exit, text) = printed(&setup, &["clean", "--all", "--yes"]);

    assert_eq!(exit, 0, "{text}");
    assert!(
        text.contains("\nmxv clean leaves 1 broken record to a person: \"triage\"."),
        "{text}"
    );
    assert_eq!(
        commands(&text),
        ["mxv list", "mxv list --archived"],
        "{text}"
    );
    assert_eq!(
        lines(&setup.next(LIST))[..2],
        ["mxv remove triage --dry-run", "person: mxv remove triage"]
    );
    assert!(setup.record().exists());
}

#[test]
fn a_dry_run_of_a_clean_names_the_archive_that_finishes_a_stopped_one() {
    let setup = Setup::new();
    setup.archive();
    setup.set(&setup.archive_record(), "state", "retired".into());
    let (exit, document) = setup.run(&["clean", "--all", "--dry-run"]);
    assert_eq!(exit, 0, "{document}");
    let reason = document["data"][0]["reason"].as_str().unwrap();
    assert_eq!(commands(reason), ["mxv archive --workspace triage"]);
    setup.takes_line("mxv archive --workspace triage");
    setup.whole(ARCHIVED);
}

#[test]
fn the_note_of_a_definition_keeps_what_the_caller_asked_for() {
    let setup = Setup::new();
    write(
        &setup.checkout().join("mxv.toml"),
        "[processes.web]\nargv = [\"true\"]\n[processes.api]\nargv = [\"true\"]\n",
    );
    git(
        &setup.checkout(),
        &["remote", "set-url", "origin", "https://github.com/acme/app"],
    );
    let repo = setup.checkout().display().to_string();
    let args = [
        "definition",
        "--repo",
        &repo,
        "--unit",
        "web",
        "--mode",
        "local",
    ];
    let (exit, text) = setup.run_text(&args);
    assert_eq!(exit, 0, "{text}");
    let json = format!("mxv definition --repo {repo} --unit web --mode local --json");
    let schema = "mxv schemas show mxv/definition/v1".to_owned();
    assert_eq!(commands(&text), [json.clone(), schema.clone()], "{text}");
    let document = setup.takes_line(&json);
    assert_eq!(document["data"]["selection"], json!(["web"]));
    assert_eq!(document["data"]["mode"], "local");
    setup.takes_line(&schema);
}
