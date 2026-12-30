use std::collections::BTreeMap;
use std::path::Path;

use clap::Parser as _;
use crumbkit::{Call, Failure as _, Recovery};
use multiverse::{Manifest, MiseListing, MiseTaskName, TaskHome, TaskName};

use super::ready::info_line;
use super::resolve::names;
use super::{Home, SharedTask, TaskFailure, TaskRef, resolve};
use crate::cli::{Cli, RunArgs, Verb};
use crate::failures::rendered;
use crate::run_failures::TaskCall;
use crate::run_failures::tests::call;

/// Parses `words` after `mxv` and returns the arguments of `run`.
fn parsed(words: &[&str]) -> RunArgs {
    let cli = Cli::try_parse_from(std::iter::once("mxv").chain(words.iter().copied())).unwrap();
    let Verb::Run(args) = cli.verb else {
        panic!("parsed {:?}", cli.verb);
    };
    args
}

/// Returns the home of `checkout` whose manifest is `manifest` and whose
/// mise lists `listed`.
fn home(checkout: Option<&str>, manifest: &str, listed: &[&str]) -> Home {
    let tasks: BTreeMap<_, _> = Manifest::parse(manifest, Path::new("/repo/mxv.toml"))
        .unwrap()
        .tasks;
    Home {
        tasks: TaskHome::new(checkout.map(str::to_owned), "/repo".into(), tasks),
        mise: MiseListing::Listed(
            listed
                .iter()
                .map(|name| MiseTaskName::new(name).unwrap())
                .collect(),
        ),
    }
}

const CHECK: &str = "[tasks.check]\nargv = [\"true\"]\n";

#[test]
fn run_keeps_flags_after_the_task_for_the_task() {
    let args = parsed(&["run", "-w", "triage", "test", "--json", "-x"]);
    assert_eq!(args.task().map(String::as_str), Some("test"));
    assert_eq!(args.task_words(), ["--json", "-x"]);
    assert_eq!(args.workspace.as_deref(), Some("triage"));
}

#[test]
fn a_double_dash_before_the_task_leaves_the_task_named() {
    let args = parsed(&["run", "--", "test", "--all"]);
    assert_eq!(args.task().map(String::as_str), Some("test"));
    assert_eq!(args.task_words(), ["--all"]);
}

#[test]
fn now_before_the_task_is_mxvs_and_after_it_is_the_tasks() {
    let before = parsed(&["run", "--now", "test"]);
    assert!(before.now);
    assert_eq!(before.task_words(), [""; 0]);

    let after = parsed(&["run", "test", "--now"]);
    assert!(!after.now);
    assert_eq!(after.task_words(), ["--now"]);
}

#[test]
fn run_takes_no_task_to_list_them() {
    assert_eq!(parsed(&["run"]).task(), None);
}

#[test]
fn a_declared_task_wins_over_a_mise_task_of_its_home_with_a_note() {
    let homes = [home(Some("app"), CHECK, &["check"])];
    let found = resolve("triage", &homes, "check", &call(&["check"])).unwrap();
    let TaskRef::Declared(name, _) = &found.reference else {
        panic!("{:?}", found.reference);
    };
    assert_eq!(name, &TaskName::new("check").unwrap());
    assert!(found.note.is_some());
}

#[test]
fn a_name_that_only_mise_lists_may_hold_a_colon() {
    let homes = [home(Some("app"), "", &["lint:fix"])];
    let found = resolve("triage", &homes, "lint:fix", &call(&["lint:fix"])).unwrap();
    assert_eq!(
        found.reference,
        TaskRef::Mise(MiseTaskName::new("lint:fix").unwrap())
    );
    assert_eq!(found.note, None);
}

#[test]
fn a_name_in_two_checkouts_is_refused_and_names_them() {
    let homes = [
        home(Some("api"), CHECK, &[]),
        home(Some("web"), "", &["check"]),
    ];
    let error = resolve("triage", &homes, "check", &call(&["check", "--fix"])).unwrap_err();
    assert!(matches!(
        error,
        TaskFailure::Ambiguous(SharedTask { checkouts, call, .. })
            if checkouts == ["api", "web"] && call.words == ["check", "--fix"]
    ));
}

#[test]
fn each_step_of_a_name_in_two_checkouts_keeps_the_flags_of_the_caller() {
    let homes = [home(Some("api"), CHECK, &[]), home(Some("web"), CHECK, &[])];
    let asked = TaskCall {
        no_services: true,
        now: true,
        ..call(&["check", "--fix"])
    };

    let error = resolve("triage", &homes, "check", &asked).unwrap_err();

    let run = |checkout| {
        Recovery::Run(
            Call::new(&["run"])
                .value("workspace", "triage")
                .value("repo", checkout)
                .flag("no_services")
                .flag("now")
                .value("words", "check")
                .value("words", "--fix"),
        )
    };
    assert_eq!(error.recovery(), run("api"));
    assert_eq!(error.alternatives(), [run("web")]);
}

#[test]
fn a_task_of_the_workspace_manifest_wins_over_those_of_the_checkouts() {
    let homes = [home(None, CHECK, &[]), home(Some("api"), CHECK, &[])];
    let found = resolve("triage", &homes, "check", &call(&["check"])).unwrap();
    assert_eq!(found.home.tasks.checkout, None);
}

#[test]
fn a_name_that_nothing_holds_is_unknown_and_lists_each_name_once() {
    let homes = [
        home(Some("api"), CHECK, &["lint"]),
        home(Some("web"), CHECK, &[]),
    ];
    assert_eq!(names(&homes), ["check", "lint"]);
    let error = resolve("triage", &homes, "other", &call(&["other"])).unwrap_err();
    assert!(matches!(
        error,
        TaskFailure::Unknown { names, .. } if names == ["check", "lint"]
    ));
}

#[test]
fn a_mise_name_is_not_found_when_mise_refused() {
    let mut refused = home(Some("api"), "", &[]);
    refused.mise = MiseListing::Refused {
        message: "no".to_owned(),
    };
    assert!(matches!(
        resolve("triage", &[refused], "lint", &call(&["lint"])).unwrap_err(),
        TaskFailure::Unknown { .. }
    ));
}

/// What each case of the test below gives. A name that several checkouts
/// hold offers one run for each of them, the first checkout's first.
const TASK_FAILURES: &str = r#"mxv::task::unknown exits 1
  recovery Run(Call { target: Command { path: ["run"], args: [Value { id: "workspace", value: "triage" }] }, slot: None, root: [] })
  field workspace = Text("triage")
  field task = Text("test")
  field names = List([Text("check"), Text("lint")])
mxv::task::ambiguous exits 1
  recovery Run(Call { target: Command { path: ["run"], args: [Value { id: "workspace", value: "triage" }, Value { id: "repo", value: "app" }, Value { id: "words", value: "test" }, Value { id: "words", value: "--dry-run" }] }, slot: None, root: [] })
  alternative Run(Call { target: Command { path: ["run"], args: [Value { id: "workspace", value: "triage" }, Value { id: "repo", value: "api" }, Value { id: "words", value: "test" }, Value { id: "words", value: "--dry-run" }] }, slot: None, root: [] })
  field workspace = Text("triage")
  field task = Text("test")
  field checkouts = List([Text("app"), Text("api")])
mxv::task::ambiguous exits 1
  recovery Run(Call { target: Command { path: ["run"], args: [Value { id: "workspace", value: "triage" }, Placeholder("repo"), Value { id: "words", value: "test" }, Value { id: "words", value: "--dry-run" }] }, slot: None, root: [] })
  field workspace = Text("triage")
  field task = Text("test")
  field checkouts = List([])
crumbkit::cli::usage exits 2
  recovery Hint("run the command without --json to read the task's output")
  field argument = Text("--json")
"#;

#[test]
fn each_task_failure_gives_its_code_exit_steps_and_fields() {
    let ambiguous = |checkouts: &[&str]| {
        TaskFailure::Ambiguous(SharedTask {
            workspace: "triage".to_owned(),
            task: "test".to_owned(),
            call: Box::new(call(&["test", "--dry-run"])),
            checkouts: checkouts.iter().map(|&folder| folder.to_owned()).collect(),
        })
    };
    let cases = [
        TaskFailure::Unknown {
            workspace: "triage".to_owned(),
            task: "test".to_owned(),
            names: vec!["check".to_owned(), "lint".to_owned()],
            mise_unasked: true,
        },
        ambiguous(&["app", "api"]),
        ambiguous(&[]),
        TaskFailure::JsonRefused,
    ];

    let text: String = cases.iter().map(|case| rendered(case)).collect();

    assert_eq!(text, TASK_FAILURES, "\n{text}");
}

#[test]
fn the_task_row_keeps_only_its_name_uncut() {
    assert_eq!(<super::TaskRow as crumbkit::Row>::UNCUT_COLUMNS, &["name"]);
}

#[test]
fn a_note_prints_a_name_with_a_line_feed_or_an_escape_sequence_on_one_info_line_escaped() {
    assert_eq!(
        info_line(
            "a\u{1b}[2Kb",
            "left AUTH_URL unset, because the workspace has no checkout of github.com/acme/a\nb\u{2028}c"
        ),
        "info: a\\u{1b}[2Kb: left AUTH_URL unset, because the workspace has no checkout of github.com/acme/a\\u{a}b\\u{2028}c"
    );
    let left_out = multiverse::ProcessNote::ProcessLeftOut {
        message: "left out; `mxv up a\u{1b}[2Kb` says why".to_owned(),
    };
    assert_eq!(
        info_line("a\u{1b}[2Kb", left_out.message()),
        "info: a\\u{1b}[2Kb: left out; `mxv up a\\u{1b}[2Kb` says why"
    );
}
