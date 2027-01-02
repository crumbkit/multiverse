//! End-to-end developer user journey tests walking a workspace through the
//! complete `mxv` lifecycle in one continuous flow.

#![expect(
    clippy::disallowed_methods,
    reason = "the journey tests set up git repositories, fake helpers, and fixture files on disk"
)]

use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};

use serde_json::Value;
use snapbox::cmd::Command;
use tempfile::TempDir;

use crate::support::{GIT_ENV, PATH, git};
use crate::test_ports::PortBlock;

/// Writes `text` to `path`, creating parent directories as needed.
fn write(path: &Path, text: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, text).unwrap();
}

/// Writes an executable shell script `name` into `bin`.
fn program(bin: &Path, name: &str, script: &str) {
    let path = bin.join(name);
    write(&path, script);
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
}

/// Creates a bare origin `<name>-origin.git` and local clone `<name>` under
/// `root`, with initial files committed on `main`.
fn make_repo(root: &Path, name: &str, files: &[(&str, &str)]) -> PathBuf {
    let seed = root.join(format!("seed-{name}"));
    fs::create_dir_all(&seed).unwrap();
    git(&seed, &["init", "--quiet", "--initial-branch=main"]);
    for (rel, body) in files {
        write(&seed.join(rel), body);
    }
    git(&seed, &["add", "."]);
    git(&seed, &["commit", "--quiet", "-m", "Initial commit"]);
    git(
        root,
        &[
            "clone",
            "--quiet",
            "--bare",
            seed.to_str().unwrap(),
            &format!("{name}-origin.git"),
        ],
    );
    fs::remove_dir_all(&seed).unwrap();
    git(
        root,
        &["clone", "--quiet", &format!("{name}-origin.git"), name],
    );
    let clone = root.join(name);
    git(
        &clone,
        &[
            "remote",
            "set-url",
            "origin",
            &format!("../{name}-origin.git"),
        ],
    );
    git(&clone, &["config", "maintenance.auto", "false"]);
    clone
}

/// Isolated temporary environment for running a multi-repo user journey.
struct Journey {
    dir: TempDir,
    ports: PortBlock,
}

impl Journey {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let ports = PortBlock::claim();
        let journey = Self { dir, ports };
        let root = journey.root();
        let bin = root.join("bin");
        program(&bin, "gh", "#!/bin/sh\necho '[]'\n");
        let board_log = root.join("board.log");
        program(
            &bin,
            "board",
            &format!("#!/bin/sh\necho \"$@\" >> {}\n", board_log.display()),
        );
        write(
            &root.join("config/mxv/config.toml"),
            &journey.ports.config_line(),
        );
        journey
    }

    fn root(&self) -> PathBuf {
        self.dir.path().canonicalize().unwrap()
    }

    fn workspace(&self, name: &str) -> PathBuf {
        self.root().join("mxv").join(name)
    }

    fn command(&self, args: &[&str]) -> Command {
        let at = |name: &str| self.root().join(name).display().to_string();
        let path = format!("{}:{PATH}", self.root().join("bin").display());
        let mut command = Command::new(env!("CARGO_BIN_EXE_mxv"))
            .args(args)
            .current_dir(self.root())
            .env_clear()
            .env("PATH", path)
            .env("HOME", at("home"))
            .env("MXV_ROOT", at("mxv"))
            .env("XDG_CONFIG_HOME", at("config"))
            .env("XDG_STATE_HOME", at("state"))
            .env("XDG_DATA_HOME", at("data"))
            .env("XDG_CACHE_HOME", at("cache"));
        for (name, value) in GIT_ENV {
            command = command.env(name, value);
        }
        command
    }

    fn json(&self, args: &[&str]) -> (i32, Value) {
        let output = self
            .command(args)
            .args(["--json", "--full"])
            .output()
            .unwrap();
        let document = serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
            panic!(
                "{args:?} printed no JSON ({error}): stdout={} stderr={}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            )
        });
        (output.status.code().unwrap(), document)
    }

    fn output(&self, args: &[&str]) -> (i32, String, String) {
        let output = self.command(args).output().unwrap();
        (
            output.status.code().unwrap(),
            String::from_utf8_lossy(&output.stdout).into_owned(),
            String::from_utf8_lossy(&output.stderr).into_owned(),
        )
    }

    fn board_log(&self) -> String {
        fs::read_to_string(self.root().join("board.log")).unwrap_or_default()
    }
}

/// Ensures any started workspace units are stopped if an assertion fails.
struct Stops<'a> {
    journey: &'a Journey,
    names: Vec<&'static str>,
}

impl Drop for Stops<'_> {
    fn drop(&mut self) {
        for name in &self.names {
            let _ = self.journey.command(&["down", "-w", name]).output();
        }
    }
}

/// Looks up a row by `name == expected` in `document["data"]`.
fn row<'a>(document: &'a Value, expected: &str) -> &'a Value {
    document["data"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["name"] == expected)
        .unwrap_or_else(|| panic!("no row name={expected}: {document}"))
}

/// Exercises `up`, `status`, `logs`, `exec`, `run`, and `down` on `journey`.
fn exercise_processes_and_tasks(journey: &Journey) {
    let (exit, up_doc) = journey.json(&["up", "-w", "journey"]);
    assert_eq!(exit, 0, "{up_doc}");

    let (exit, status_doc) = journey.json(&["status", "-w", "journey"]);
    assert_eq!(exit, 0, "{status_doc}");
    let api = row(&status_doc, "app-api");
    assert_eq!(api["state"], "running", "{status_doc}");
    assert_eq!(api["ready"], true, "{status_doc}");
    let port = api["ports"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|item| item.as_str()?.strip_prefix("PORT="))
        .next()
        .unwrap_or_else(|| panic!("no PORT binding in {status_doc}"));

    let (exit, logs_out, logs_err) = journey.output(&["logs", "-w", "journey", "app-api"]);
    assert_eq!(exit, 0, "{logs_err}");
    assert!(logs_out.contains("ready"), "{logs_out}");

    let (exit, exec_out, exec_err) = journey.output(&[
        "exec",
        "-w",
        "journey",
        "app-api",
        "--",
        "sh",
        "-c",
        "printf '%s:%s' \"$GREETING\" \"$PORT\"",
    ]);
    assert_eq!(exit, 0, "{exec_err}");
    assert_eq!(exec_out, format!("hello:{port}"));

    let (exit, run_out, run_err) =
        journey.output(&["run", "-w", "journey", "--repo", "app", "hello"]);
    assert_eq!(exit, 0, "{run_err}");
    assert_eq!(run_out, "task-ok:journey\n");

    let (exit, down_doc) = journey.json(&["down", "-w", "journey"]);
    assert_eq!(exit, 0, "{down_doc}");
    let (exit, status_doc) = journey.json(&["status", "-w", "journey"]);
    assert_eq!(exit, 0, "{status_doc}");
    assert_ne!(row(&status_doc, "app-api")["state"], "running");
}

/// Exercises `archive` and `restore` preserving commits, tracked edits, and
/// untracked files while discarding gitignored build artifacts.
fn exercise_archive_and_restore(journey: &Journey, checkout: &Path) {
    write(&checkout.join("feature.txt"), "committed\n");
    git(checkout, &["add", "feature.txt"]);
    git(checkout, &["commit", "--quiet", "-m", "Feature"]);
    write(&checkout.join("tracked.txt"), "initial\nedited\n");
    write(&checkout.join("untracked.txt"), "scratch\n");
    write(&checkout.join("target/debug/bin"), "build output\n");

    let (exit, arch_doc) = journey.json(&["archive", "journey", "--yes"]);
    assert_eq!(exit, 0, "{arch_doc}");
    assert!(!journey.workspace("journey").exists());

    let (exit, archived) = journey.json(&["list", "--archived"]);
    assert_eq!(exit, 0, "{archived}");
    assert_eq!(archived["data"][0]["name"], "journey", "{archived}");

    let (exit, rest_doc) = journey.json(&["restore", "journey", "--yes"]);
    assert_eq!(exit, 0, "{rest_doc}");
    assert_eq!(
        fs::read_to_string(checkout.join("feature.txt")).unwrap(),
        "committed\n"
    );
    assert_eq!(
        fs::read_to_string(checkout.join("tracked.txt")).unwrap(),
        "initial\nedited\n"
    );
    assert_eq!(
        fs::read_to_string(checkout.join("untracked.txt")).unwrap(),
        "scratch\n"
    );
    assert!(!checkout.join("target/debug/bin").exists());
}

/// Exercises `clean disposable`, `clean orphans`, `clean all`, `remove`, and
/// `remove --archived`.
fn exercise_clean_and_remove(journey: &Journey, checkout: &Path) {
    write(&checkout.join("target/debug/bin"), "build output\n");
    let ghost = journey.root().join("state/mxv/runs/ghost");
    write(&ghost.join("notes"), "leftover\n");

    let (exit, disp_doc) =
        journey.json(&["clean", "disposable", "journey", "--idle", "0s", "--yes"]);
    assert_eq!(exit, 0, "{disp_doc}");
    assert_eq!(row(&disp_doc, "journey")["state"], "cleaned");
    assert!(!checkout.join("target").exists());
    assert!(ghost.exists());

    let (exit, orph_doc) = journey.json(&["clean", "orphans", "--yes"]);
    assert_eq!(exit, 0, "{orph_doc}");
    assert!(!ghost.exists());

    git(checkout, &["add", "tracked.txt", "untracked.txt"]);
    git(checkout, &["commit", "--quiet", "-m", "Finish"]);
    git(
        checkout,
        &["push", "--quiet", "origin", "HEAD", "HEAD:main"],
    );

    let (exit, doc) = journey.json(&["new", "second", "--repo", "app", "--no-sweep"]);
    assert_eq!(exit, 0, "{doc}");
    let second_target = journey.workspace("second").join("app/target/debug/bin");
    write(&second_target, "second build\n");
    let ghost2 = journey.root().join("state/mxv/runs/ghost2");
    write(&ghost2.join("notes"), "leftover2\n");

    let (exit, all_doc) = journey.json(&["clean", "all", "--idle", "0s", "--yes"]);
    assert_eq!(exit, 0, "{all_doc}");
    assert_eq!(row(&all_doc, "journey")["state"], "archived", "{all_doc}");
    assert_eq!(row(&all_doc, "second")["state"], "cleaned", "{all_doc}");
    assert!(!second_target.exists());
    assert!(!ghost2.exists());

    let (exit, rm_doc) = journey.json(&["remove", "second", "--yes"]);
    assert_eq!(exit, 0, "{rm_doc}");
    let (exit, rm_arch) = journey.json(&["remove", "--archived", "journey", "--yes"]);
    assert_eq!(exit, 0, "{rm_arch}");

    let (exit, live_final) = journey.json(&["list"]);
    assert_eq!(exit, 0, "{live_final}");
    assert!(live_final["data"].as_array().unwrap().is_empty());
    let (exit, arch_final) = journey.json(&["list", "--archived"]);
    assert_eq!(exit, 0, "{arch_final}");
    assert!(arch_final["data"].as_array().unwrap().is_empty());
}

#[test]
fn full_developer_journey_from_new_through_up_archive_restore_clean_and_remove() {
    let journey = Journey::new();
    let _stops = Stops {
        journey: &journey,
        names: vec!["journey", "second"],
    };
    let manifest = r#"ports = ["http"]

[processes.api]
argv = ["sh", "-c", "echo ready; exec sleep 600"]
ready = { log = "^ready$" }
env = { GREETING = "hello" }
ports = { PORT = "http" }

[tasks.hello]
argv = ["sh", "-c", "printf 'task-ok:%s\n' \"$1\"", "task", "journey"]
"#;
    make_repo(
        &journey.root(),
        "app",
        &[
            ("mxv.toml", manifest),
            (".gitignore", "target/\n"),
            ("tracked.txt", "initial\n"),
        ],
    );
    make_repo(&journey.root(), "web", &[("index.txt", "web\n")]);

    let (exit, doc) = journey.json(&["new", "journey", "--repo", "app", "--no-sweep"]);
    assert_eq!(exit, 0, "{doc}");
    let (exit, doc) = journey.json(&["add", "-w", "journey", "--repo", "web"]);
    assert_eq!(exit, 0, "{doc}");

    let (exit, list) = journey.json(&["list"]);
    assert_eq!(exit, 0, "{list}");
    assert_eq!(list["data"].as_array().unwrap().len(), 1, "{list}");
    assert_eq!(list["data"][0]["name"], "journey");

    let (exit, shown) = journey.json(&["show", "journey"]);
    assert_eq!(exit, 0, "{shown}");
    let mut checkouts: Vec<&str> = shown["data"][0]["checkouts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["name"].as_str().unwrap())
        .collect();
    checkouts.sort_unstable();
    assert_eq!(checkouts, ["app", "web"], "{shown}");

    let (exit, cd_out, cd_err) = journey.output(&["cd", "journey"]);
    assert_eq!(exit, 0, "{cd_err}");
    assert_eq!(
        cd_out.trim(),
        journey.workspace("journey").display().to_string()
    );

    exercise_processes_and_tasks(&journey);
    let checkout = journey.workspace("journey").join("app");
    exercise_archive_and_restore(&journey, &checkout);
    exercise_clean_and_remove(&journey, &checkout);
}

#[test]
fn pinned_workspace_survives_clean_all_then_clean_merged_archives_and_updates_board_mount() {
    let journey = Journey::new();
    make_repo(&journey.root(), "app", &[("README.md", "hi\n")]);
    fs::create_dir_all(journey.root().join("board")).unwrap();
    let mount = format!("{}:/repos/app", journey.root().join("board").display());

    let (exit, doc) = journey.json(&[
        "new",
        "fix-bug",
        "--repo",
        "app",
        "--board-mount",
        &mount,
        "--no-sweep",
    ]);
    assert_eq!(exit, 0, "{doc}");
    let checkout = journey.workspace("fix-bug").join("app");
    write(&checkout.join("fix.txt"), "fixed\n");
    git(&checkout, &["add", "fix.txt"]);
    git(&checkout, &["commit", "--quiet", "-m", "Fix"]);
    git(
        &checkout,
        &["push", "--quiet", "origin", "HEAD", "HEAD:main"],
    );

    let (exit, pin_doc) = journey.json(&["pin", "-w", "fix-bug"]);
    assert_eq!(exit, 0, "{pin_doc}");
    let (exit, all_doc) = journey.json(&["clean", "all", "--idle", "0s", "--yes"]);
    assert_eq!(exit, 0, "{all_doc}");
    assert_eq!(row(&all_doc, "fix-bug")["state"], "kept", "{all_doc}");
    assert!(journey.workspace("fix-bug").exists());

    let (exit, unpin_doc) = journey.json(&["unpin", "-w", "fix-bug"]);
    assert_eq!(exit, 0, "{unpin_doc}");
    let (exit, merged_doc) = journey.json(&["clean", "merged", "--yes"]);
    assert_eq!(exit, 0, "{merged_doc}");
    assert_eq!(
        row(&merged_doc, "fix-bug")["state"],
        "archived",
        "{merged_doc}"
    );
    assert!(
        journey.board_log().contains("mount update /repos/app"),
        "{}",
        journey.board_log()
    );
}
