//! End-to-end tests of `mxv completion print` and the completion request
//! that a shell makes. Each test runs the built binary with `HOME` and the
//! XDG directories set to a temporary directory of its own.

#![cfg(test)]

#[path = "support/git.rs"]
#[expect(
    dead_code,
    reason = "these tests take only the variables of each run from the helper, and make no repository"
)]
mod support;

use std::path::Path;

use snapbox::cmd::{Command, OutputAssert};
use tempfile::TempDir;

/// Runs the built `mxv` binary with `args`, a cleared environment, `HOME`
/// set to `home` and the XDG directories under it, and returns its output
/// for assertions. `extra` adds environment variables to the run.
fn mxv(home: &Path, args: &[&str], extra: &[(&str, &str)]) -> OutputAssert {
    let mut command = Command::new(env!("CARGO_BIN_EXE_mxv"))
        .args(args)
        .current_dir(home)
        .env_clear()
        .envs(support::GIT_ENV.iter().copied())
        .env("HOME", home)
        .env("XDG_STATE_HOME", home.join("state"))
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env("XDG_DATA_HOME", home.join("data"));
    for (name, value) in extra {
        command = command.env(name, value);
    }
    command.assert()
}

/// Returns the standard output of a run as text.
fn text(output: &OutputAssert) -> String {
    String::from_utf8(output.get_output().stdout.clone()).unwrap()
}

/// Returns an empty temporary home.
fn home() -> TempDir {
    tempfile::tempdir().unwrap()
}

#[test]
fn completion_print_writes_a_fish_registration_that_runs_mxv() {
    let home = home();

    let output = mxv(
        home.path(),
        &["completion", "print", "--shell", "fish"],
        &[],
    )
    .success();

    let script = text(&output);
    assert!(script.contains("COMPLETE=fish"), "{script}");
    assert!(script.contains("mxv"), "{script}");
    assert!(!home.path().join("config/fish").exists());
}

#[test]
fn the_complete_variable_makes_mxv_print_a_fish_registration() {
    let home = home();

    let output = mxv(home.path(), &[], &[("COMPLETE", "fish")]).success();

    let script = text(&output);
    assert!(script.contains("complete"), "{script}");
    assert!(script.contains("COMPLETE=fish"), "{script}");
}

#[test]
fn a_completion_request_writes_no_usage_line() {
    let home = home();

    mxv(home.path(), &[], &[("COMPLETE", "fish")]).success();

    assert!(!home.path().join("state").exists());
}
