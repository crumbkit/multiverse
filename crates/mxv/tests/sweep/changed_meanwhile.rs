//! A workspace that changes between the check that finds it merged and its
//! archive stays, whichever command archives merged workspaces.

use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::process::Output;
use std::time::Duration;

use serde_json::Value;

use super::{Setup, commit, row};
use crate::support::git;

/// The workspaces whose pull request merged. The one between them is not
/// merged, and its check ends last, so the first two are decided before it
/// and the others are listed after it.
const MERGED: [&str; 5] = ["a-commit", "b-file", "d-commit", "e-file", "f-same"];

/// The workspaces of [`MERGED`] that get a commit after their check, and
/// those that get a file.
const COMMITTED: [&str; 2] = ["a-commit", "d-commit"];
const EDITED: [&str; 2] = ["b-file", "e-file"];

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
    let asked = setup.root().join("gh");
    fs::create_dir_all(&asked).unwrap();
    fs::create_dir_all(setup.root().join("bin")).unwrap();
    let program = setup.root().join("bin/gh");
    let asked = asked.display();
    write(
        &program,
        &format!(
            "#!/bin/sh\n: > \"{asked}/$4\"\nif [ \"$4\" = c-slow ]; then\n  while [ ! -e \"{asked}/release\" ]; do sleep 0.05; done\n  echo '[]'\nelse\n  echo \"[{{\\\"headRefOid\\\":\\\"$(git rev-parse HEAD)\\\"}}]\"\nfi\n"
        ),
    );
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
    for name in MERGED {
        setup.workspace(name, false, &[]);
    }
    setup.workspace("c-slow", false, &[]);
    setup
}

/// Runs `mxv` with `args`, and changes the workspaces of [`COMMITTED`] and
/// [`EDITED`] once `gh` was asked about every merged one, while the check of
/// `c-slow` still runs.
fn run(setup: &Setup, args: &[&str]) -> Output {
    let asked = setup.root().join("gh");
    std::thread::scope(|scope| {
        let running = scope.spawn(|| setup.command().args(args).output().unwrap());
        let every = || MERGED.iter().all(|name| asked.join(name).exists());
        while !every() && !running.is_finished() {
            #[expect(
                clippy::disallowed_methods,
                reason = "the test waits for the program that stands in for gh"
            )]
            std::thread::sleep(Duration::from_millis(20));
        }
        if every() {
            for name in COMMITTED {
                commit(&setup.checkout(name), "late.md");
            }
            for name in EDITED {
                write(&setup.checkout(name).join("late.md"), "late");
            }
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
    let mut expected = vec!["a-commit", "b-file", "c-slow", "d-commit", "e-file"];
    expected.extend(more);
    let mut live = setup.live();
    live.sort();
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
    for name in COMMITTED {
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
