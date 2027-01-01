//! End-to-end tests of `mxv archive`, `mxv restore`, `mxv list --archived`
//! and `mxv remove --archived`. Each test builds a repository in a temporary
//! directory and runs the built `mxv` binary there.

#![expect(
    clippy::disallowed_methods,
    reason = "the tests read the real clock and the files and directories that they and the code under test write"
)]

use std::fs;
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::{ChildStdin, ChildStdout, Stdio};

use serde_json::Value;
use snapbox::cmd::Command;
use tempfile::TempDir;

use crate::ssh::{SSH_ORIGIN, fake_ssh};
use crate::support::{GIT_ENV, PATH, git, repository};

/// Writes `text` to the file at `path`, and creates its directory.
fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    #[expect(
        clippy::disallowed_methods,
        reason = "the test writes a file that a person would write in a checkout"
    )]
    fs::write(path, text).unwrap();
}

/// A temporary directory with a repository and a workspace `triage` of it.
struct Setup {
    dir: TempDir,
}

impl Setup {
    fn new() -> Self {
        let setup = Self {
            dir: tempfile::tempdir().unwrap(),
        };
        let clone = repository(&setup.root());
        assert_eq!(clone, setup.root().join("app"), "the fixture's clone moved");
        let (exit, document) = setup.run(&["new", "triage", "--repo", "app"]);
        assert_eq!(exit, 0, "{document}");
        setup
    }

    fn root(&self) -> PathBuf {
        self.dir.path().canonicalize().unwrap()
    }

    fn workspace(&self) -> PathBuf {
        self.root().join("mxv/triage")
    }

    fn checkout(&self) -> PathBuf {
        self.workspace().join("app")
    }

    /// Returns the variables of each run: the workspace root, the XDG
    /// directories and git without the person's configuration.
    fn variables(&self) -> Vec<(String, String)> {
        let root = self.root();
        let at = |name: &str| root.join(name).display().to_string();
        let mut variables = vec![
            ("HOME".to_owned(), at("home")),
            ("PATH".to_owned(), PATH.to_owned()),
            ("MXV_ROOT".to_owned(), at("mxv")),
            ("XDG_CONFIG_HOME".to_owned(), at("config")),
            ("XDG_STATE_HOME".to_owned(), at("state")),
            ("XDG_DATA_HOME".to_owned(), at("data")),
            ("XDG_CACHE_HOME".to_owned(), at("cache")),
        ];
        variables.extend(
            GIT_ENV
                .iter()
                .map(|(name, value)| ((*name).to_owned(), (*value).to_owned())),
        );
        variables
    }

    fn command(&self, dir: &Path) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_mxv"))
            .current_dir(dir)
            .env_clear();
        for (name, value) in self.variables() {
            command = command.env(name, value);
        }
        command
    }

    /// Runs `mxv` with `args` and `--json` at the root, and returns the
    /// exit code and the document that it printed.
    fn run(&self, args: &[&str]) -> (i32, Value) {
        self.run_in(&self.root(), args)
    }

    fn run_in(&self, dir: &Path, args: &[&str]) -> (i32, Value) {
        Self::finished(self.command(dir), args)
    }

    /// Runs `mxv` with `args` and `--json` at the root, with git reading
    /// `config` as its global configuration, and returns the exit code and
    /// the document that it printed.
    fn run_with_git_config(&self, config: &Path, args: &[&str]) -> (i32, Value) {
        let command = self.command(&self.root()).env("GIT_CONFIG_GLOBAL", config);
        Self::finished(command, args)
    }

    /// Runs `command` with `args` and `--json`, and returns the exit code
    /// and the document that it printed.
    fn finished(command: Command, args: &[&str]) -> (i32, Value) {
        let output = command.args(args).arg("--json").output().unwrap();
        let document = serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
            panic!(
                "{args:?}: {error}: {} {}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            )
        });
        (output.status.code().unwrap(), document)
    }

    fn archive(&self) -> Value {
        let (exit, document) = self.run(&["archive", "-w", "triage", "--yes"]);
        assert_eq!(exit, 0, "{document}");
        document
    }

    fn head(&self) -> String {
        git(&self.checkout(), &["rev-parse", "HEAD"])
            .trim()
            .to_owned()
    }

    fn commit_locally(&self) -> String {
        write(&self.checkout().join("local.txt"), "only here\n");
        git(&self.checkout(), &["add", "local.txt"]);
        git(&self.checkout(), &["commit", "--quiet", "-m", "Local"]);
        self.head()
    }

    /// Commits an `mxv.toml` in the checkout that alone declares the ignored
    /// directory `cache-dir/`, which holds a file, disposable.
    fn declare_manifest_disposable(&self) {
        let checkout = self.checkout();
        write(&checkout.join(".git/info/exclude"), "cache-dir/\n");
        write(
            &checkout.join("mxv.toml"),
            "disposable = [\"cache-dir/\"]\n",
        );
        git(&checkout, &["add", "mxv.toml"]);
        git(&checkout, &["commit", "--quiet", "-m", "Manifest"]);
        write(&checkout.join("cache-dir/data"), "x\n");
    }

    /// Commits a `.gitignore` that ignores `.env` and `target/` in the
    /// checkout, and writes an `.env` file of 9 bytes there.
    fn ignore_env(&self) {
        let checkout = self.checkout();
        write(&checkout.join(".gitignore"), ".env\ntarget/\n");
        git(&checkout, &["add", ".gitignore"]);
        git(&checkout, &["commit", "--quiet", "-m", "Ignore"]);
        write(&checkout.join(".env"), "SECRET=1\n");
    }

    /// Installs a hook in the clone, which a restore does not bring back, so
    /// an archive has a warning to ask about.
    fn install_hook(&self) {
        write(&self.checkout().join(".git/hooks/pre-push"), "#!/bin/sh\n");
    }

    /// Runs `script` with `sh` in the checkout. `mxv` in the script is the
    /// built binary, and the script's standard output comes back.
    fn sh(&self, script: &str) -> (i32, String) {
        let binary = env!("CARGO_BIN_EXE_mxv");
        let script = script.replace("mxv", binary);
        #[expect(
            clippy::disallowed_methods,
            reason = "the test starts a shell, so the shell's relation to its children is what it checks"
        )]
        let output = std::process::Command::new("sh")
            .args(["-c", &script])
            .env_clear()
            .envs(self.variables())
            .current_dir(self.checkout())
            .output()
            .unwrap();
        (
            output.status.code().unwrap(),
            String::from_utf8_lossy(&output.stdout).into_owned(),
        )
    }
}

#[test]
fn an_archive_leaves_the_lock_file_and_deletes_the_run_directory() {
    let setup = Setup::new();
    let state = setup.root().join("state/mxv");
    write(&state.join("runs/triage/.touched"), "");
    setup.archive();
    assert!(state.join("locks/triage.lock").is_file());
    assert!(!state.join("runs/triage").exists());
}

#[test]
fn archive_then_restore_brings_back_the_commit_and_the_branch() {
    let setup = Setup::new();
    let commit = setup.commit_locally();
    let document = setup.archive();
    assert_eq!(document["schema"], "mxv/archive/v4");
    assert_eq!(document["data"]["pins"][0]["commit"], commit);
    let local = document["data"]["local_only"][0].as_str().unwrap();
    assert!(local.contains(&commit), "{document}");
    assert!(!setup.workspace().exists());
    let (exit, listed) = setup.run(&["list", "--archived"]);
    assert_eq!(exit, 0, "{listed}");
    assert_eq!(listed["data"][0]["name"], "triage");
    assert_eq!(listed["data"][0]["local_only"], 1);
    let (exit, restored) = setup.run(&["restore", "triage", "--yes"]);
    assert_eq!(exit, 0, "{restored}");
    assert_eq!(restored["schema"], "mxv/restore/v3");
    assert_eq!(setup.head(), commit);
    let (_, listed) = setup.run(&["list", "--archived"]);
    assert_eq!(listed["data"].as_array().unwrap().len(), 0);
}

#[test]
fn an_archived_workspace_lists_with_the_id_it_had_and_restore_lists_the_same_id() {
    let setup = Setup::new();
    let (exit, listed) = setup.run(&["list", "--fields", "name,id"]);
    assert_eq!(exit, 0, "{listed}");
    let id = listed["data"][0]["id"].clone();
    assert!(id.is_string(), "{listed}");
    setup.archive();
    let (exit, archived) = setup.run(&["list", "--archived", "--fields", "name,id"]);
    assert_eq!(exit, 0, "{archived}");
    assert_eq!(archived["data"][0]["name"], "triage", "{archived}");
    assert_eq!(archived["data"][0]["id"], id, "{archived}");
    let (exit, restored) = setup.run(&["restore", "triage", "--yes"]);
    assert_eq!(exit, 0, "{restored}");
    let (exit, listed) = setup.run(&["list", "--fields", "name,id"]);
    assert_eq!(exit, 0, "{listed}");
    assert_eq!(listed["data"][0]["id"], id, "{listed}");
}

#[test]
fn an_archive_without_a_workspace_id_lists_with_a_null_id() {
    let setup = Setup::new();
    setup.archive();
    let path = setup.root().join("state/mxv/archives/triage/archive.json");
    let mut record: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    assert!(
        record
            .as_object_mut()
            .unwrap()
            .remove("workspace_id")
            .is_some(),
        "the archive holds no workspace_id: {record}"
    );
    write(&path, &serde_json::to_string_pretty(&record).unwrap());
    let (exit, archived) = setup.run(&["list", "--archived", "--fields", "name,id"]);
    assert_eq!(exit, 0, "{archived}");
    let row = archived["data"][0].as_object().unwrap();
    assert_eq!(row.get("name"), Some(&Value::from("triage")), "{archived}");
    assert_eq!(row.get("id"), Some(&Value::Null), "{archived}");
}

#[test]
fn archive_restore_and_removal_work_on_a_mirror_when_git_refuses_to_discover_bare_repositories() {
    let setup = Setup::new();
    let config = setup.root().join("explicit.gitconfig");
    write(&config, "[safe]\n\tbareRepository = explicit\n");
    let succeeds = |args: &[&str]| {
        let (exit, document) = setup.run_with_git_config(&config, args);
        assert_eq!(exit, 0, "{args:?}: {document}");
    };
    succeeds(&["new", "explicit", "--repo", "app"]);
    let (_, shown) = setup.run(&["show", "explicit", "--full"]);
    let mirror = PathBuf::from(shown["data"][0]["checkouts"][0]["mirror"].as_str().unwrap());
    let pins = || git(&mirror, &["for-each-ref", "refs/mxv/archives"]);
    let before = pins();
    succeeds(&["archive", "-w", "explicit", "--yes"]);
    assert_ne!(pins(), before, "the archive left no pin in the mirror");
    succeeds(&["restore", "explicit", "--yes"]);
    assert_eq!(pins(), before, "the restore left its pin in the mirror");
    succeeds(&["archive", "-w", "explicit", "--yes"]);
    assert_ne!(pins(), before, "the archive left no pin in the mirror");
    succeeds(&["remove", "--archived", "explicit", "--yes"]);
    assert_eq!(pins(), before, "the removal left its pin in the mirror");
}

#[test]
fn a_dry_run_of_each_verb_changes_nothing() {
    let setup = Setup::new();
    let (exit, document) = setup.run(&["archive", "-w", "triage", "--dry-run"]);
    assert_eq!(exit, 0, "{document}");
    assert!(setup.checkout().is_dir());
    setup.archive();
    let (exit, document) = setup.run(&["restore", "triage", "--dry-run"]);
    assert_eq!(exit, 0, "{document}");
    assert!(!setup.workspace().exists());
    let (exit, document) = setup.run(&["remove", "--archived", "triage", "--dry-run"]);
    assert_eq!(exit, 0, "{document}");
    let (_, listed) = setup.run(&["list", "--archived"]);
    assert_eq!(listed["data"].as_array().unwrap().len(), 1);
}

#[test]
fn removing_an_archive_clears_it_and_clean_never_touches_it() {
    let setup = Setup::new();
    setup.archive();
    let (exit, document) = setup.run(&["clean", "--all", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    let (_, listed) = setup.run(&["list", "--archived"]);
    assert_eq!(listed["data"].as_array().unwrap().len(), 1);
    let (exit, document) = setup.run(&["remove", "--archived", "triage", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    let pin = document["data"]["pins"][0].as_str().unwrap();
    assert!(pin.starts_with("refs/mxv/archives/"), "{document}");
    let (exit, document) = setup.run(&["restore", "triage", "--yes"]);
    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["code"], "mxv::restore::not_found");
    let step = document["recovery"]["call"].as_str().unwrap();
    assert!(step.starts_with("mxv list --archived"), "{document}");
}

#[test]
fn removing_an_archive_of_a_name_that_no_archive_has_has_nothing_to_do() {
    let setup = Setup::new();
    let (exit, document) = setup.run(&["remove", "--archived", "other", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(document["data"]["state"], "unchanged", "{document}");
    assert!(
        document["data"]["pins"].as_array().unwrap().is_empty(),
        "{document}"
    );
}

#[test]
fn archiving_an_archived_name_has_nothing_to_do() {
    let setup = Setup::new();
    let archived = setup.archive();
    assert_eq!(archived["data"]["state"], "done", "{archived}");
    let (exit, document) = setup.run(&["archive", "-w", "triage", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(document["data"]["state"], "unchanged", "{document}");
    assert_eq!(
        document["data"]["pins"], archived["data"]["pins"],
        "{document}"
    );
    let (exit, document) = setup.run(&["archive", "-w", "triage", "--dry-run"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(document["data"]["state"], "unchanged", "{document}");
    let output = setup
        .command(&setup.root())
        .args(["archive", "-w", "triage", "--yes"])
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).trim(),
        "The workspace triage is already archived, so there is nothing to do. `mxv restore triage` brings it back."
    );
    // The archive is untouched, so a restore still brings it back.
    let (exit, document) = setup.run(&["restore", "triage", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(document["data"]["state"], "done", "{document}");
}

#[test]
fn restoring_a_live_workspace_whose_archive_is_gone_has_nothing_to_do() {
    let setup = Setup::new();
    setup.archive();
    let (exit, document) = setup.run(&["restore", "triage", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    let (exit, document) = setup.run(&["restore", "triage", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(document["data"]["state"], "unchanged", "{document}");
    assert_eq!(
        document["data"]["path"],
        setup.workspace().display().to_string(),
        "{document}"
    );
    assert!(
        document["data"]["stale_pins"]
            .as_array()
            .unwrap()
            .is_empty(),
        "{document}"
    );
    let output = setup
        .command(&setup.root())
        .args(["restore", "triage", "--yes"])
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).trim(),
        "A workspace named triage exists and no archive of it is left, so there is nothing to do."
    );
}

impl Setup {
    /// Restores the archive `triage` and writes its record and its first
    /// pin back, as a restore that stopped after it wrote the workspace's
    /// record and before it deleted the pins leaves them, and returns the
    /// record's path.
    fn stop_restore_before_its_deletion(&self) -> PathBuf {
        self.archive();
        let record = self.archive_record("triage");
        let saved = fs::read_to_string(&record).unwrap();
        let (exit, document) = self.run(&["restore", "triage", "--yes"]);
        assert_eq!(exit, 0, "{document}");
        write(&record, &saved);
        let value: Value = serde_json::from_str(&saved).unwrap();
        let checkout = &value["checkouts"][0];
        let mirror = PathBuf::from(checkout["mirror"].as_str().unwrap());
        let (pin, commit) = (checkout["pin"].as_str(), checkout["commit"].as_str());
        git(&mirror, &["update-ref", pin.unwrap(), commit.unwrap()]);
        record
    }

    /// Returns the pin of the archive `triage`'s first checkout, and the
    /// commit that the repository holding it resolves it to, or `None`.
    fn first_pin(&self) -> (String, Option<String>) {
        let record: Value =
            serde_json::from_str(&fs::read_to_string(self.archive_record("triage")).unwrap())
                .unwrap();
        let checkout = &record["checkouts"][0];
        let mirror = PathBuf::from(checkout["mirror"].as_str().unwrap());
        let pin = checkout["pin"].as_str().unwrap().to_owned();
        let commit = git(&mirror, &["for-each-ref", "--format=%(objectname)", &pin])
            .trim()
            .to_owned();
        (pin, Some(commit).filter(|commit| !commit.is_empty()))
    }
}

#[test]
fn a_dry_run_of_a_stopped_restore_lists_the_stale_pins_and_keeps_them() {
    let setup = Setup::new();
    let record = setup.stop_restore_before_its_deletion();
    let (pin, commit) = setup.first_pin();
    assert!(commit.is_some(), "the pin {pin} resolves before the run");
    let (exit, document) = setup.run(&["restore", "triage", "--dry-run"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(document["data"]["state"], "unchanged", "{document}");
    assert_eq!(
        document["data"]["stale_pins"],
        serde_json::json!([pin]),
        "{document}"
    );
    assert!(record.exists(), "{document}");
    assert_eq!(setup.first_pin().1, commit, "{document}");
}

#[test]
fn a_stopped_restore_whose_workspace_directory_is_gone_keeps_its_archive() {
    let setup = Setup::new();
    let record = setup.stop_restore_before_its_deletion();
    let (pin, commit) = setup.first_pin();
    fs::remove_dir_all(setup.workspace()).unwrap();
    let (exit, document) = setup.run(&["restore", "triage", "--yes"]);
    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["code"], "mxv::restore::name_taken", "{document}");
    assert!(record.exists(), "{document}");
    assert_eq!(setup.first_pin(), (pin, commit), "{document}");
    // Removing what is left of the workspace lets the restore go ahead.
    let (exit, document) = setup.run(&["remove", "triage", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    let (exit, document) = setup.run(&["restore", "triage", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(document["data"]["state"], "done", "{document}");
    assert!(setup.checkout().is_dir(), "{document}");
}

#[test]
fn a_workspace_record_written_back_beside_its_finished_archive_keeps_the_archive() {
    let setup = Setup::new();
    let commit = setup.commit_locally();
    let workspace = setup.root().join("state/mxv/workspaces/triage.json");
    let saved = fs::read_to_string(&workspace).unwrap();
    setup.archive();
    let record = setup.archive_record("triage");
    let (pin, pinned) = setup.first_pin();
    assert_eq!(pinned.as_deref(), Some(commit.as_str()));
    // An older mxv's pin or up that waited for the lock while the archive
    // ran wrote the workspace's record back after the archive deleted it.
    write(&workspace, &saved);
    assert!(record.exists());
    assert_eq!(setup.first_pin(), (pin, pinned));
    let (exit, document) = setup.run(&["remove", "triage", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    let (exit, document) = setup.run(&["restore", "triage", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(document["data"]["state"], "done", "{document}");
    assert_eq!(setup.head(), commit, "{document}");
}

#[test]
fn a_restore_refuses_a_name_whose_workspace_and_archive_have_no_stable_id() {
    let setup = Setup::new();
    let record = setup.stop_restore_before_its_deletion();
    let workspace = setup.root().join("state/mxv/workspaces/triage.json");
    for (path, key) in [(&record, "workspace_id"), (&workspace, "id")] {
        let mut value: Value = serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap();
        assert!(
            value.as_object_mut().unwrap().remove(key).is_some(),
            "{key}"
        );
        write(path, &serde_json::to_string_pretty(&value).unwrap());
    }
    let (exit, document) = setup.run(&["restore", "triage", "--yes"]);
    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["code"], "mxv::restore::name_taken", "{document}");
    assert!(record.exists(), "{document}");
}

#[test]
fn a_restore_stopped_before_it_deleted_its_archive_is_finished_by_restoring_again() {
    let setup = Setup::new();
    setup.archive();
    let record = setup.archive_record("triage");
    let saved = fs::read_to_string(&record).unwrap();
    let (exit, document) = setup.run(&["restore", "triage", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    // The restore rebuilt the workspace with the archive's stable id; put
    // back the record it deleted, as a restore stopped just before that
    // deletion leaves it.
    write(&record, &saved);

    let (exit, document) = setup.run(&["restore", "triage", "--dry-run"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(document["data"]["state"], "unchanged", "{document}");
    assert!(record.exists(), "{document}");
    let (exit, document) = setup.run(&["restore", "triage", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(document["data"]["state"], "unchanged", "{document}");
    let pin = document["data"]["stale_pins"][0].as_str().unwrap();
    assert!(pin.starts_with("refs/mxv/archives/"), "{document}");
    assert!(!record.exists(), "{document}");
    assert!(setup.workspace().join("app").is_dir(), "{document}");
}

impl Setup {
    /// Commits an `mxv.toml` that declares the route `web`, and points mxv
    /// at a Caddy program that does not exist and at free high ports, so a
    /// sync of the proxy warns with `mxv::proxy::caddy_missing`.
    fn declare_route_without_caddy(&self) {
        let checkout = self.checkout();
        write(
            &checkout.join("mxv.toml"),
            "ports = [\"web\"]\nroutes = [\"web\"]\n",
        );
        git(&checkout, &["add", "mxv.toml"]);
        git(&checkout, &["commit", "--quiet", "-m", "Route"]);
        let free = || {
            std::net::TcpListener::bind(("127.0.0.1", 0))
                .unwrap()
                .local_addr()
                .unwrap()
                .port()
        };
        write(
            &self.root().join("config/mxv/config.toml"),
            &format!(
                "caddy = \"/nonexistent/caddy\"\nproxy_http = \"127.0.0.1:{}\"\nproxy_https = \"127.0.0.1:{}\"\n",
                free(),
                free()
            ),
        );
        // The route is served only once the ledger gives its port a number.
        let (exit, document) = self.run(&["ports", "reset", "-w", "triage"]);
        assert_eq!(exit, 0, "{document}");
    }

    /// Runs `mxv` with `args` and `--json` at the root, and returns the
    /// exit code, the document that it printed and its standard error.
    fn run_with_errors(&self, args: &[&str]) -> (i32, Value, String) {
        let output = self
            .command(&self.root())
            .args(args)
            .arg("--json")
            .output()
            .unwrap();
        let errors = String::from_utf8_lossy(&output.stderr).into_owned();
        let document = serde_json::from_slice(&output.stdout)
            .unwrap_or_else(|error| panic!("{args:?}: {error}: {errors}"));
        (output.status.code().unwrap(), document, errors)
    }

    /// Archives and restores `triage`, which declares a route, and writes
    /// the archive record back, as a restore that stopped after it wrote
    /// the workspace's record and before it deleted the archive and synced
    /// the proxy leaves it. Returns the record's path.
    fn stop_routed_restore_before_its_sync(&self) -> PathBuf {
        self.declare_route_without_caddy();
        self.archive();
        let record = self.archive_record("triage");
        let saved = fs::read_to_string(&record).unwrap();
        let (exit, document, errors) = self.run_with_errors(&["restore", "triage", "--yes"]);
        assert_eq!(exit, 0, "{document}");
        assert_eq!(document["data"]["state"], "done", "{document}");
        assert!(
            errors.contains("error code: mxv::proxy::caddy_missing"),
            "a full restore syncs the proxy: {errors}"
        );
        write(&record, &saved);
        record
    }
}

#[test]
fn a_restore_rerun_that_finds_the_workspace_restored_syncs_the_proxy() {
    let setup = Setup::new();
    let record = setup.stop_routed_restore_before_its_sync();
    let (exit, document, errors) = setup.run_with_errors(&["restore", "triage", "--yes"]);
    assert_eq!(exit, 0, "{document}{errors}");
    assert_eq!(document["data"]["state"], "unchanged", "{document}");
    assert!(!record.exists(), "{document}");
    assert!(
        errors.contains("mxv could not serve the routes of triage"),
        "{errors}"
    );
    assert!(
        errors.contains("error code: mxv::proxy::caddy_missing"),
        "{errors}"
    );
    // A rerun with no archive left syncs too, so a run that died between
    // the deletion and the sync is repaired by the next one.
    let (exit, document, errors) = setup.run_with_errors(&["restore", "triage", "--yes"]);
    assert_eq!(exit, 0, "{document}{errors}");
    assert_eq!(document["data"]["state"], "unchanged", "{document}");
    assert!(
        errors.contains("error code: mxv::proxy::caddy_missing"),
        "{errors}"
    );
}

#[test]
fn a_dry_run_of_a_restore_rerun_syncs_nothing() {
    let setup = Setup::new();
    let record = setup.stop_routed_restore_before_its_sync();
    let (exit, document, errors) = setup.run_with_errors(&["restore", "triage", "--dry-run"]);
    assert_eq!(exit, 0, "{document}{errors}");
    assert_eq!(document["data"]["state"], "unchanged", "{document}");
    assert!(record.exists(), "{document}");
    assert!(!errors.contains("mxv::proxy"), "{errors}");
}

#[test]
fn a_shell_that_stands_in_the_workspace_does_not_refuse_its_own_archive() {
    let setup = Setup::new();
    let (exit, out) = setup.sh("mxv archive --yes; echo done");
    assert_eq!(exit, 0, "{out}");
    assert!(out.contains("done"), "{out}");
    assert!(!setup.workspace().exists(), "{out}");
    assert!(
        out.contains("The current directory was inside the workspace"),
        "{out}"
    );
}

#[test]
fn a_background_job_of_the_invoking_shell_refuses_the_archive() {
    let setup = Setup::new();
    let (_, out) = setup.sh(
        "sleep 30 & job=$!; mxv archive --yes --json; status=$?; kill $job; echo status=$status",
    );
    assert!(out.contains("mxv::archive::in_use"), "{out}");
    assert!(out.contains("status=1"), "{out}");
    assert!(setup.checkout().is_dir(), "{out}");
}

#[test]
fn an_outside_process_refuses_the_archive_and_names_itself() {
    let setup = Setup::new();
    #[expect(
        clippy::disallowed_methods,
        reason = "the test starts a process outside mxv whose working directory is in the workspace"
    )]
    let mut child = std::process::Command::new("sleep")
        .arg("30")
        .current_dir(setup.checkout())
        .spawn()
        .unwrap();
    let (exit, document) = setup.run(&["archive", "-w", "triage", "--yes"]);
    child.kill().unwrap();
    child.wait().unwrap();
    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["code"], "mxv::archive::in_use");
    assert!(
        document.to_string().contains(&child.id().to_string()),
        "{document}"
    );
    setup.archive();
}

#[test]
fn a_record_from_a_newer_version_refuses_with_the_record_code() {
    let setup = Setup::new();
    setup.archive();
    let path = setup.root().join("state/mxv/archives/triage/archive.json");
    let record = fs::read_to_string(&path)
        .unwrap()
        .replace("\"version\": 3", "\"version\": 99");
    write(&path, &record);
    let (exit, document) = setup.run(&["restore", "triage", "--yes"]);
    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["code"], "mxv::record::newer");
}

#[test]
fn an_archive_stopped_after_it_deleted_the_checkout_resumes_and_finishes() {
    let setup = Setup::new();
    let workspace = setup.root().join("state/mxv/workspaces/triage.json");
    let kept = fs::read_to_string(&workspace).unwrap();
    setup.archive();
    // A crash after archive.json was written and the checkout was deleted,
    // before the workspace record was removed, leaves both records.
    write(&workspace, &kept);
    let (exit, document) = setup.run(&["archive", "-w", "triage", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    let (exit, document) = setup.run(&["list"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(document["total"], 0, "{document}");
    let (exit, document) = setup.run(&["restore", "triage", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    assert!(setup.checkout().is_dir());
}

#[test]
fn a_legacy_unfinished_archive_refuses_restore_and_is_deleted_by_remove_archived() {
    let setup = Setup::new();
    setup.archive();
    setup.mark("retired");
    let (exit, document) = setup.run(&["restore", "triage", "--yes"]);
    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["code"], "mxv::restore::unfinished", "{document}");
    let (exit, document) = setup.run(&["remove", "--archived", "triage", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    assert!(!setup.archive_record("triage").exists());
}

impl Setup {
    /// Returns the path of the archive record of `name`.
    fn archive_record(&self, name: &str) -> PathBuf {
        self.root()
            .join("state/mxv/archives")
            .join(name)
            .join("archive.json")
    }

    /// Gives the archive `triage` the state `state`.
    fn mark(&self, state: &str) {
        let path = self.archive_record("triage");
        let record = fs::read_to_string(&path).unwrap().replace(
            "\"state\": \"archived\"",
            &format!("\"state\": \"{state}\""),
        );
        write(&path, &record);
    }

    /// Deletes every pin of the archive `triage` from its mirror, as a
    /// person who deleted the references by hand would.
    fn delete_pins(&self) {
        let record: Value =
            serde_json::from_str(&fs::read_to_string(self.archive_record("triage")).unwrap())
                .unwrap();
        let checkout = &record["checkouts"][0];
        let mirror = PathBuf::from(checkout["mirror"].as_str().unwrap());
        let pin = checkout["pin"].as_str().unwrap();
        git(&mirror, &["update-ref", "-d", pin]);
    }
}

#[test]
fn archive_outside_every_workspace_names_the_flag_that_chooses_one() {
    let setup = Setup::new();
    let (exit, document) = setup.run(&["archive", "--yes"]);
    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["code"], "mxv::workspace::not_current");
}

/// Writes a git configuration that gives git no identity and refuses to
/// guess one, as a machine with no name for its user does, and returns its
/// path.
fn no_identity(setup: &Setup) -> PathBuf {
    let path = setup.root().join("no-identity.gitconfig");
    write(&path, "[user]\n\tuseConfigOnly = true\n");
    path
}

#[test]
fn uncommitted_work_is_kept_with_the_stated_identity_when_git_has_none() {
    let setup = Setup::new();
    write(&setup.checkout().join("draft.txt"), "draft\n");
    let head = setup.head();
    let config = no_identity(&setup);
    #[expect(
        clippy::disallowed_methods,
        reason = "the test runs mxv with a git environment that has no identity"
    )]
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_mxv"))
        .args(["archive", "-w", "triage", "--yes", "--json"])
        .env_clear()
        .envs(
            setup
                .variables()
                .into_iter()
                .filter(|(name, _)| !name.starts_with("GIT_")),
        )
        .env("GIT_CONFIG_GLOBAL", &config)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .current_dir(setup.root())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
    let archived: Value = serde_json::from_slice(&output.stdout).unwrap();
    let pin = &archived["data"]["pins"][0];
    let mirror = PathBuf::from(pin["repository"].as_str().unwrap());
    let wip = pin["reference"].as_str().unwrap().replace("/head", "/wip");
    assert_eq!(
        git(&mirror, &["log", "-1", "--format=%an <%ae>", &wip]).trim(),
        "mxv <mxv@localhost.invalid>"
    );
    let (exit, document) = setup.run(&["restore", "triage", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(setup.head(), head, "the work comes back uncommitted");
    assert_eq!(
        fs::read_to_string(setup.checkout().join("draft.txt")).unwrap(),
        "draft\n"
    );
}

#[test]
fn a_refused_archive_leaves_the_processes_running() {
    let setup = Setup::new();
    write(
        &setup.root().join("config/mxv/config.toml"),
        "archive_max_file = \"4B\"\n",
    );
    write(
        &setup.checkout().join("mxv.toml"),
        "[processes.sleeper]\nargv = [\"sh\", \"-c\", \"exec sleep 600\"]\n",
    );
    let (exit, document) = setup.run(&["up", "-w", "triage"]);
    assert_eq!(exit, 0, "{document}");
    // An archive cannot keep an untracked file over archive_max_file, so it refuses.
    write(&setup.checkout().join("big.bin"), "too large\n");
    let (exit, document) = setup.run(&["archive", "-w", "triage", "--yes"]);
    let (_, status) = setup.run(&["status", "-w", "triage"]);
    let (_, _) = setup.run(&["down", "-w", "triage"]);
    assert_eq!(exit, 1, "{document}");
    assert_eq!(status["data"][0]["state"], "running", "{document} {status}");
}

#[test]
fn a_mirror_that_is_gone_refuses_with_its_code() {
    let setup = Setup::new();
    let (_, shown) = setup.run(&["show", "triage", "--full"]);
    let mirror = shown["data"][0]["checkouts"][0]["mirror"]
        .as_str()
        .unwrap()
        .to_owned();
    fs::remove_dir_all(&mirror).unwrap();
    let (exit, document) = setup.run(&["archive", "-w", "triage", "--yes"]);
    assert_eq!(exit, 1, "{document}");
    assert_eq!(
        document["code"], "mxv::archive::mirror_missing",
        "{document}"
    );
}

#[test]
fn a_restore_without_its_mirror_refuses_and_from_origin_rebuilds_it() {
    let setup = Setup::new();
    let (_, shown) = setup.run(&["show", "triage", "--full"]);
    let mirror = shown["data"][0]["checkouts"][0]["mirror"]
        .as_str()
        .unwrap()
        .to_owned();
    let head = setup.head();
    setup.archive();
    fs::remove_dir_all(&mirror).unwrap();
    let (exit, document) = setup.run(&["restore", "triage", "--yes"]);
    assert_eq!(exit, 1, "{document}");
    assert_eq!(
        document["code"], "mxv::restore::mirror_missing",
        "{document}"
    );
    assert_eq!(
        document["alternatives"][0]["then"],
        serde_json::json!({"kind": "terminal", "call": "mxv restore triage --from-origin"}),
        "{document}"
    );
    assert!(!Path::new(&mirror).exists(), "the refusal made a mirror");
    assert!(!setup.workspace().exists());
    let (exit, restored) = setup.run(&["restore", "triage", "--from-origin", "--yes"]);
    assert_eq!(exit, 0, "{restored}");
    assert_eq!(setup.head(), head);
    let (_, listed) = setup.run(&["list", "--archived"]);
    assert_eq!(listed["data"].as_array().unwrap().len(), 0);
}

#[test]
fn restore_from_origin_over_ssh_that_would_prompt_warns_and_restores_from_the_mirror() {
    let setup = Setup::new();
    let ssh = fake_ssh(&setup.root(), &setup.root().join("origin.git"));
    git(
        &setup.checkout(),
        &["remote", "set-url", "origin", SSH_ORIGIN],
    );
    let head = setup.head();
    setup.archive();
    let started = std::time::Instant::now();
    let (exit, restored) = Setup::finished(
        setup
            .command(&setup.root())
            .env("GIT_SSH_COMMAND", ssh.command("unknown")),
        &["restore", "triage", "--from-origin", "--yes"],
    );
    assert!(
        started.elapsed() < std::time::Duration::from_secs(30),
        "{:?}",
        started.elapsed()
    );
    assert_eq!(exit, 0, "{restored}\n{}", ssh.logged());
    let printed = restored.to_string();
    assert!(
        printed.contains("starts from what its mirror last fetched"),
        "{printed}"
    );
    assert!(printed.contains("example.invalid"), "{printed}");
    assert!(
        printed.contains("Host key verification failed."),
        "{printed}"
    );
    assert!(ssh.logged().contains("args: unknown "), "{}", ssh.logged());
    assert_eq!(setup.head(), head);
}

#[test]
fn an_unborn_head_refuses_with_the_code_of_a_checkout_that_cannot_be_read() {
    let setup = Setup::new();
    git(
        &setup.checkout(),
        &["switch", "--quiet", "--orphan", "empty"],
    );
    let (exit, document) = setup.run(&["archive", "-w", "triage", "--yes"]);
    assert_eq!(exit, 1, "{document}");
    assert_eq!(
        document["code"], "mxv::archive::checkout_unusable",
        "{document}"
    );
}

#[test]
fn force_lists_a_path_that_only_the_repository_manifest_makes_disposable_as_lost() {
    let setup = Setup::new();
    setup.declare_manifest_disposable();
    let (exit, document) = setup.run(&["archive", "-w", "triage", "--yes", "--force"]);
    assert_eq!(exit, 0, "{document}");
    let lost = document["data"]["lost"].to_string();
    assert!(lost.contains("cache-dir"), "{document}");
}

/// A run of mxv that waits at its question in a terminal, which the
/// `script` program provides, because mxv asks only a terminal.
struct Prompted {
    #[expect(
        clippy::disallowed_types,
        reason = "the test talks to the terminal program while it runs, which the snapshot harness cannot do"
    )]
    child: std::process::Child,
    stdin: ChildStdin,
    stdout: ChildStdout,
    /// What the terminal showed up to the end of the question.
    question: String,
}

impl Prompted {
    /// Starts `mxv archive -w triage` with `flags`, and returns once the
    /// question is on the terminal.
    fn start(setup: &Setup, flags: &[&str]) -> Self {
        Self::of(setup, &[&["archive", "-w", "triage"], flags].concat())
    }

    /// Starts mxv with `args` and `--json`, and returns once the question
    /// is on the terminal.
    fn of(setup: &Setup, args: &[&str]) -> Self {
        let mut words = vec![env!("CARGO_BIN_EXE_mxv")];
        words.extend(args);
        words.push("--json");
        let line = words.join(" ");
        let args: Vec<&str> = if cfg!(target_os = "macos") {
            ["-q", "/dev/null"].into_iter().chain(words).collect()
        } else {
            vec!["-q", "-c", line.as_str(), "/dev/null"]
        };
        #[expect(
            clippy::disallowed_methods,
            reason = "the test starts mxv in a terminal, which the snapshot harness cannot make"
        )]
        let mut child = std::process::Command::new("script")
            .args(args)
            .env_clear()
            .envs(setup.variables())
            .current_dir(setup.root())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let stdin = child.stdin.take().unwrap();
        let mut stdout = child.stdout.take().unwrap();
        let mut shown = Vec::new();
        let mut chunk = [0; 4096];
        while !String::from_utf8_lossy(&shown).contains("[y/N]") {
            let count = stdout.read(&mut chunk).unwrap();
            assert_ne!(
                count,
                0,
                "mxv ended before it asked: {}",
                String::from_utf8_lossy(&shown)
            );
            shown.extend_from_slice(&chunk[..count]);
        }
        Self {
            child,
            stdin,
            stdout,
            question: String::from_utf8_lossy(&shown).into_owned(),
        }
    }

    /// Answers the question, waits for the end of the run, and returns what
    /// the terminal showed after the question.
    fn answer(mut self, answer: &str) -> String {
        writeln!(self.stdin, "{answer}").unwrap();
        let mut shown = Vec::new();
        self.stdout.read_to_end(&mut shown).unwrap();
        drop(self.stdin);
        self.child.wait().unwrap();
        String::from_utf8_lossy(&shown).into_owned()
    }
}

#[test]
fn a_process_that_starts_while_the_question_waits_refuses_the_archive() {
    let setup = Setup::new();
    setup.install_hook();
    let prompted = Prompted::start(&setup, &[]);
    #[expect(
        clippy::disallowed_methods,
        reason = "the test starts a process outside mxv whose working directory is in the workspace"
    )]
    let mut outsider = std::process::Command::new("sleep")
        .arg("30")
        .current_dir(setup.checkout())
        .spawn()
        .unwrap();
    let shown = prompted.answer("y");
    outsider.kill().unwrap();
    outsider.wait().unwrap();
    assert!(shown.contains("mxv::archive::in_use"), "{shown}");
    assert!(setup.checkout().is_dir(), "{shown}");
}

#[test]
fn the_question_names_each_checkout_whose_uncommitted_work_it_keeps() {
    let setup = Setup::new();
    write(&setup.checkout().join("draft.txt"), "draft\n");
    let head = setup.head();
    setup.install_hook();
    let prompted = Prompted::start(&setup, &[]);
    let question = prompted.question.clone();
    prompted.answer("n");
    assert!(
        question.contains("  the uncommitted work of \"app\""),
        "{question}"
    );
    assert_eq!(setup.head(), head, "a declined archive commits nothing");
    assert!(setup.checkout().join("draft.txt").is_file());
}

#[test]
fn a_dry_run_names_what_the_archive_keeps_and_the_restore_names_what_it_put_back() {
    let setup = Setup::new();
    let checkout = setup.checkout();
    write(&checkout.join("stashed.txt"), "stash\n");
    git(&checkout, &["add", "stashed.txt"]);
    git(&checkout, &["stash", "--quiet"]);
    git(&checkout, &["branch", "spike-cache"]);
    write(&checkout.join("draft.txt"), "draft\n");
    setup.ignore_env();
    write(&checkout.join("target/debug/built"), "built\n");
    let output = setup
        .command(&setup.root())
        .args(["archive", "-w", "triage", "--dry-run"])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{text}");
    for line in [
        "mxv would keep the untracked file \"app/draft.txt\" with the uncommitted work.",
        "mxv would keep 1 stash of \"app\".",
        "mxv would keep the local branch \"spike-cache\" of \"app\".",
        "mxv would delete the disposable directory \"app/target/\" (",
    ] {
        assert!(text.contains(line), "{line}\n{text}");
    }
    setup.archive();
    let output = setup
        .command(&setup.root())
        .args(["restore", "triage", "--yes"])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{text}");
    for line in [
        "mxv put back the uncommitted work of \"app\": 1 untracked file.",
        "mxv put back 1 stash of \"app\".",
        "mxv put back the local branch \"spike-cache\" of \"app\".",
    ] {
        assert!(text.contains(line), "{line}\n{text}");
    }
}

#[test]
fn the_pin_of_a_clone_is_written_with_its_reference_synced() {
    let setup = Setup::new();
    setup.commit_locally();
    let trace = setup.root().join("trace.json");
    let output = setup
        .command(&setup.root())
        .args(["archive", "-w", "triage", "--yes", "--json"])
        .env("GIT_TRACE2_EVENT", trace.display().to_string())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
    let events: Vec<Value> = fs::read_to_string(&trace)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let writer = events
        .iter()
        .find(|event| {
            event["event"] == "start" && event["argv"].to_string().contains(":refs/mxv/archives/")
        })
        .expect("git's trace names the command that wrote the pin");
    assert!(
        events
            .iter()
            .any(|event| event["sid"] == writer["sid"] && event["category"] == "fsync"),
        "the command that wrote the pin synced nothing: {writer}"
    );
}

#[test]
fn the_objects_of_uncommitted_work_are_written_with_git_syncing_them() {
    let setup = Setup::new();
    write(&setup.checkout().join("draft.txt"), "draft\n");
    let trace = setup.root().join("trace.json");
    let output = setup
        .command(&setup.root())
        .args(["archive", "-w", "triage", "--yes", "--json"])
        .env("GIT_TRACE2_EVENT", trace.display().to_string())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
    let writers: Vec<Value> = fs::read_to_string(&trace)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .filter(|event| {
            let argv = event["argv"].to_string();
            event["event"] == "start"
                && (argv.contains("\"write-tree\"")
                    || argv.contains("\"commit-tree\"")
                    || argv.contains("\"add\",\"--all\""))
        })
        .collect();
    assert!(
        writers
            .iter()
            .any(|event| event["argv"].to_string().contains("\"commit-tree\"")),
        "no commit-tree in the trace"
    );
    for event in &writers {
        assert!(
            event["argv"]
                .to_string()
                .contains("core.fsync=reference,loose-object"),
            "a command that writes objects runs without syncing them: {}",
            event["argv"]
        );
    }
}

#[test]
fn a_restore_replaces_a_taken_port_from_the_configured_range_in_a_dry_run_and_a_real_run() {
    let setup = Setup::new();
    setup.archive();
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let held = listener.local_addr().unwrap().port();
    write(
        &setup.root().join("config/mxv/config.toml"),
        "ports_range = [31000, 31050]\n",
    );
    let path = setup.root().join("state/mxv/archives/triage/archive.json");
    let record = fs::read_to_string(&path).unwrap().replace(
        "\"version\": 3,",
        &format!("\"version\": 3,\n  \"ports\": {{ \"web\": {held} }},"),
    );
    write(&path, &record);
    for args in [
        ["restore", "triage", "--dry-run"].as_slice(),
        ["restore", "triage", "--yes"].as_slice(),
    ] {
        let (exit, document) = setup.run(args);
        assert_eq!(exit, 0, "{document}");
        let port = document["data"]["ports"][0]["to"]
            .as_u64()
            .unwrap_or_else(|| panic!("{document}"));
        assert!((31000..=31050).contains(&port), "{document}");
    }
}

impl Setup {
    /// Plants a legacy moved-aside archive directory `.<name>.<id>`, as an
    /// earlier version of `mxv repair` left it, and returns that directory.
    fn move_archive_aside(&self) -> PathBuf {
        self.archive();
        self.mark("retired");
        self.delete_pins();
        let record: Value =
            serde_json::from_str(&fs::read_to_string(self.archive_record("triage")).unwrap())
                .unwrap();
        let id = record["id"].as_str().unwrap();
        let src = self.root().join("state/mxv/archives/triage");
        let aside = self
            .root()
            .join("state/mxv/archives")
            .join(format!(".triage.{id}"));
        fs::rename(&src, &aside).unwrap();
        assert!(aside.exists());
        aside
    }
}

/// Returns the rows of `mxv repair --orphans` in `document`.
fn orphan_rows(document: &Value) -> &Vec<Value> {
    document["data"]["orphans"]
        .as_array()
        .unwrap_or_else(|| panic!("{document}"))
}

/// Returns the row of `document` whose kind is `kind`.
fn orphan_row<'a>(document: &'a Value, kind: &str) -> &'a Value {
    orphan_rows(document)
        .iter()
        .find(|row| row["kind"] == kind)
        .unwrap_or_else(|| panic!("no {kind} row: {document}"))
}

/// Returns every path below `dir` with its contents, in path order.
fn tree(dir: &Path) -> Vec<(PathBuf, Option<Vec<u8>>)> {
    let mut found = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(path) = stack.pop() {
        if path.is_dir() && !path.is_symlink() {
            for entry in fs::read_dir(&path).unwrap() {
                stack.push(entry.unwrap().path());
            }
            found.push((path, None));
        } else {
            let bytes = fs::read(&path).ok();
            found.push((path, bytes));
        }
    }
    found.sort();
    found
}

#[test]
fn an_archive_moved_aside_by_repair_is_kept_by_orphans_until_delete_aside() {
    let setup = Setup::new();
    let aside = setup.move_archive_aside();

    for args in [
        &["repair", "--orphans"][..],
        &["repair", "--orphans", "--yes"],
    ] {
        let (exit, document) = setup.run(args);
        assert_eq!(exit, 0, "{document}");
        assert_eq!(document["data"]["state"], "unchanged", "{document}");
        let row = orphan_row(&document, "moved_aside");
        assert_eq!(row["state"], "kept", "{document}");
        assert_eq!(row["path"], aside.display().to_string());
        assert!(row["size"].as_u64().unwrap() > 0, "{document}");
        assert!(
            row["reasons"].to_string().contains("--delete-aside"),
            "{document}"
        );
        assert!(aside.exists());
    }

    let (exit, document) = setup.run(&["repair", "--orphans", "--delete-aside", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(document["data"]["state"], "swept", "{document}");
    assert_eq!(orphan_row(&document, "moved_aside")["state"], "deleted");
    assert!(!aside.exists(), "{document}");

    let (exit, document) = setup.run(&["repair", "--orphans", "--delete-aside", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(document["data"]["state"], "unchanged", "{document}");
    assert!(orphan_rows(&document).is_empty(), "{document}");
}

#[test]
fn repair_orphans_lists_and_dry_runs_without_writing_anything() {
    let setup = Setup::new();
    setup.move_archive_aside();
    let archives = setup.root().join("state/mxv/archives");
    let before = tree(&archives);

    let (exit, document) = setup.run(&["repair", "--orphans"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(orphan_rows(&document).len(), 1, "{document}");
    let (exit, document) = setup.run(&[
        "repair",
        "--orphans",
        "--delete-aside",
        "--dry-run",
        "--yes",
    ]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(document["data"]["state"], "would_sweep", "{document}");
    assert_eq!(orphan_rows(&document).len(), 1, "{document}");
    for row in orphan_rows(&document) {
        assert_eq!(row["state"], "would_delete", "{document}");
    }
    assert_eq!(tree(&archives), before);
}

#[test]
fn repair_orphans_refuses_and_deletes_nothing_while_an_archive_record_cannot_be_read() {
    let setup = Setup::new();
    let aside = setup.move_archive_aside();
    write(&setup.archive_record("other"), "not a record\n");

    let (exit, document) = setup.run(&["repair", "--orphans", "--delete-aside", "--yes"]);
    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["code"], "mxv::record::corrupt", "{document}");
    assert!(aside.exists());
}

#[test]
fn repair_orphans_refuses_while_a_moved_aside_record_cannot_be_read() {
    let setup = Setup::new();
    let aside = setup.move_archive_aside();
    write(&aside.join("archive.json"), "not a record\n");

    let (exit, document) = setup.run(&["repair", "--orphans", "--delete-aside", "--yes"]);
    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["code"], "mxv::record::corrupt", "{document}");
    assert!(aside.exists());
}

#[test]
fn a_hidden_directory_without_its_own_record_is_kept_by_orphans_and_never_deleted() {
    let setup = Setup::new();
    let aside = setup.move_archive_aside();
    let archives = aside.parent().unwrap();
    let empty = archives.join(".notes.0123456789abcdef0123456789abcdef");
    write(&empty.join("notes.md"), "mine\n");
    let other = archives.join(".elsewhere.0123456789abcdef0123456789abcdef");
    write(
        &other.join("archive.json"),
        &fs::read_to_string(aside.join("archive.json")).unwrap(),
    );

    let (exit, document) = setup.run(&["repair", "--orphans", "--delete-aside", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(orphan_rows(&document).len(), 3, "{document}");
    assert_eq!(
        orphan_row(&document, "moved_aside")["path"],
        aside.display().to_string()
    );
    let unrecorded: Vec<&Value> = orphan_rows(&document)
        .iter()
        .filter(|row| row["kind"] == "unrecorded")
        .collect();
    let paths: Vec<&str> = unrecorded
        .iter()
        .map(|row| row["path"].as_str().unwrap())
        .collect();
    assert_eq!(
        paths,
        [other.to_str().unwrap(), empty.to_str().unwrap()],
        "{document}"
    );
    for row in unrecorded {
        assert_eq!(row["state"], "kept", "{document}");
        let reason = row["reasons"][0].as_str().unwrap();
        assert!(reason.contains("mxv never deletes it"), "{document}");
    }
    assert!(!aside.exists(), "{document}");
    assert!(empty.join("notes.md").exists(), "{document}");
    assert!(other.join("archive.json").exists(), "{document}");
}

#[test]
fn a_moved_aside_archive_whose_legacy_data_cannot_be_deleted_names_its_deleted_directory() {
    use std::os::unix::fs::PermissionsExt as _;

    let setup = Setup::new();
    let aside = setup.move_archive_aside();
    let record: Value =
        serde_json::from_str(&fs::read_to_string(aside.join("archive.json")).unwrap()).unwrap();
    let id = record["id"].as_str().unwrap();
    let data = setup.root().join("data/mxv/archives").join(id);
    write(&data.join("ignored.tar"), "legacy\n");
    // The archive's directory is deleted first, and then its legacy data
    // directory, which keeps its file.
    fs::set_permissions(&data, fs::Permissions::from_mode(0o555)).unwrap();

    let (exit, document) = setup.run(&["repair", "--orphans", "--delete-aside", "--yes"]);
    fs::set_permissions(&data, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(exit, 1, "{document}");
    let row = orphan_row(&document, "moved_aside");
    assert_eq!(row["state"], "partly_deleted", "{document}");
    assert_eq!(
        row["deleted"],
        serde_json::json!([aside.display().to_string()]),
        "{document}"
    );
    assert_eq!(
        document["failures"][0]["code"], "mxv::file::unwritable",
        "{document}"
    );
    assert!(!aside.exists() && data.exists(), "{document}");
}

impl Setup {
    /// Starts a process in the workspace `triage` that writes its pid to
    /// `pid` in the checkout, and returns the workspace's stable id.
    fn start_process(&self) -> String {
        write(
            &self.checkout().join("mxv.toml"),
            "[processes.web]\nargv = [\"sh\", \"-c\", \"echo $$ > pid; echo ready; exec sleep 60\"]\nready = { log = \"^ready\", timeout_seconds = 20 }\n",
        );
        let (exit, document) = self.run(&["up", "-w", "triage"]);
        assert_eq!(exit, 0, "{document}");
        let record: Value =
            serde_json::from_str(&fs::read_to_string(self.workspace_record()).unwrap()).unwrap();
        record["id"].as_str().unwrap().to_owned()
    }

    /// Returns the path of the record of the workspace `triage`.
    fn workspace_record(&self) -> PathBuf {
        self.root().join("state/mxv/workspaces/triage.json")
    }
}

/// Reports whether a process with the pid `pid` runs.
fn runs(pid: &str) -> bool {
    Command::new("kill")
        .args(["-0", pid])
        .env("PATH", PATH)
        .output()
        .is_ok_and(|output| output.status.success())
}

#[test]
fn run_files_left_by_a_stopped_remove_are_forgotten_by_mxv_repair_orphans() {
    let setup = Setup::new();
    let id = setup.start_process();
    let pid = fs::read_to_string(setup.checkout().join("pid"))
        .unwrap()
        .trim()
        .to_owned();
    assert!(runs(&pid));
    let record = setup
        .root()
        .join("state/mxv/phase/runs")
        .join(format!("{id}.json"));
    let logs = setup.root().join("state/mxv/phase/logs").join(&id);
    let files = setup.root().join("state/mxv/runs/triage");
    assert!(record.exists() && logs.exists() && files.exists());
    // A removal killed after it deleted the record leaves the process, the
    // run record, the logs and the run files, with nothing that names
    // them.
    fs::remove_file(setup.workspace_record()).unwrap();

    let (exit, document) = setup.run(&["repair", "--orphans", "--dry-run"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(document["data"]["state"], "would_sweep", "{document}");
    assert_eq!(orphan_row(&document, "run_files")["name"], "triage");
    assert_eq!(orphan_row(&document, "run_record")["id"], id.as_str());
    assert!(runs(&pid) && record.exists() && logs.exists() && files.exists());

    let (exit, document) = setup.run(&["repair", "--orphans", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(document["data"]["state"], "swept", "{document}");
    assert_eq!(orphan_row(&document, "run_files")["state"], "deleted");
    assert_eq!(orphan_row(&document, "run_record")["state"], "deleted");
    assert!(!runs(&pid), "{document}");
    assert!(!record.exists() && !logs.exists() && !files.exists());

    let (exit, document) = setup.run(&["repair", "--orphans", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(document["data"]["state"], "unchanged", "{document}");
    assert!(orphan_rows(&document).is_empty(), "{document}");
}

#[test]
fn a_run_record_that_phase_keeps_is_kept_by_orphans_with_its_reason() {
    let setup = Setup::new();
    let id = setup.start_process();
    let pid = fs::read_to_string(setup.checkout().join("pid"))
        .unwrap()
        .trim()
        .to_owned();
    let record = setup
        .root()
        .join("state/mxv/phase/runs")
        .join(format!("{id}.json"));
    let logs = setup.root().join("state/mxv/phase/logs").join(&id);
    let original = fs::read_to_string(&record).unwrap();
    // phase never signals group 1, so it cannot stop an entry that names
    // it and keeps the entry in its record.
    let mut planted: Value = serde_json::from_str(&original).unwrap();
    set_groups(&mut planted, 1);
    write(&record, &serde_json::to_string_pretty(&planted).unwrap());
    fs::remove_file(setup.workspace_record()).unwrap();

    let (exit, document) = setup.run(&["repair", "--orphans", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    let row = orphan_row(&document, "run_record");
    assert_eq!(row["state"], "kept", "{document}");
    let reasons = row["reasons"].to_string();
    assert!(reasons.contains("phase cannot tell whether"), "{document}");
    assert!(record.exists() && logs.exists(), "{document}");
    assert!(runs(&pid), "{document}");

    // The person stops the process, here by putting the record back so
    // that phase can, and the next sweep deletes the record and the logs.
    write(&record, &original);
    let (exit, document) = setup.run(&["repair", "--orphans", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(orphan_row(&document, "run_record")["state"], "deleted");
    assert!(
        !runs(&pid) && !record.exists() && !logs.exists(),
        "{document}"
    );
}

/// Sets every `group` field below `value` to `group`.
fn set_groups(value: &mut Value, group: u64) {
    match value {
        Value::Object(fields) => {
            for (key, field) in fields.iter_mut() {
                if key == "group" && field.is_number() {
                    *field = Value::from(group);
                } else {
                    set_groups(field, group);
                }
            }
        }
        Value::Array(items) => items.iter_mut().for_each(|item| set_groups(item, group)),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => {}
    }
}

/// Sets the state of the record of the workspace `triage` to `state`, as
/// a `mxv new` that stopped before its last write leaves `creating`.
fn set_state(setup: &Setup, state: &str) {
    let path = setup.root().join("state/mxv/workspaces/triage.json");
    let mut record: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    record["state"] = Value::from(state);
    write(&path, &serde_json::to_string_pretty(&record).unwrap());
}

#[test]
fn an_archive_refuses_a_workspace_that_mxv_new_did_not_finish_and_names_mxv_remove() {
    let setup = Setup::new();
    set_state(&setup, "creating");
    for args in [
        &["archive", "-w", "triage", "--yes"][..],
        &["archive", "-w", "triage", "--dry-run"][..],
    ] {
        let (exit, document) = setup.run(args);
        assert_eq!(exit, 1, "{args:?}: {document}");
        assert_eq!(document["code"], "mxv::workspace::creating", "{document}");
        assert!(
            document.to_string().contains("mxv remove triage"),
            "{document}"
        );
    }
    assert!(setup.checkout().exists());
}

#[test]
fn an_archive_of_a_live_workspace_runs() {
    let setup = Setup::new();
    set_state(&setup, "live");
    setup.archive();
    assert!(!setup.checkout().exists());
}

/// Returns the recovery text of `document`, a failure.
fn recovery(document: &Value) -> String {
    document["recovery"].to_string()
}

#[test]
fn remove_archived_reports_archive_changed_when_the_archive_was_replaced() {
    let setup = Setup::new();
    setup.archive();
    let state = setup.root().join("state/mxv");
    let record = state.join("archives/triage/archive.json");
    let prompted = Prompted::of(&setup, &["remove", "--archived", "triage"]);
    // A new archive takes the name while the question is open, which has
    // another id.
    let mut replaced: Value = serde_json::from_str(&fs::read_to_string(&record).unwrap()).unwrap();
    let replaced_id: String = replaced["id"].as_str().unwrap().chars().rev().collect();
    replaced["id"] = Value::from(replaced_id.clone());
    write(&record, &serde_json::to_string_pretty(&replaced).unwrap());

    let shown = prompted.answer("y");

    assert!(shown.contains("mxv::archive::changed"), "{shown}");
    assert!(
        shown.contains("\"call\":\"mxv remove --archived triage --dry-run\""),
        "{shown}"
    );
    let kept: Value = serde_json::from_str(&fs::read_to_string(&record).unwrap()).unwrap();
    assert_eq!(kept["state"], "archived", "{kept}");
    assert_eq!(kept["id"], replaced_id.as_str(), "{kept}");
    let (exit, document) = setup.run(&["remove", "--archived", "triage", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    assert!(!record.exists());
}

#[test]
fn an_archive_refuses_a_unit_that_started_after_the_question_and_mxv_up_runs_meanwhile() {
    let setup = Setup::new();
    write(
        &setup.checkout().join("mxv.toml"),
        "[processes.sleeper]\nargv = [\"sh\", \"-c\", \"exec sleep 600\"]\n",
    );
    setup.install_hook();
    let prompted = Prompted::start(&setup, &[]);
    // The archive holds no lock while its question is open, so `up` starts
    // the unit instead of failing busy.
    let (exit, document) = setup.run(&["up", "-w", "triage"]);
    assert_eq!(exit, 0, "{document}");

    let shown = prompted.answer("y");
    let (_, status) = setup.run(&["status", "-w", "triage"]);
    let _ = setup.run(&["down", "-w", "triage"]);

    assert!(shown.contains("mxv::archive::changed"), "{shown}");
    assert_eq!(status["data"][0]["state"], "running", "{status}");
    assert!(setup.checkout().is_dir());
    setup.archive();
}

#[test]
fn a_plain_archive_whose_workspace_changed_while_it_asked_can_run_again() {
    let setup = Setup::new();
    setup.install_hook();
    let prompted = Prompted::start(&setup, &[]);
    let (exit, document) = setup.run(&["remove", "triage", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    let (exit, document) = setup.run(&["new", "triage", "--repo", "app"]);
    assert_eq!(exit, 0, "{document}");

    let shown = prompted.answer("y");

    assert!(shown.contains("mxv::archive::changed"), "{shown}");
    // The caller gave no flag that can lose work, so the step is the command.
    assert!(
        shown.contains(
            "\"repair\":\"look at the workspace as it now stands\",\"then\":{\"kind\":\"retry\"}"
        ),
        "{shown}"
    );
    assert!(!shown.contains("alternatives"), "{shown}");
    setup.archive();
}

#[test]
fn a_restore_of_an_archive_whose_origin_has_a_query_refuses_before_any_clone() {
    let setup = Setup::new();
    setup.archive();
    let path = setup.root().join("state/mxv/archives/triage/archive.json");
    let whole = fs::read_to_string(&path).unwrap();
    let mut record: Value = serde_json::from_str(&whole).unwrap();
    assert!(record["checkouts"][0]["mirror"].is_string(), "{record}");
    record["checkouts"][0]["origin"] = Value::from("https://example.invalid/acme/app?token=s3cret");
    let older = serde_json::to_string_pretty(&record).unwrap();
    write(&path, &older);
    let (exit, document) = setup.run(&["restore", "triage", "--yes"]);
    assert_eq!(exit, 1, "{document}");
    assert_eq!(
        document["code"], "mxv::archive::origin_refused",
        "{document}"
    );
    assert!(!document.to_string().contains("s3cret"), "{document}");
    let output = setup
        .command(&setup.root())
        .args(["restore", "triage", "--yes"])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{stderr}");
    assert!(
        stderr.contains("error: the archive of triage records an origin with a query or a fragment, which mxv does not fetch from, so restore made nothing"),
        "{stderr}"
    );
    assert!(
        stderr.contains("code:  mxv::archive::origin_refused"),
        "{stderr}"
    );
    assert!(!stderr.contains("s3cret"), "{stderr}");
    assert!(
        stderr.contains("to a URL without the query and fragment"),
        "{stderr}"
    );
    assert!(!setup.workspace().exists());
    assert_eq!(fs::read_to_string(&path).unwrap(), older);
    for (origin, fault, says) in [
        (
            "https://someone:s3cret@example.invalid/acme/app",
            "records an origin that holds a user name or a password, which mxv does not fetch from, so restore made nothing",
            "to a URL without the user name and password",
        ),
        (
            "op://acme-vault/s3cret/field",
            "records an origin whose scheme mxv does not fetch from, so restore made nothing",
            "to an ssh, git, http or https URL or a path on this machine",
        ),
        (
            "https://gitea.b\u{fc}cher.example/acme/s3cret",
            "records an origin whose host mxv does not take: a host name must use ASCII letters, digits or `._+-`, and an IPv6 address must be in brackets and have no zone, so restore made nothing",
            "to a URL with its host in ASCII form, such as xn--bcher-kva.example, or with a host name in place of an IPv6 address with a zone",
        ),
        (
            "https://example.invalid:99999/acme/s3cret",
            "records an origin whose port is not a number from 0 to 65535, so restore made nothing",
            "to a URL whose port is a number from 0 to 65535",
        ),
    ] {
        record["checkouts"][0]["origin"] = Value::from(origin);
        write(&path, &serde_json::to_string_pretty(&record).unwrap());
        let (exit, document) = setup.run(&["restore", "triage", "--yes"]);
        assert_eq!(exit, 1, "{document}");
        assert_eq!(
            document["code"], "mxv::archive::origin_refused",
            "{document}"
        );
        let message = document["message"].as_str().unwrap();
        assert!(message.contains(fault), "{origin}: {message}");
        let hint = recovery(&document);
        assert!(hint.contains(says), "{origin}: {hint}");
        assert!(!hint.contains('\u{fc}'), "{origin}: {hint}");
        assert!(!hint.contains("without the query"), "{origin}: {hint}");
        assert!(!document.to_string().contains("s3cret"), "{document}");
        assert!(!setup.workspace().exists());
    }
    write(&path, &whole);
    let (exit, document) = setup.run(&["restore", "triage", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    assert!(setup.checkout().is_dir());
}

/// The most git processes that mxv itself starts for the archive of one clean
/// clone. An archive reads the checkout five times, and each reading asks git
/// afresh. A change that adds a read raises this number on purpose.
const MOST_GIT_PROCESSES: usize = 240;

#[test]
fn an_archive_of_one_checkout_starts_no_more_git_processes_than_its_limit() {
    let setup = Setup::new();
    // Without a file, git has no attributes to look up.
    write(&setup.checkout().join("kept.txt"), "kept\n");
    git(&setup.checkout(), &["add", "kept.txt"]);
    git(
        &setup.checkout(),
        &["commit", "--quiet", "-m", "Add a file"],
    );
    let trace = setup.root().join("trace.json");
    let output = setup
        .command(&setup.root())
        .args(["archive", "-w", "triage", "--yes", "--json"])
        .env("GIT_TRACE2_EVENT", trace.display().to_string())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
    let trace = fs::read_to_string(&trace).unwrap();
    // A git that another git started has the id of its parent before its own.
    let started = trace
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .filter(|event| event["event"] == "start" && !event["sid"].as_str().unwrap().contains('/'))
        .count();
    assert!(started > 0, "the trace names no git process");
    assert!(
        started <= MOST_GIT_PROCESSES,
        "the archive started {started} git processes"
    );
}
