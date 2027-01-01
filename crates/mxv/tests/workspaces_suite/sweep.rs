//! End-to-end tests of `mxv sweep`, and of the sweep that `mxv new` runs
//! first. Each test builds a repository in a temporary directory, merges a
//! workspace's branch into origin's `main`, and runs the built `mxv`
//! binary with a fake `board` program on its `PATH`.

#![expect(
    clippy::disallowed_methods,
    reason = "the tests read the files and directories that they and the code under test write"
)]

use crate::secret_origins;
#[path = "sweep/at_the_same_time.rs"]
mod at_the_same_time;
#[path = "sweep/changed_meanwhile.rs"]
mod changed_meanwhile;
use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};

use serde_json::Value;
use snapbox::cmd::Command;
use tempfile::TempDir;

use crate::secret_origins::{secret_origins, unreadable_origins};
use crate::ssh::fake_ssh;
use crate::support::{GIT_ENV, PATH, git, repository};

struct Setup {
    dir: TempDir,
}

impl Setup {
    fn new() -> Self {
        let setup = Self {
            dir: tempfile::tempdir().unwrap(),
        };
        repository(&setup.root());
        setup
    }

    fn root(&self) -> PathBuf {
        self.dir.path().canonicalize().unwrap()
    }

    /// Writes a fake `board` that appends its arguments to `board.log`
    /// and exits with `code`.
    fn fake_board(&self, code: i32) {
        let bin = self.root().join("bin");
        fs::create_dir_all(&bin).unwrap();
        fs::create_dir_all(self.root().join("board")).unwrap();
        let program = bin.join("board");
        let log = self.root().join("board.log");
        #[expect(
            clippy::disallowed_methods,
            reason = "the test writes a program that stands in for board"
        )]
        fs::write(
            &program,
            format!("#!/bin/sh\necho \"$@\" >> {}\nexit {code}\n", log.display()),
        )
        .unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn board_log(&self) -> String {
        fs::read_to_string(self.root().join("board.log")).unwrap_or_default()
    }

    fn command(&self) -> Command {
        let at = |name: &str| self.root().join(name).display().to_string();
        let path = format!("{}:{PATH}", self.root().join("bin").display());
        let mut command = Command::new(env!("CARGO_BIN_EXE_mxv"))
            .current_dir(self.root())
            .env_clear()
            .env("HOME", at("home"))
            .env("PATH", path)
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

    fn text(&self, args: &[&str]) -> (i32, String, String) {
        let output = self.command().args(args).output().unwrap();
        (
            output.status.code().unwrap(),
            String::from_utf8_lossy(&output.stdout).into_owned(),
            String::from_utf8_lossy(&output.stderr).into_owned(),
        )
    }

    fn json(&self, args: &[&str]) -> Value {
        let output = self.command().args(args).arg("--json").output().unwrap();
        serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
            panic!(
                "{args:?}: {error}: {}",
                String::from_utf8_lossy(&output.stderr)
            )
        })
    }

    fn checkout(&self, name: &str) -> PathBuf {
        self.root().join("mxv").join(name).join("app")
    }

    /// Makes the workspace `name` with a commit of its own, merged into
    /// origin's `main` when `merged` is true.
    fn workspace(&self, name: &str, merged: bool, extra: &[&str]) {
        let mut args = vec!["new", name, "--repo", "app", "--no-sweep"];
        args.extend_from_slice(extra);
        let (exit, _, stderr) = self.text(&args);
        assert_eq!(exit, 0, "{stderr}");
        let checkout = self.checkout(name);
        commit(&checkout, &format!("{name}.md"));
        if merged {
            git(
                &checkout,
                &["push", "--quiet", "origin", "HEAD", "HEAD:main"],
            );
        }
    }

    /// Puts a `gh` program that always fails on the `PATH`, as when
    /// GitHub cannot be reached.
    fn failing_gh(&self) {
        let bin = self.root().join("bin");
        fs::create_dir_all(&bin).unwrap();
        let program = bin.join("gh");
        #[expect(
            clippy::disallowed_methods,
            reason = "the test writes a program that stands in for gh"
        )]
        fs::write(&program, "#!/bin/sh\nexit 1\n").unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// Puts a `gh` program that lists no merged pull request on the
    /// `PATH`, as a signed-in `gh` does for a branch that never merged.
    fn empty_gh(&self) {
        let bin = self.root().join("bin");
        fs::create_dir_all(&bin).unwrap();
        let program = bin.join("gh");
        #[expect(
            clippy::disallowed_methods,
            reason = "the test writes a program that stands in for gh"
        )]
        fs::write(&program, "#!/bin/sh\necho '[]'\n").unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// Returns a `PATH` whose directories hold every program of the usual
    /// `PATH` except `gh`, as on a machine without the GitHub CLI. A CI
    /// runner keeps `gh` in `/usr/bin`, so the directory holds a link to
    /// each other program there.
    fn path_without_gh(&self) -> String {
        let programs = self.root().join("nogh");
        fs::create_dir_all(&programs).unwrap();
        for dir in PATH.split(':') {
            let Ok(entries) = fs::read_dir(dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let name = entry.file_name();
                let link = programs.join(&name);
                if name == "gh" || link.exists() {
                    continue;
                }
                std::os::unix::fs::symlink(entry.path(), link).unwrap();
            }
        }
        format!(
            "{}:{}",
            self.root().join("bin").display(),
            programs.display()
        )
    }

    fn live(&self) -> Vec<String> {
        let list = self.json(&["list"]);
        list["data"]
            .as_array()
            .map(|rows| {
                rows.iter()
                    .filter_map(|row| row["name"].as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default()
    }
}

fn commit(checkout: &Path, file: &str) {
    #[expect(
        clippy::disallowed_methods,
        reason = "the test writes a file that a person would edit"
    )]
    fs::write(checkout.join(file), "text").unwrap();
    git(checkout, &["add", file]);
    git(checkout, &["commit", "--quiet", "-m", "Change"]);
}

fn row<'a>(document: &'a Value, name: &str) -> &'a Value {
    document["data"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["name"] == name)
        .unwrap_or_else(|| panic!("no row {name}: {document}"))
}

#[test]
fn a_dry_run_names_the_merged_workspace_and_keeps_the_unmerged_one() {
    let setup = Setup::new();
    setup.empty_gh();
    setup.workspace("merged", true, &[]);
    setup.workspace("open", false, &[]);
    let document = setup.json(&["sweep", "--dry-run"]);
    assert_eq!(document["next"], Value::Null, "{document}");
    assert_eq!(row(&document, "merged")["state"], "would_archive");
    assert_eq!(row(&document, "open")["state"], "kept");
    assert_eq!(
        row(&document, "open")["reason"],
        "the branch \"open\" of \"app\" is not merged"
    );
    assert_eq!(setup.live().len(), 2);
    let (exit, stdout, stderr) = setup.text(&["sweep", "--dry-run"]);
    assert_eq!(exit, 0, "{stderr}");
    let printed = format!("{stdout}{stderr}");
    assert!(
        printed.contains("would archive 1 workspace and would free"),
        "{printed}"
    );
    assert!(!printed.contains("brings it back"), "{printed}");
}

#[test]
fn new_with_a_repository_as_a_word_never_sweeps() {
    let setup = Setup::new();
    setup.workspace("merged", true, &[]);
    let planned = setup.json(&["sweep", "--dry-run"]);
    assert_eq!(row(&planned, "merged")["state"], "would_archive");

    let (exit, _, stderr) = setup.text(&["new", "fresh", "app"]);

    assert_eq!(exit, 2, "{stderr}");
    let step = "run `mxv new fresh --repo app --no-sweep`";
    assert!(stderr.contains(step), "{stderr}");
    assert_eq!(setup.live(), ["merged"]);
    assert!(setup.checkout("merged").is_dir());
    let (exit, _, stderr) = setup.text(&["new", "fresh", "app", "--no-sweep"]);
    assert_eq!(exit, 0, "{stderr}");
    assert_eq!(setup.live(), ["fresh", "merged"]);
    assert!(setup.checkout("merged").is_dir());
}

#[test]
fn sweep_without_gh_says_it_could_not_check_the_merge_and_why() {
    let setup = Setup::new();
    setup.workspace("open", false, &[]);
    let path = setup.path_without_gh();
    let output = setup
        .command()
        .env("PATH", path)
        .args(["sweep", "--dry-run", "--json"])
        .output()
        .unwrap();
    let document: Value = serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|error| panic!("{error}: {}", String::from_utf8_lossy(&output.stderr)));
    assert_eq!(row(&document, "open")["state"], "kept");
    assert_eq!(
        row(&document, "open")["reason"],
        "mxv could not check whether the branch \"open\" of \"app\" merged, so it keeps the workspace: no `gh` program is on the PATH; install the GitHub CLI so that mxv can see squash merges"
    );
}

#[test]
fn sweep_with_a_failing_gh_says_gh_pr_list_exited_with_an_error() {
    let setup = Setup::new();
    setup.failing_gh();
    setup.workspace("open", false, &[]);
    let document = setup.json(&["sweep", "--dry-run"]);
    assert_eq!(row(&document, "open")["state"], "kept");
    assert_eq!(
        row(&document, "open")["reason"],
        "mxv could not check whether the branch \"open\" of \"app\" merged, so it keeps the workspace: `gh pr list` exited with an error; `gh auth status` says whether gh is signed in"
    );
}

/// Returns the line of `printed` that says mxv archived the workspace
/// `name`, after checking that it ends with `end`.
fn archived_line<'a>(printed: &'a str, name: &str, end: &str) -> &'a str {
    let start = format!("mxv archived the workspace {name} and freed ");
    let line = printed
        .lines()
        .find(|line| line.starts_with(&start))
        .unwrap_or_else(|| panic!("no line for {name}: {printed}"));
    assert!(line.ends_with(end), "{line}");
    line
}

#[test]
fn sweep_names_the_restore_of_each_archived_workspace_and_gives_no_step_that_undoes_it() {
    let setup = Setup::new();
    setup.workspace("merged", true, &[]);
    let (exit, stdout, stderr) = setup.text(&["sweep", "--yes"]);
    assert_eq!(exit, 0, "{stderr}");
    let printed = format!("{stdout}{stderr}");
    archived_line(&printed, "merged", "; `mxv restore merged` brings it back.");
    assert!(!printed.contains("Next:"), "{printed}");
    assert!(
        printed.contains("mxv archived 1 workspace and freed"),
        "{printed}"
    );
    // The command asks, and its refusal without a terminal names `--yes`.
    let (exit, _, stderr) = setup.text(&["restore", "merged", "--yes"]);
    assert_eq!(exit, 0, "{stderr}");
    assert_eq!(setup.live(), ["merged"]);
    assert!(setup.checkout("merged").join("merged.md").is_file());
}

#[test]
fn the_json_of_a_sweep_that_archived_a_workspace_holds_no_step() {
    let setup = Setup::new();
    setup.workspace("merged", true, &[]);
    let document = setup.json(&["sweep", "--yes"]);
    assert_eq!(row(&document, "merged")["state"], "archived");
    let steps = document["next"].as_array().map_or(0, Vec::len);
    assert_eq!(steps, 0, "{document}");
}

#[test]
fn sweep_archives_the_merged_workspace_and_reports_the_space_it_freed() {
    let setup = Setup::new();
    setup.workspace("merged", true, &[]);
    setup.workspace("open", false, &[]);
    let (exit, stdout, stderr) = setup.text(&["sweep", "--yes"]);
    assert_eq!(exit, 0, "{stderr}");
    let printed = format!("{stdout}{stderr}");
    assert!(
        printed.contains("archived 1 workspace and freed"),
        "{printed}"
    );
    assert_eq!(setup.live(), vec!["open".to_owned()]);
    assert!(!setup.root().join("mxv/merged").exists());
}

#[test]
fn sweep_of_many_workspaces_archives_exactly_the_merged_ones_and_keeps_their_order() {
    let setup = Setup::new();
    setup.empty_gh();
    let names = ["a", "b", "c", "d", "e", "f"];
    let merged = |name: &str| ["b", "c", "f"].contains(&name);
    for name in names {
        setup.workspace(name, merged(name), &[]);
    }

    let document = setup.json(&["sweep", "--yes"]);

    let rows: Vec<(&str, &str)> = document["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| {
            (
                row["name"].as_str().unwrap(),
                row["state"].as_str().unwrap(),
            )
        })
        .collect();
    let expected = names.map(|name| (name, if merged(name) { "archived" } else { "kept" }));
    assert_eq!(rows, expected);
    for name in ["a", "d", "e"] {
        let reason = row(&document, name)["reason"].as_str().unwrap();
        assert!(reason.contains("is not merged"), "{name}: {reason}");
    }
    assert_eq!(setup.live(), ["a", "d", "e"]);
}

#[test]
fn a_workspace_with_uncommitted_changes_is_kept() {
    let setup = Setup::new();
    setup.workspace("merged", true, &[]);
    #[expect(
        clippy::disallowed_methods,
        reason = "the test writes a file that a person would edit"
    )]
    fs::write(setup.checkout("merged").join("scratch.md"), "more").unwrap();
    let document = setup.json(&["sweep", "--yes"]);
    assert_eq!(row(&document, "merged")["state"], "kept");
    assert!(setup.root().join("mxv/merged").exists());
}

#[test]
fn sweep_updates_the_board_mount_that_mxv_new_recorded() {
    let setup = Setup::new();
    setup.fake_board(0);
    let mount = format!("{}:/repos/app", setup.root().join("board").display());
    setup.workspace("merged", true, &["--board-mount", &mount]);
    let (exit, _, stderr) = setup.text(&["sweep", "--yes"]);
    assert_eq!(exit, 0, "{stderr}");
    let board = setup.root().join("board");
    assert_eq!(
        setup.board_log().trim(),
        format!("-C {} mount update /repos/app", board.display())
    );
}

#[test]
fn a_failed_board_mount_update_warns_and_names_the_command_to_run_again() {
    let setup = Setup::new();
    setup.fake_board(1);
    let mount = format!("{}:/repos/app", setup.root().join("board").display());
    setup.workspace("merged", true, &["--board-mount", &mount]);
    let (exit, _, stderr) = setup.text(&["sweep", "--yes"]);
    assert_eq!(exit, 0, "{stderr}");
    assert!(stderr.contains("mount update /repos/app"), "{stderr}");
    assert!(stderr.contains("to retry"), "{stderr}");
    assert!(setup.live().is_empty());
}

#[test]
fn mxv_new_leaves_a_merged_workspace_alone_by_default_and_accepts_no_sweep() {
    let setup = Setup::new();
    setup.workspace("merged", true, &[]);
    let (exit, _, stderr) = setup.text(&["new", "fresh", "--repo", "app"]);
    assert_eq!(exit, 0, "{stderr}");
    assert!(!stderr.contains("archived"), "{stderr}");
    let mut live = setup.live();
    live.sort();
    assert_eq!(live, vec!["fresh".to_owned(), "merged".to_owned()]);

    // `--no-sweep` stays accepted as a hidden compatibility no-op.
    let (exit, _, stderr) = setup.text(&["new", "second", "--repo", "app", "--no-sweep"]);
    assert_eq!(exit, 0, "{stderr}");
    assert_eq!(setup.live().len(), 3);
}

#[test]
fn a_board_mount_without_a_path_is_refused() {
    let setup = Setup::new();
    let (exit, _, stderr) = setup.text(&["new", "x", "--repo", "app", "--board-mount", "nocolon"]);
    assert_ne!(exit, 0);
    assert!(stderr.contains("BOARD:PATH"), "{stderr}");
}

/// Sets the mode bits of `path`.
fn set_mode(path: &Path, mode: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

#[test]
fn a_failed_write_of_the_board_mounts_fails_mxv_new_and_leaves_the_workspace_without_mounts() {
    let setup = Setup::new();
    setup.fake_board(0);
    let records = setup.root().join("state/mxv/workspaces");
    // mxv new reads the ignored files of the source checkout after it has
    // written the live record and before it records the mounts. This git
    // makes the record directory read-only at that moment, so only the
    // write of the mounts fails.
    let bin = setup.root().join("bin");
    #[expect(
        clippy::disallowed_methods,
        reason = "the test writes a program that stands in for git"
    )]
    fs::write(
        bin.join("git"),
        format!(
            "#!/bin/sh\ncase \"$*\" in *--ignored*) chmod 555 {} ;; esac\nfor dir in $(echo {PATH} | tr : ' '); do [ -x \"$dir/git\" ] && exec \"$dir/git\" \"$@\"; done\nexit 127\n",
            records.display()
        ),
    )
    .unwrap();
    set_mode(&bin.join("git"), 0o755);
    let mount = format!("{}:/repos/app", setup.root().join("board").display());
    let (exit, _, stderr) = setup.text(&[
        "new",
        "mounted",
        "--repo",
        "app",
        "--no-sweep",
        "--board-mount",
        &mount,
    ]);
    set_mode(&records, 0o755);
    fs::remove_file(bin.join("git")).unwrap();
    assert_ne!(exit, 0, "{stderr}");
    let record: Value =
        serde_json::from_str(&fs::read_to_string(records.join("mounted.json")).unwrap()).unwrap();
    assert_eq!(record["state"], "live", "{record}");
    assert!(record.get("board_mounts").is_none(), "{record}");
    assert_eq!(setup.live(), vec!["mounted".to_owned()]);
}

#[test]
fn sweep_prints_no_part_of_an_origins_password_when_the_fetch_fails() {
    let setup = Setup::new();
    setup.workspace("open", false, &[]);
    let checkout = setup.checkout("open");
    let ssh = fake_ssh(&setup.root(), &setup.root().join("origin.git"));
    // git reads this origin with the login that its own setting gives.
    let login = "url.ssh://someone:pl4nt t41l@example.invalid/.insteadOf";
    git(&checkout, &["config", login, "ssh://alias.invalid/"]);
    let mut origins = secret_origins();
    origins.extend(unreadable_origins());
    origins.push(secret_origins::aliased("ssh://alias.invalid/acme/app"));
    for origin in origins {
        git(&checkout, &["remote", "set-url", "origin", &origin.url]);
        for format in [&[][..], &["--json"]] {
            let output = setup
                .command()
                .env("GIT_SSH_COMMAND", ssh.command("told"))
                .args(["sweep", "--dry-run"])
                .args(format)
                .output()
                .unwrap();
            let stdout = String::from_utf8_lossy(&output.stdout);
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert_eq!(output.status.code(), Some(0), "{stdout}{stderr}");
            origin.assert_explained(&format!("{stdout}{stderr}"));
        }
    }
}

/// Ignores `test-results/` and `data/` in the workspace `merged` of `setup`,
/// whose `mxv.toml` declares both disposable, merges the commit, and writes a
/// file in each folder.
fn merged_with_test_output(setup: &Setup) {
    setup.workspace("merged", false, &[]);
    let checkout = setup.checkout("merged");
    for (file, text) in [
        ("mxv.toml", "disposable = [\"test-results/\", \"data/\"]\n"),
        (".gitignore", "test-results/\ndata/\n"),
        ("test-results/trace.zip", "token"),
        ("data/pg.db", "rows"),
    ] {
        let path = checkout.join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        #[expect(
            clippy::disallowed_methods,
            reason = "the test writes what a person and a test run would write"
        )]
        fs::write(path, text).unwrap();
    }
    git(&checkout, &["add", "mxv.toml", ".gitignore"]);
    git(&checkout, &["commit", "--quiet", "-m", "Manifest"]);
    git(
        &checkout,
        &["push", "--quiet", "origin", "HEAD", "HEAD:main"],
    );
}

#[test]
fn sweep_archives_a_workspace_with_test_output_and_deletes_it() {
    let setup = Setup::new();
    merged_with_test_output(&setup);
    let (exit, _, stderr) = setup.text(&["sweep", "--yes"]);
    assert_eq!(exit, 0, "{stderr}");
    assert!(!setup.checkout("merged").exists(), "{stderr}");
    let (exit, _, stderr) = setup.text(&["restore", "merged", "--yes"]);
    assert_eq!(exit, 0, "{stderr}");
    let checkout = setup.checkout("merged");
    assert!(!checkout.join("test-results").exists());
    assert_eq!(
        fs::read_to_string(checkout.join("data/pg.db")).unwrap(),
        "rows"
    );
}

#[test]
fn sweep_archives_a_reused_name_and_says_what_the_earlier_archive_is_called_now() {
    let setup = Setup::new();
    setup.workspace("merged", false, &[]);
    let (exit, _, stderr) = setup.text(&["archive", "-w", "merged", "--yes"]);
    assert_eq!(exit, 0, "{stderr}");
    let (exit, _, stderr) = setup.text(&["new", "merged", "--repo", "app"]);
    assert_eq!(exit, 0, "{stderr}");
    let checkout = setup.checkout("merged");
    commit(&checkout, "later.md");
    git(
        &checkout,
        &["push", "--quiet", "origin", "HEAD", "HEAD:main"],
    );

    let (exit, _, stderr) = setup.text(&["sweep", "--yes"]);

    assert_eq!(exit, 0, "{stderr}");
    assert!(!checkout.exists(), "{stderr}");
    let (_, rest) = stderr
        .split_once("the earlier archive of merged is now merged-")
        .unwrap_or_else(|| panic!("{stderr}"));
    let earlier = format!("merged-{}", &rest[.."2026-12-23".len()]);
    for (name, file) in [("merged", "later.md"), (earlier.as_str(), "merged.md")] {
        let (exit, _, stderr) = setup.text(&["restore", name, "--yes"]);
        assert_eq!(exit, 0, "{stderr}");
        assert!(setup.checkout(name).join(file).exists(), "{name}: {file}");
    }
}
