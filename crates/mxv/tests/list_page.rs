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
use std::path::{Path, PathBuf};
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
        for name in names("workspace") {
            setup.record(&name, &name, &setup.workspace_path(&name), &json!({}));
        }
        setup
    }

    /// Writes the record of the workspace `name` at `path`, whose checkout is
    /// on `branch`, with the fields of `more`.
    fn record(&self, name: &str, branch: &str, path: &Path, more: &Value) {
        let mut record = json!({
            "version": 2,
            "name": name,
            "path": path,
            "kind": "clone",
            "checkouts": [{
                "name": "app",
                "backend": "git",
                "source": self.root().join("app"),
                "path": path.join("app"),
                "branch": branch,
                "base": "refs/remotes/origin/main",
                "commit": "4b825dc642cb6eb9a060e54bf8d69288fbee4904",
                "mirror": self.root().join("mirrors/app.git"),
            }],
        });
        let fields = record.as_object_mut().unwrap();
        fields.extend(more.as_object().unwrap().clone());
        let records = self.root().join("state/mxv/workspaces");
        fs::create_dir_all(&records).unwrap();
        fs::write(records.join(format!("{name}.json")), record.to_string()).unwrap();
    }

    fn root(&self) -> PathBuf {
        self.dir.path().canonicalize().unwrap()
    }

    fn workspace_path(&self, name: &str) -> PathBuf {
        self.root().join("workspaces").join(name)
    }

    /// Runs `mxv` with `args`, and checks that it succeeds.
    fn mxv(&self, args: &[&str]) -> Output {
        let output = self.ran(args);
        assert!(output.status.success(), "{args:?}: {}", stderr(&output));
        output
    }

    /// Runs `mxv` with `args`.
    fn ran(&self, args: &[&str]) -> Output {
        let root = self.root();
        Command::new(env!("CARGO_BIN_EXE_mxv"))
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
            .unwrap()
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

fn stdout(output: &Output) -> String {
    String::from_utf8(output.stdout.clone()).unwrap()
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
fn the_text_of_list_names_the_shared_folder_once_and_leaves_out_a_branch_column_of_names() {
    let setup = Setup::new();
    for name in ["billing", "triage"] {
        let ports = json!({"ports": {"http": 22157}});
        setup.record(name, name, &setup.workspace_path(name), &ports);
    }

    let output = setup.mxv(&["list"]);

    let folder = setup.root().join("workspaces");
    assert_eq!(
        stdout(&output),
        format!(
            "Each workspace is at {}/<NAME>.\nNAME\nbilling\ntriage\n",
            folder.display()
        )
    );
    assert_eq!(
        stderr(&output),
        "Next: Show up to 100 workspaces by name in one call.\n  mxv show <NAME>...\n"
    );
}

#[test]
fn the_text_of_list_prints_the_path_of_a_workspace_that_is_elsewhere_and_every_branch() {
    let setup = Setup::new();
    let old = setup.root().join("old/billing");
    setup.record("billing", "billing", &old, &json!({}));
    for (name, branch) in [("checkout-flow", "fix-rounding"), ("triage", "triage")] {
        setup.record(name, branch, &setup.workspace_path(name), &json!({}));
    }

    let output = setup.mxv(&["list"]);

    assert_eq!(
        stdout(&output),
        format!(
            "Each workspace with no PATH below is at {}/<NAME>.\n\
             NAME           BRANCH        PATH\n\
             billing        billing       {}\n\
             checkout-flow  fix-rounding\n\
             triage         triage\n",
            setup.root().join("workspaces").display(),
            old.display()
        )
    );
}

#[test]
fn the_text_of_list_prints_a_problem_whole_and_only_its_step() {
    let setup = Setup::new();
    let creating = json!({"state": "creating"});
    setup.record("docs", "docs", &setup.workspace_path("docs"), &creating);
    let triage = setup.workspace_path("triage");
    setup.record("triage", "fix-rounding", &triage, &json!({}));

    let output = setup.ran(&["list"]);

    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        stdout(&output),
        format!(
            "Each workspace is at {}/<NAME>.\n\
             NAME    BRANCH        PROBLEM\n\
             docs    docs          mxv new did not finish it\n\
             triage  fix-rounding\n",
            setup.root().join("workspaces").display()
        )
    );
    assert_eq!(
        stderr(&output),
        "note: 1 of the workspaces reports a problem, so the command exits with 1.\n\
         Next: mxv new did not finish the workspace docs, and the command removes it.\n  \
         mxv remove docs\n"
    );
}

#[test]
fn a_record_that_mxv_cannot_read_has_an_unknown_path_in_the_text_of_list() {
    let setup = Setup::new();
    let triage = setup.workspace_path("triage");
    setup.record("triage", "triage", &triage, &json!({}));
    let records = setup.root().join("state/mxv/workspaces");
    fs::write(records.join("broken.json"), "{").unwrap();

    let text = stdout(&setup.ran(&["list"]));

    let mut lines = text.lines();
    assert_eq!(
        lines.next(),
        Some(
            format!(
                "Each workspace with no PATH below is at {}/<NAME>.",
                setup.root().join("workspaces").display()
            )
            .as_str()
        )
    );
    assert_eq!(lines.next(), Some("NAME    PATH     PROBLEM"));
    assert!(
        lines.next().unwrap().starts_with("broken  unknown  "),
        "{text}"
    );
    assert_eq!(lines.next(), Some("triage"));
}

#[test]
fn fields_long_and_json_of_list_hold_the_path_and_the_branch_and_no_sentence() {
    let setup = Setup::new();
    let path = setup.workspace_path("triage");
    let ports = json!({"ports": {"http": 22157}});
    setup.record("triage", "triage", &path, &ports);
    let shown = path.display();

    for args in [
        &["list", "--fields", "path"][..],
        &["list", "--fields=path"],
        &["--fields", "path", "list"],
    ] {
        assert_eq!(stdout(&setup.mxv(args)), format!("PATH\n{shown}\n"));
    }
    let fields = setup.mxv(&["list", "--fields", "name,branch"]);
    assert_eq!(stdout(&fields), "NAME    BRANCH\ntriage  triage\n");
    let long = stdout(&setup.mxv(&["list", "--long"]));
    assert!(long.starts_with("NAME    BRANCH  PATH "), "{long}");
    assert!(long.contains("PORTS"), "{long}");
    let document = setup.json(&["list", "--json"]);
    assert_eq!(document["data"][0]["path"], json!(path));
    assert_eq!(document["data"][0]["branch"], "triage");
    assert_eq!(document["data"][0]["ports"], json!({"http": 22157}));
    assert_eq!(document.get("summary"), None);
}

#[test]
fn a_table_of_list_prints_ports_as_names_and_numbers_and_no_ports_as_a_dash() {
    let setup = Setup::new();
    let ports = json!({"ports": {"api": 28190, "web": 25409}});
    setup.record("shop", "shop", &setup.workspace_path("shop"), &ports);
    let none = json!({"ports": {}});
    setup.record("bare", "bare", &setup.workspace_path("bare"), &none);

    let text = stdout(&setup.mxv(&["list", "--fields", "name,ports"]));
    let mut rows: Vec<&str> = text.lines().skip(1).collect();
    rows.sort_unstable();
    assert_eq!(rows, ["bare  -", "shop  api=28190, web=25409"], "{text}");
}

/// Returns a setup with `total` workspaces, `workspace-01` onwards. The
/// workspace whose number is `elsewhere` has its directory in `old`, and the
/// one whose number is `other_branch` has a branch that is not its name. The
/// others are in the workspace root, on the branch of their name.
fn page_of(total: usize, elsewhere: usize, other_branch: usize) -> Setup {
    let setup = Setup::new();
    for number in 1..=total {
        let name = format!("workspace-{number:02}");
        let path = if number == elsewhere {
            setup.root().join("old").join(&name)
        } else {
            setup.workspace_path(&name)
        };
        let branch = if number == other_branch { "fix" } else { &name };
        setup.record(&name, branch, &path, &json!({}));
    }
    setup
}

/// Runs `mxv` with `args` on `setup`, and returns the sentence above the
/// table, with `ROOT` in place of the workspace root, and the columns of the
/// table's header.
fn sentence_and_columns(setup: &Setup, args: &[&str]) -> (String, Vec<String>) {
    let text = stdout(&setup.mxv(args));
    let mut lines = text.lines();
    let root = setup.root().join("workspaces");
    let sentence = lines
        .next()
        .unwrap()
        .replace(root.to_str().unwrap(), "ROOT");
    let header = lines.next().unwrap().split_whitespace();
    (sentence, header.map(str::to_owned).collect())
}

/// The sentence of a list that prints every workspace.
const EACH: &str = "Each workspace is at ROOT/<NAME>.";

/// The sentence of a list that leaves workspaces out.
const EACH_BELOW: &str = "Each workspace below is at ROOT/<NAME>.";

#[test]
fn the_sentence_of_list_speaks_of_the_workspaces_below_when_the_text_leaves_some_out() {
    for (total, args, expected) in [
        (20, &["list"][..], EACH),
        (21, &["list"], EACH_BELOW),
        (25, &["list"], EACH_BELOW),
        (26, &["list"], EACH_BELOW),
        (25, &["list", "--limit", "25"], EACH),
        (26, &["list", "--limit=25"], EACH_BELOW),
        (26, &["list", "--all"], EACH),
    ] {
        let setup = page_of(total, 0, 0);

        let (sentence, columns) = sentence_and_columns(&setup, args);

        assert_eq!(sentence, expected, "{total} {args:?}");
        assert_eq!(columns, ["NAME"], "{total} {args:?}");
    }
}

#[test]
fn a_workspace_that_the_text_of_list_leaves_out_decides_no_column() {
    for total in [21, 25, 26] {
        for left_out in 21..=total {
            let setup = page_of(total, left_out, left_out);

            let (sentence, columns) = sentence_and_columns(&setup, &["list"]);

            assert_eq!(sentence, EACH_BELOW, "{left_out} of {total}");
            assert_eq!(columns, ["NAME"], "{left_out} of {total}");
        }
    }
}

#[test]
fn the_last_workspace_that_the_text_of_list_prints_decides_its_columns() {
    let every = "Each workspace with no PATH below is at ROOT/<NAME>.";
    let some = "Each workspace below with no PATH is at ROOT/<NAME>.";
    for (total, last, args, expected) in [
        (20, 20, &["list"][..], every),
        (21, 20, &["list"], some),
        (25, 20, &["list"], some),
        (26, 20, &["list"], some),
        (25, 25, &["list", "--limit", "25"], every),
        (26, 25, &["list", "--limit=25"], some),
        (26, 26, &["list", "--all"], every),
    ] {
        let setup = page_of(total, last, last);

        let (sentence, columns) = sentence_and_columns(&setup, args);

        assert_eq!(sentence, expected, "{total} {args:?}");
        assert_eq!(columns, ["NAME", "BRANCH", "PATH"], "{total} {args:?}");
    }
}

#[test]
fn an_empty_list_prints_no_sentence_about_a_folder() {
    let output = Setup::new().mxv(&["list"]);
    assert!(!stdout(&output).contains("Each"), "{}", stdout(&output));
    assert!(stderr(&output).contains("no workspace exists yet"));
}

#[test]
fn the_text_of_new_prints_the_name_the_branch_and_the_whole_path() {
    let setup = Setup::new();
    repository(&setup.root());

    let output = setup.mxv(&["new", "triage", "--repo", "app"]);

    let path = setup.workspace_path("triage");
    let width = path.display().to_string();
    assert_eq!(
        stdout(&output),
        format!("NAME    BRANCH  PATH\ntriage  triage  {width}\n")
    );
    let long = stdout(&setup.mxv(&["new", "other", "--repo", "app", "--long"]));
    for column in ["ROOT", "ROOT_SOURCE", "MANIFEST"] {
        assert!(long.contains(column), "{long}");
    }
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
