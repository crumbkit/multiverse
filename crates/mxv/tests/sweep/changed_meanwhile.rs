//! A workspace that changes between the check that finds it merged and its
//! archive stays, whichever command archives merged workspaces.

use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::process::Output;
use std::time::Duration;

use serde_json::Value;

use super::{Setup, commit, grants, row};
use crate::support::git;

/// The workspaces whose pull request merged. The one between them is not
/// merged, and its check ends last, so the first two are decided before it
/// and the others are listed after it.
const MERGED: [&str; 6] = [
    "a-commit", "b-file", "d-commit", "e-file", "f-same", "g-during",
];

/// The workspaces of [`MERGED`] that get a commit after their check, and
/// those that get a file.
const COMMITTED: [&str; 2] = ["a-commit", "d-commit"];
const EDITED: [&str; 2] = ["b-file", "e-file"];

/// The workspace of [`MERGED`] that gets a commit from its own `gh`, so while
/// its check runs.
const DURING: &str = "g-during";

/// Writes the file at `path`.
fn write(path: &Path, text: &str) {
    #[expect(
        clippy::disallowed_methods,
        reason = "the test writes files that a person or another program would"
    )]
    fs::write(path, text).unwrap();
}

/// Makes the workspaces of [`MERGED`] and `c-slow`, whose `gh` waits until
/// the directory `gh` holds `release`. `gh` writes a file with the name of
/// each branch that it is asked about.
fn setup() -> Setup {
    let setup = Setup::new();
    waiting_gh(&setup);
    for name in MERGED {
        setup.workspace(name, false, &[]);
    }
    setup.workspace("c-slow", false, &[]);
    setup
}

/// Puts a `gh` on the `PATH` that answers for `c-slow` only once the directory
/// `gh` holds `release`, and that finds every other branch merged.
fn waiting_gh(setup: &Setup) {
    let asked = setup.root().join("gh");
    fs::create_dir_all(&asked).unwrap();
    fs::create_dir_all(setup.root().join("bin")).unwrap();
    let program = setup.root().join("bin/gh");
    let asked = asked.display();
    write(
        &program,
        &format!(
            r#"#!/bin/sh
head=$(git rev-parse HEAD)
if [ "$4" = g-during ]; then git commit --quiet --allow-empty -m During; fi
: > "{asked}/$4"
if [ "$4" = c-slow ]; then
  while [ ! -e "{asked}/release" ]; do sleep 0.05; done
  echo '[]'
else
  echo "[{{\"headRefOid\":\"$head\"}}]"
fi
"#
        ),
    );
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
}

/// Runs `mxv` with `args`, and changes the workspaces of [`COMMITTED`] and
/// [`EDITED`] once `gh` was asked about every merged one, while the check of
/// `c-slow` still runs.
fn run(setup: &Setup, args: &[&str]) -> Output {
    run_while(setup, args, &MERGED, || {
        for name in COMMITTED {
            commit(&setup.checkout(name), "late.md");
        }
        for name in EDITED {
            write(&setup.checkout(name).join("late.md"), "late");
        }
    })
}

/// Runs `mxv` with `args`, and calls `change` once `gh` was asked about each
/// of `merged`, while the check of `c-slow` still runs.
fn run_while(setup: &Setup, args: &[&str], merged: &[&str], change: impl FnOnce()) -> Output {
    let asked = setup.root().join("gh");
    std::thread::scope(|scope| {
        let running = scope.spawn(|| setup.command().args(args).output().unwrap());
        let every = || merged.iter().all(|name| asked.join(name).exists());
        while !every() && !running.is_finished() {
            #[expect(
                clippy::disallowed_methods,
                reason = "the test waits for the program that stands in for gh"
            )]
            std::thread::sleep(Duration::from_millis(20));
        }
        if every() {
            change();
        }
        write(&asked.join("release"), "");
        let output = running.join().unwrap();
        assert!(every(), "{}", String::from_utf8_lossy(&output.stderr));
        output
    })
}

/// Asserts that only `f-same` was archived, and that the late work of each
/// other workspace is still there.
fn assert_kept(setup: &Setup, more: &[&str]) {
    let mut expected = vec!["a-commit", "b-file", "c-slow", "d-commit", "e-file", DURING];
    expected.extend(more);
    let mut live = setup.live();
    live.sort();
    expected.sort_unstable();
    assert_eq!(live, expected);
    for name in COMMITTED {
        let head = git(&setup.checkout(name), &["show", "--name-only", "--format="]);
        assert_eq!(head.trim(), "late.md", "{name}");
    }
    for name in EDITED {
        assert!(setup.checkout(name).join("late.md").exists(), "{name}");
    }
    let archived = setup.json(&["list", "--archived"]);
    let names: Vec<&str> = (archived["data"].as_array().unwrap().iter())
        .filter_map(|row| row["name"].as_str())
        .collect();
    assert_eq!(names, ["f-same"], "{archived}");
}

/// Asserts that the rows of `output` say which workspaces stayed and why.
fn assert_rows(output: &Output) {
    let document: Value = serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|_| panic!("{}", String::from_utf8_lossy(&output.stderr)));
    let found = |name: &str| {
        let row = row(&document, name);
        let reason = row["reason"].as_str().unwrap_or_default().to_owned();
        (row["state"].as_str().unwrap().to_owned(), reason)
    };
    let kept = |change: &str| {
        let reason = format!(
            "it changed after mxv checked that it merged: the checkout \"app\" has {change}"
        );
        ("kept".to_owned(), reason)
    };
    for name in COMMITTED.into_iter().chain([DURING]) {
        assert_eq!(found(name), kept("another commit or branch checked out"));
    }
    for name in EDITED {
        assert_eq!(found(name), kept("uncommitted changes"));
    }
    assert_eq!(found("f-same").0, "archived", "{document}");
    assert_eq!(output.status.code(), Some(0), "{document}");
}

#[test]
fn a_sweep_keeps_each_workspace_that_changed_after_its_check() {
    let setup = setup();
    let output = run(&setup, &["sweep", "--yes", "--json"]);
    assert_rows(&output);
    assert_kept(&setup, &[]);
}

#[test]
fn a_clean_keeps_each_workspace_that_changed_after_its_check() {
    let setup = setup();
    let output = run(&setup, &["clean", "--all", "--yes", "--json", "--full"]);
    assert_rows(&output);
    assert_kept(&setup, &[]);
}

#[test]
fn the_sweep_of_mxv_new_keeps_each_workspace_that_changed_after_its_check() {
    let setup = setup();
    let output = run(&setup, &["new", "fresh", "--repo", "app"]);
    let printed = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "{printed}");
    assert_kept(&setup, &["fresh"]);
}

/// Makes the merged workspace `name`, whose committed manifest runs `script`
/// as the unit `web`, and starts the unit.
fn with_unit(setup: &Setup, name: &str, script: &str) {
    setup.workspace(name, false, &[]);
    let checkout = setup.checkout(name);
    write(
        &checkout.join("mxv.toml"),
        &format!(
            "[processes.web]\nargv = [\"sh\", \"-c\", \"{script}\"]\nready = {{ log = \"^ready$\" }}\n"
        ),
    );
    git(&checkout, &["add", "mxv.toml"]);
    git(&checkout, &["commit", "--quiet", "-m", "Manifest"]);
    grants::grant_all(&setup.root().join("state/mxv"));
    let (exit, stdout, stderr) = setup.text(&["up", "-w", name]);
    assert_eq!(exit, 0, "{stdout}{stderr}");
}

#[test]
fn a_unit_runs_on_when_the_change_came_first_and_is_named_when_it_made_the_change() {
    let setup = Setup::new();
    waiting_gh(&setup);
    with_unit(&setup, "a-early", "echo ready; exec sleep 600");
    with_unit(
        &setup,
        "b-stop",
        "trap 'echo late > late.md; exit 0' TERM; echo ready; while :; do sleep 0.05; done",
    );
    setup.workspace("c-slow", false, &[]);

    let output = run_while(
        &setup,
        &["sweep", "--yes", "--json"],
        &["a-early", "b-stop"],
        || write(&setup.checkout("a-early").join("late.md"), "late"),
    );
    let state = |name: &str| {
        let status = setup.json(&["status", "-w", name]);
        status["data"][0]["state"].as_str().map(str::to_owned)
    };
    let states = (state("a-early"), state("b-stop"));
    let _ = setup.text(&["down", "-w", "a-early"]);
    let _ = setup.text(&["down", "-w", "b-stop"]);

    let document: Value = serde_json::from_slice(&output.stdout).unwrap();
    let change =
        "it changed after mxv checked that it merged: the checkout \"app\" has uncommitted changes";
    assert_eq!(row(&document, "a-early")["reason"], change, "{document}");
    assert_eq!(states.0.as_deref(), Some("running"));
    assert_eq!(
        row(&document, "b-stop")["reason"],
        format!("{change}; mxv found this after it stopped the units web, which stay stopped"),
        "{document}"
    );
    assert_ne!(states.1.as_deref(), Some("running"));
    let mut live = setup.live();
    live.sort();
    assert_eq!(live, ["a-early", "b-stop", "c-slow"]);
}
