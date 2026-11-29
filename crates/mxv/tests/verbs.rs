//! End-to-end tests of the command's spelling. Each test runs the built `mxv`
//! binary in an empty directory.

#![cfg(test)]

#[path = "support/git.rs"]
#[expect(
    dead_code,
    reason = "these tests take only the variables of each run from the helper, and make no repository"
)]
mod support;

use serde_json::Value;
use snapbox::cmd::Command;

/// Runs `mxv` with `args` and `--json` in an empty directory, and returns
/// the exit code and the JSON document that it printed.
fn run_json(args: &[&str]) -> (i32, Value) {
    let dir = tempfile::tempdir().unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_mxv"))
        .args(args)
        .arg("--json")
        .current_dir(dir.path())
        .env_clear()
        .envs(support::GIT_ENV.iter().copied())
        .env("XDG_STATE_HOME", dir.path())
        .output()
        .unwrap();
    let document = serde_json::from_slice(&output.stdout).unwrap();
    (output.status.code().unwrap(), document)
}

/// Runs `mxv` with `args` in an empty directory, and returns the exit code,
/// standard output and standard error.
fn run_raw(args: &[&str]) -> (i32, String, String) {
    let dir = tempfile::tempdir().unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_mxv"))
        .args(args)
        .current_dir(dir.path())
        .env_clear()
        .envs(support::GIT_ENV.iter().copied())
        .env("XDG_STATE_HOME", dir.path())
        .output()
        .unwrap();
    (
        output.status.code().unwrap(),
        String::from_utf8(output.stdout).unwrap(),
        String::from_utf8(output.stderr).unwrap(),
    )
}

#[test]
fn ls_prints_what_list_prints_and_a_note_that_names_list() {
    let (exit, listed, list_stderr) = run_raw(&["list", "--json"]);
    assert_eq!(exit, 0, "{list_stderr}");
    assert!(!list_stderr.contains("note:"), "{list_stderr}");
    for args in [&["ls", "--json"][..], &["--json", "ls"][..]] {
        let (exit, stdout, stderr) = run_raw(args);
        assert_eq!(exit, 0, "{args:?}: {stderr}");
        assert_eq!(stdout, listed, "{args:?}");
        assert_eq!(stderr, "note: mxv ls runs mxv list\n", "{args:?}");
    }
    let (_, commands) = run_json(&["commands", "list"]);
    let commands = commands.to_string();
    assert!(commands.contains("\"mxv list\""));
    assert!(!commands.contains("\"mxv ls\""));
}

#[test]
fn rm_is_a_hidden_alias_of_remove() {
    let (exit, document) = run_json(&["rm", "reading-list", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(document["data"]["state"], "unchanged", "{document}");
    let (_, commands) = run_json(&["commands", "list"]);
    let listed = commands.to_string();
    assert!(listed.contains("\"mxv remove\""));
    assert!(!listed.contains("\"mxv rm\""));
}
