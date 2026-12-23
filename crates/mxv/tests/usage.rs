//! End-to-end tests of the `mxv` command's usage log (KIT-8, KIT-USE-1 and
//! KIT-USE-2 of crumbkit's standard). Each test runs the built binary with a
//! state directory of its own and reads the lines the runs appended to
//! `mxv/usage.jsonl` there.

#![cfg(test)]
#![expect(
    clippy::disallowed_methods,
    reason = "the tests read the files and directories that they and the code under test write"
)]

#[path = "support/git.rs"]
#[expect(
    dead_code,
    reason = "these tests take only the variables of each run from the helper, and make no repository"
)]
mod support;

use std::fs;
use std::path::Path;
use std::process::Output;
use std::time::Duration;

use serde_json::Value;
use snapbox::cmd::Command;

/// Returns the command that runs `mxv` with `args` in `dir`, with a cleared
/// environment whose state directory is `state`, so the run keeps its usage
/// log there and nowhere else. The home directory and the workspace root
/// are in `dir` too, and standard input is empty, so no run reads or
/// changes the person's own workspaces or waits for an answer.
fn logged(dir: &Path, state: &Path, args: &[&str]) -> Command {
    Command::new(env!("CARGO_BIN_EXE_mxv"))
        .args(args)
        .current_dir(dir)
        .env_clear()
        .envs(support::GIT_ENV.iter().copied())
        .env("HOME", dir)
        .env("MXV_ROOT", dir.join("root"))
        .env("XDG_STATE_HOME", state)
        .stdin("")
        .timeout(Duration::from_secs(120))
}

/// Runs `mxv` with `args` in `dir`, keeping its usage log under `state`.
fn run_logged(dir: &Path, state: &Path, args: &[&str]) -> Output {
    logged(dir, state, args).output().unwrap()
}

/// Returns each line of the usage log under `state`, parsed.
fn log_lines(state: &Path) -> Vec<Value> {
    let text = fs::read_to_string(state.join("mxv").join("usage.jsonl")).unwrap();
    text.lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

#[test]
fn one_run_leaves_exactly_one_line_in_mxvs_usage_log() {
    let scratch = tempfile::tempdir().unwrap();
    let state = scratch.path().join("state");
    let output = run_logged(scratch.path(), &state, &["commands", "list"]);
    assert!(output.status.success(), "{output:?}");
    let lines = log_lines(&state);
    let [line] = lines.as_slice() else {
        panic!("one run writes one line: {lines:?}");
    };
    assert_eq!(line["command"], "commands list", "{line:#}");
    assert_eq!(line["exit"], 0, "{line:#}");
}

/// The variables that each run of the planted test is given, each holding
/// `PLANTED`. Two fields of a line copy an environment value on purpose,
/// and these plants are values those fields refuse: `program` holds
/// MXV_PROGRAM only when it is a valid program name (1 to 32 lower-case
/// letters, digits, `-` and `_`), so the upper-case `PLANTED` is refused,
/// and `trace` and `parent` hold the trace id and parent span id of a valid
/// TRACEPARENT, so the malformed one here is refused.
const PLANTED_VARIABLES: [(&str, &str); 4] = [
    ("PLANTED_UNRELATED", "PLANTED"),
    ("TRACESTATE", "vendor=PLANTED"),
    ("MXV_PROGRAM", "PLANTED"),
    ("TRACEPARENT", "00-PLANTED-PLANTED-01"),
];

/// The command lines that no walk of mxv's command tree yields: the words
/// after `mxv run` and `mxv exec`, an unknown subcommand under `self` and
/// `proxy`, an unknown verb and an unknown flag name.
const PLANTED_EXTRA: [&[&str]; 7] = [
    &[
        "run",
        "-w",
        "PLANTED-workspace",
        "PLANTED-task",
        "PLANTED-word",
        "--PLANTED-flag",
    ],
    &[
        "exec",
        "-w",
        "PLANTED-workspace",
        "--",
        "PLANTED-command",
        "PLANTED-argument",
    ],
    &["self", "PLANTED-subcommand"],
    &["proxy", "PLANTED-subcommand"],
    &["PLANTED-verb"],
    &["list", "--PLANTED-flag"],
    &["list", "--PLANTED-flag=PLANTED"],
];

/// Appends to `runs` the planted command lines of `command`, whose path
/// below `mxv` is `path`: for a leaf, one run with each positional word
/// planted, and one more for each flag that takes a value, as
/// `--flag=PLANTED` beside the planted words. A positional that comes after
/// `--`, such as the command of `mxv exec`, follows a `--`.
fn planted_runs_of(command: &clap::Command, path: &[String], runs: &mut Vec<Vec<String>>) {
    let subcommands: Vec<&clap::Command> = command
        .get_subcommands()
        .filter(|subcommand| subcommand.get_name() != "help")
        .collect();
    if !subcommands.is_empty() {
        for subcommand in subcommands {
            let mut below = path.to_vec();
            below.push(subcommand.get_name().to_owned());
            planted_runs_of(subcommand, &below, runs);
        }
        return;
    }
    let mut words: Vec<String> = Vec::new();
    let mut after: Vec<String> = Vec::new();
    for arg in command.get_positionals() {
        let word = format!("PLANTED-{}", arg.get_id());
        if arg.is_last_set() {
            after.push(word);
        } else {
            words.push(word);
        }
    }
    let line = |flag: Option<String>| {
        let mut line = path.to_vec();
        line.extend(flag);
        line.extend(words.iter().cloned());
        if !after.is_empty() {
            line.push("--".to_owned());
            line.extend(after.iter().cloned());
        }
        line
    };
    runs.push(line(None));
    for arg in command.get_arguments() {
        if arg.is_positional() || !arg.get_action().takes_values() {
            continue;
        }
        if let Some(long) = arg.get_long() {
            runs.push(line(Some(format!("--{long}=PLANTED"))));
        }
    }
}

/// Returns every planted command line: those of each leaf of mxv's command
/// tree, so a new command or flag is planted without a change here, and
/// [`PLANTED_EXTRA`].
fn planted_runs() -> Vec<Vec<String>> {
    let mut root = <mxv::Cli as clap::CommandFactory>::command();
    root.build();
    let mut runs = Vec::new();
    planted_runs_of(&root, &[], &mut runs);
    runs.extend(
        PLANTED_EXTRA
            .iter()
            .map(|line| line.iter().map(|word| (*word).to_owned()).collect()),
    );
    runs
}

#[test]
fn values_planted_in_every_argument_and_the_environment_never_reach_the_log() {
    let scratch = tempfile::tempdir().unwrap();
    let state = scratch.path().join("state");
    let planted = scratch.path().join("PLANTED-folder");
    fs::create_dir(&planted).unwrap();
    let runs = planted_runs();
    assert!(
        runs.iter()
            .any(|line| line.first().is_some_and(|word| word == "self")
                && line.iter().any(|word| word == "--log=PLANTED")),
        "the walk plants the flags of each leaf: {runs:?}"
    );
    for line in &runs {
        let args: Vec<&str> = line.iter().map(String::as_str).collect();
        // Each run starts in the planted folder, so the current directory
        // is a plant too.
        logged(&planted, &state, &args)
            .envs(PLANTED_VARIABLES)
            .output()
            .unwrap();
    }
    let text = fs::read_to_string(state.join("mxv").join("usage.jsonl")).unwrap();
    assert_eq!(
        text.lines().count(),
        runs.len(),
        "each run writes one line: {text}"
    );
    assert!(
        !text.contains("PLANTED"),
        "the log holds a value a run was given: {text}"
    );
}

#[test]
fn each_self_command_that_reads_the_log_exits_with_0() {
    let scratch = tempfile::tempdir().unwrap();
    let state = scratch.path().join("state");
    let output = run_logged(scratch.path(), &state, &["commands", "list"]);
    assert!(output.status.success(), "{output:?}");
    for command in [
        &["self", "usage"][..],
        &["self", "figures", "list"],
        &["self", "runs", "list"],
        &["self", "runs", "export"],
    ] {
        let mut args = command.to_vec();
        args.extend(["--json", "--no-input"]);
        let output = run_logged(scratch.path(), &state, &args);
        assert!(
            output.status.success(),
            "mxv {}: {output:?}",
            args.join(" ")
        );
    }
}

#[test]
fn self_runs_export_prints_each_line_of_the_log() {
    let scratch = tempfile::tempdir().unwrap();
    let state = scratch.path().join("state");
    run_logged(scratch.path(), &state, &["commands", "list"]);
    run_logged(scratch.path(), &state, &["archive"]);
    let output = run_logged(
        scratch.path(),
        &state,
        &["self", "runs", "export", "--json"],
    );
    assert!(output.status.success(), "{output:?}");
    let commands: Vec<String> = String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .filter_map(|line| {
            line["data"]["record"]["command"]
                .as_str()
                .map(str::to_owned)
        })
        .collect();
    assert_eq!(commands, ["commands list", "archive"]);
}

#[test]
fn mxv_usage_log_off_creates_no_directory() {
    let scratch = tempfile::tempdir().unwrap();
    let state = scratch.path().join("state");
    let output = logged(scratch.path(), &state, &["commands", "list"])
        .env("MXV_USAGE_LOG", "off")
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert!(
        !state.exists(),
        "MXV_USAGE_LOG=off leaves the state directory alone"
    );
}

#[test]
fn crumbkit_usage_log_off_no_longer_turns_mxvs_log_off() {
    let scratch = tempfile::tempdir().unwrap();
    let state = scratch.path().join("state");
    let output = logged(scratch.path(), &state, &["commands", "list"])
        .env("CRUMBKIT_USAGE_LOG", "off")
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(log_lines(&state).len(), 1, "mxv reads only MXV_USAGE_LOG");
}

#[test]
fn self_usage_help_names_the_log_file_and_mxvs_own_variable() {
    let scratch = tempfile::tempdir().unwrap();
    let state = scratch.path().join("state");
    let output = run_logged(scratch.path(), &state, &["self", "usage", "--help"]);
    assert!(output.status.success(), "{output:?}");
    let help = String::from_utf8(output.stdout).unwrap();
    assert!(help.contains("mxv/usage.jsonl"), "{help}");
    assert!(help.contains("MXV_USAGE_LOG=off"), "{help}");
    assert!(!help.contains("crumbkit"), "{help}");
}

#[test]
fn a_run_whose_command_line_mxv_refuses_still_leaves_its_line() {
    let scratch = tempfile::tempdir().unwrap();
    let state = scratch.path().join("state");
    let output = run_logged(scratch.path(), &state, &["no-such-command"]);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    let lines = log_lines(&state);
    let [line] = lines.as_slice() else {
        panic!("the log starts before parsing: {lines:?}");
    };
    assert_eq!(line["exit"], 2, "{line:#}");
}

#[test]
fn each_run_appends_one_line_that_names_its_command_and_exit_code() {
    let state = tempfile::tempdir().unwrap();
    for args in [&["commands", "list"][..], &["archive"][..]] {
        Command::new(env!("CARGO_BIN_EXE_mxv"))
            .args(args)
            .current_dir(state.path())
            .env_clear()
            .envs(support::GIT_ENV.iter().copied())
            .env("XDG_STATE_HOME", state.path())
            .output()
            .unwrap();
    }
    let log = fs::read_to_string(state.path().join("mxv").join("usage.jsonl")).unwrap();
    let commands: Vec<(String, u64)> = log
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .map(|line| {
            (
                line["command"].as_str().unwrap().to_owned(),
                line["exit"].as_u64().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        commands,
        [("commands list".to_owned(), 0), ("archive".to_owned(), 1)]
    );
}

#[test]
fn self_runs_list_prints_each_run_in_the_usage_log_grouped_by_session() {
    let state = tempfile::tempdir().unwrap();
    let mxv = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_mxv"))
            .args(args)
            .current_dir(state.path())
            .env_clear()
            .envs(support::GIT_ENV.iter().copied())
            .env("XDG_STATE_HOME", state.path())
            .output()
            .unwrap()
    };
    mxv(&["commands", "list"]);
    mxv(&["archive"]);

    let output = mxv(&["self", "runs", "list", "--json"]);

    assert!(output.status.success(), "{output:?}");
    let document: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(document["schema"], "mxv/self-runs-list/v1");
    let runs: Vec<(u64, String, u64)> = document["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|run| {
            (
                run["session"].as_u64().unwrap(),
                run["command"].as_str().unwrap().to_owned(),
                run["exit"].as_u64().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        runs,
        [
            (1, "commands list".to_owned(), 0),
            (1, "archive".to_owned(), 1)
        ]
    );
}
