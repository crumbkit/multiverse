//! End-to-end tests of the next steps and commands in the results of
//! `mxv list`, `status`, `sweep`, `repair`, `remove`, `clean` and
//! `definition`, for the states in which a result has one. Each test provokes
//! the state, takes the command from the result, runs it from outside the
//! workspace as it prints, and goes on until it has done its work.

#![expect(
    clippy::disallowed_methods,
    reason = "the tests write, move and delete the files that a person would"
)]

use std::fs;
use std::path::Path;

use serde_json::{Value, json};

use crate::driver::{Setup, read_json, write};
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

    /// Writes `value` at `key` of the record at `path`.
    fn set(&self, path: &Path, key: &str, value: Value) {
        let mut record = read_json(path);
        record[key] = value;
        write(path, &serde_json::to_string_pretty(&record).unwrap());
    }
}

#[test]
fn an_empty_list_gives_the_command_that_makes_a_workspace() {
    let setup = Setup::new();
    setup.done(&["remove", "triage", "--yes"]);

    let steps = setup.next(LIST);

    assert_eq!(lines(&steps), ["mxv new <NAME> --repo <PATH|ORIGIN>"]);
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
fn the_text_prints_each_step_as_the_json_holds_it() {
    let setup = Setup::new();
    setup.set(&setup.record(), "state", "creating".into());
    let steps = setup.next(LIST);
    let (_, text) = setup.run_text(LIST);
    let expected = format!("Next: {}\n  {}\n", steps[0].text, steps[0].line);
    assert!(text.contains(&expected), "{text}");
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
        let setup = Setup::new();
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
