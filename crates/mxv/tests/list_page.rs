//! End-to-end tests of how many rows `mxv list` and `mxv status` print. The
//! text of `mxv list` stops at one screen and names the command that prints
//! the rest, and `mxv status` prints every unit of its workspace. Each test
//! runs the built binary with a state directory of its own.

#![cfg(test)]
#![expect(
    clippy::disallowed_methods,
    reason = "the tests write the records and the manifest that the code under test reads"
)]

#[path = "support/git.rs"]
mod support;

use std::fs;
use std::path::PathBuf;
use std::process::Output;

use serde_json::{Value, json};
use snapbox::cmd::Command;
use tempfile::TempDir;

use crate::support::{GIT_ENV, PATH, repository};

/// The number of workspaces, and of units, that each test starts from. It is
/// more than the 20 rows of the text and the 25 rows of `--json`.
const COUNT: usize = 30;

/// The line that `mxv list` prints on standard error when its text leaves
/// workspaces out.
const COUNT_LINE: &str = "20 of 30 workspaces; `mxv list --all` prints every one";

/// The name of the workspace that sorts last.
const LAST: &str = "workspace-30";

/// A temporary home directory, state directory and workspace root.
struct Setup {
    /// The temporary directory, which the test deletes when it drops.
    dir: TempDir,
}

impl Setup {
    fn new() -> Self {
        Self {
            dir: tempfile::tempdir().unwrap(),
        }
    }

    /// Returns a setup whose state directory holds the records of `COUNT`
    /// workspaces, `workspace-01` to `workspace-30`. Their directories do
    /// not exist, and neither does the directory that would hold them, so
    /// mxv lists each one without a problem.
    fn with_records() -> Self {
        let setup = Self::new();
        let records = setup.root().join("state/mxv/workspaces");
        fs::create_dir_all(&records).unwrap();
        for name in names("workspace") {
            let path = setup.workspace_path(&name);
            let record = json!({
                "version": 1,
                "name": name,
                "path": path,
                "checkouts": [{
                    "name": "app",
                    "backend": "git",
                    "source": setup.root().join("app"),
                    "path": path.join("app"),
                    "branch": name,
                    "base": "refs/remotes/origin/main",
                    "commit": "4b825dc642cb6eb9a060e54bf8d69288fbee4904",
                }],
            });
            fs::write(records.join(format!("{name}.json")), record.to_string()).unwrap();
        }
        setup
    }

    fn root(&self) -> PathBuf {
        self.dir.path().canonicalize().unwrap()
    }

    fn workspace_path(&self, name: &str) -> PathBuf {
        self.root().join("workspaces").join(name)
    }

    /// Runs `mxv` with `args`, and checks that it succeeds.
    fn mxv(&self, args: &[&str]) -> Output {
        let root = self.root();
        let output = Command::new(env!("CARGO_BIN_EXE_mxv"))
            .args(args)
            .current_dir(&root)
            .env_clear()
            .env("PATH", PATH)
            .envs(GIT_ENV.iter().copied())
            .env("HOME", &root)
            .env("XDG_CONFIG_HOME", root.join("config"))
            .env("XDG_STATE_HOME", root.join("state"))
            .env("MXV_ROOT", root.join("workspaces"))
            .output()
            .unwrap();
        assert!(output.status.success(), "{args:?}: {}", stderr(&output));
        output
    }

    /// Runs `mxv` with `args` and returns the JSON document it prints.
    fn json(&self, args: &[&str]) -> Value {
        serde_json::from_slice(&self.mxv(args).stdout).unwrap()
    }
}

/// Returns the names `<word>-01` to `<word>-30`.
fn names(word: &str) -> Vec<String> {
    (1..=COUNT)
        .map(|number| format!("{word}-{number:02}"))
        .collect()
}

fn stderr(output: &Output) -> String {
    String::from_utf8(output.stderr.clone()).unwrap()
}

/// Returns the first word of each line on standard output that starts with
/// `word`, which is the name in each row of a table.
fn first_words(output: &Output, word: &str) -> Vec<String> {
    String::from_utf8(output.stdout.clone())
        .unwrap()
        .lines()
        .filter_map(|line| line.split_whitespace().next())
        .filter(|first| first.starts_with(word))
        .map(str::to_owned)
        .collect()
}

/// Returns the name in each row of the JSON document `document`.
fn json_names(document: &Value) -> Vec<&str> {
    let rows = document["data"].as_array().unwrap();
    rows.iter()
        .map(|row| row["name"].as_str().unwrap())
        .collect()
}

#[test]
fn the_text_of_list_prints_20_workspaces_and_a_line_that_names_the_command_for_the_rest() {
    let setup = Setup::with_records();
    let output = setup.mxv(&["list"]);
    assert_eq!(
        first_words(&output, "workspace-"),
        names("workspace")[..20],
        "the text holds the first 20 workspaces by name"
    );
    assert_eq!(stderr(&output).lines().next(), Some(COUNT_LINE));
}

#[test]
fn list_with_all_prints_every_workspace_and_no_count_line() {
    let setup = Setup::with_records();
    let output = setup.mxv(&["list", "--all"]);
    assert_eq!(first_words(&output, "workspace-"), names("workspace"));
    assert!(
        !stderr(&output).contains("of 30 workspaces"),
        "{}",
        stderr(&output)
    );
}

#[test]
fn the_json_of_list_holds_25_workspaces_the_total_and_that_it_leaves_some_out() {
    let setup = Setup::with_records();
    let document = setup.json(&["list", "--json"]);
    assert_eq!(json_names(&document), names("workspace")[..25]);
    assert_eq!(document["total"], COUNT);
    assert_eq!(document["truncated"], true);
}

#[test]
fn a_workspace_that_the_text_of_list_leaves_out_is_found_with_all_and_by_cd() {
    let setup = Setup::with_records();
    let last = LAST.to_owned();
    assert!(!first_words(&setup.mxv(&["list"]), "workspace-").contains(&last));
    assert!(first_words(&setup.mxv(&["list", "--all"]), "workspace-").contains(&last));
    let output = setup.mxv(&["cd", LAST]);
    assert_eq!(
        String::from_utf8(output.stdout).unwrap().trim_end(),
        setup.workspace_path(LAST).to_str().unwrap()
    );
}

#[test]
fn status_prints_every_unit_of_a_workspace_that_has_30_of_them() {
    let setup = Setup::new();
    repository(&setup.root());
    setup.mxv(&["new", "triage", "--repo", "app"]);
    let manifest: String = names("unit")
        .iter()
        .map(|unit| format!("[processes.{unit}]\nargv = [\"sleep\", \"60\"]\n"))
        .collect();
    let checkout = setup.workspace_path("triage").join("app");
    fs::write(checkout.join("mxv.toml"), manifest).unwrap();

    let text = setup.mxv(&["status", "-w", "triage"]);
    assert_eq!(first_words(&text, "unit-"), names("unit"));
    let document = setup.json(&["status", "-w", "triage", "--json"]);
    assert_eq!(json_names(&document), names("unit"));
    assert_eq!(document["truncated"], false);
}
