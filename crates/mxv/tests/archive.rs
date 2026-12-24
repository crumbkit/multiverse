//! End-to-end tests of `mxv archive`, `mxv restore`, `mxv list --archived`
//! and `mxv remove --archived`. Each test builds a repository in a temporary
//! directory and runs the built `mxv` binary there.

#![cfg(test)]
#![expect(
    clippy::disallowed_methods,
    reason = "the tests read the real clock and the files and directories that they and the code under test write"
)]

#[path = "support/grants.rs"]
mod grants;
#[path = "support/ssh.rs"]
mod ssh;
#[path = "support/git.rs"]
mod support;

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
        grants::before(&self.root().join("state/mxv"), args);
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

    /// Commits work in the checkout after a restore brought it back, and
    /// returns the commit.
    fn commit_locally_again(&self) -> String {
        write(&self.checkout().join("later.txt"), "later\n");
        git(&self.checkout(), &["add", "later.txt"]);
        git(&self.checkout(), &["commit", "--quiet", "-m", "Later"]);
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

    /// Returns the path of the tar that holds the ignored files of the
    /// archive `triage`.
    fn ignored_tar(&self) -> PathBuf {
        let path = self.root().join("state/mxv/archives/triage/archive.json");
        let record: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        let id = record["id"].as_str().unwrap();
        self.root()
            .join("data/mxv/archives")
            .join(id)
            .join("ignored.tar")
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

/// Returns 16 hex digits of the 64-bit FNV-1a hash of `text`, which phase
/// puts in the name of each docker volume of the workspace whose stable id
/// is `text`.
fn volume_hash(text: &str) -> String {
    const OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0000_0100_0000_01b3;
    let hash = text.bytes().fold(OFFSET, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(PRIME)
    });
    format!("{hash:016x}")
}

/// Waits until `path` exists, and fails when `finished` reports first
/// that the command which should create it has ended.
fn wait_for_file(path: &Path, finished: impl Fn() -> bool) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(25);
    while !path.exists() {
        assert!(!finished(), "the command ended before {}", path.display());
        assert!(
            std::time::Instant::now() < deadline,
            "{} never appeared",
            path.display()
        );
        std::thread::yield_now();
    }
}

/// Writes the file that lets the fake docker's `volume rm` return, when it
/// drops. A test that panics while the fake blocks then still ends, because
/// `std::thread::scope` waits for the blocked archive before it passes the
/// panic on.
struct Release(PathBuf);

impl Drop for Release {
    fn drop(&mut self) {
        write(&self.0, "");
    }
}

#[test]
fn a_second_archive_during_an_archives_volume_deletion_fails_busy_and_then_has_nothing_to_do() {
    let setup = Setup::new();
    let root = setup.root();
    let state = root.join("state/mxv");
    let record: Value =
        serde_json::from_str(&fs::read_to_string(state.join("workspaces/triage.json")).unwrap())
            .unwrap();
    let id = record["id"].as_str().unwrap().to_owned();
    let volume = format!("phase-{}.data", volume_hash(&id));
    let labels = serde_json::json!({
        "mxv.volume": "data",
        "mxv.workspace-id": id,
        "mxv.run-record": state.join(format!("phase/runs/{id}.json")).display().to_string(),
    });
    // The note says that a container of the workspace ran, so the archive
    // asks docker for its volumes.
    write(&state.join("runs/triage/.containers"), "");
    let calls = root.join("docker-calls");
    let blocked = root.join("docker-blocked");
    let release = root.join("docker-release");
    let bin = root.join("fake-bin");
    write(
        &bin.join("docker"),
        &format!(
            "#!/bin/sh\n\
             echo \"$*\" >> '{calls}'\n\
             case \"$1 $2\" in\n\
             'volume ls') echo '{volume}' ;;\n\
             'volume inspect') echo '{labels}' ;;\n\
             'container ls') ;;\n\
             'volume rm')\n\
             : > '{blocked}'\n\
             while [ ! -e '{release}' ]; do sleep 0.1; done\n\
             echo '{volume}' ;;\n\
             *) echo 'the fake docker has no answer' >&2; exit 1 ;;\n\
             esac\n",
            calls = calls.display(),
            blocked = blocked.display(),
            release = release.display(),
        ),
    );
    let made = Command::new("chmod")
        .args(["+x", &bin.join("docker").display().to_string()])
        .env("PATH", PATH)
        .output()
        .unwrap();
    assert!(made.status.success());
    let path = format!("{}:{PATH}", bin.display());
    let archive = |args: &[&str]| {
        let command = setup.command(&root).env("PATH", &path);
        Setup::finished(command, args)
    };
    let first_args = ["archive", "-w", "triage", "--yes", "--delete-volumes"];
    let (first, second) = std::thread::scope(|scope| {
        let first = scope.spawn(|| archive(&first_args));
        let released = Release(release);
        wait_for_file(&blocked, || first.is_finished());
        // The first archive has deleted the run directory and blocks in
        // `docker volume rm` while it holds the lock.
        assert!(!state.join("runs/triage").exists());
        let second = archive(&["archive", "-w", "triage", "--yes"]);
        drop(released);
        (first.join().unwrap(), second)
    });
    let (exit, document) = second;
    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["code"], "mxv::workspace::busy", "{document}");
    let (exit, document) = first;
    assert_eq!(exit, 0, "{document}");
    assert_eq!(document["data"]["state"], "done", "{document}");
    assert_eq!(
        document["data"]["volumes"][0],
        volume.as_str(),
        "{document}"
    );
    let called = fs::read_to_string(&calls).unwrap();
    let verbs: Vec<String> = called
        .lines()
        .map(|line| line.split(' ').take(2).collect::<Vec<_>>().join(" "))
        .collect();
    assert_eq!(
        verbs,
        [
            // The listing before the question, and the listing under the
            // lock, which compares with it.
            "volume ls",
            "volume inspect",
            "volume ls",
            "volume inspect",
            "container ls",
            "volume inspect",
            "volume rm"
        ],
        "{called}"
    );
    let (exit, document) = archive(&["archive", "-w", "triage", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(document["data"]["state"], "unchanged", "{document}");
}

#[test]
fn archive_then_restore_brings_back_the_commit_and_the_branch() {
    let setup = Setup::new();
    let commit = setup.commit_locally();
    let document = setup.archive();
    assert_eq!(document["schema"], "mxv/archive/v2");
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
    assert_eq!(restored["schema"], "mxv/restore/v1");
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
fn an_archive_keeps_an_ignored_env_file_and_restore_writes_it_back() {
    let setup = Setup::new();
    setup.ignore_env();
    let document = setup.archive();
    let kept = &document["data"]["ignored"][0];
    assert_eq!(kept["folder"], "app", "{document}");
    assert_eq!(kept["paths"], serde_json::json!(["app/.env"]), "{document}");
    assert_eq!(kept["bytes"], 9, "{document}");
    let tar = setup.ignored_tar();
    assert!(tar.is_file(), "the archive wrote no tar at {tar:?}");
    let (exit, listed) = setup.run(&["list", "--archived"]);
    assert_eq!(exit, 0, "{listed}");
    assert_eq!(listed["data"][0]["ignored"], 1, "{listed}");
    assert_eq!(listed["data"][0]["ignored_bytes"], 9, "{listed}");
    let (exit, restored) = setup.run(&["restore", "triage", "--yes"]);
    assert_eq!(exit, 0, "{restored}");
    assert_eq!(
        restored["data"]["put_back"][0]["ignored"],
        serde_json::json!(["app/.env"]),
        "{restored}"
    );
    assert_eq!(restored["data"]["lost"], serde_json::json!([]));
    assert_eq!(
        fs::read_to_string(setup.checkout().join(".env")).unwrap(),
        "SECRET=1\n"
    );
    assert!(!tar.exists(), "the restore left the tar at {tar:?}");
}

#[test]
fn a_damaged_tar_refuses_the_restore_with_its_code_and_force_restores_without_the_file() {
    let setup = Setup::new();
    setup.ignore_env();
    setup.archive();
    let tar = setup.ignored_tar();
    let mut bytes = fs::read(&tar).unwrap();
    let secret = bytes
        .windows(8)
        .position(|window| window == b"SECRET=1")
        .expect("the tar holds the bytes of .env");
    bytes[secret + 7] = b'2';
    #[expect(
        clippy::disallowed_methods,
        reason = "the test damages the tar as a failing disk would"
    )]
    fs::write(&tar, &bytes).unwrap();
    let (exit, document) = setup.run(&["restore", "triage", "--yes"]);
    assert_eq!(exit, 1, "{document}");
    assert_eq!(
        document["code"], "mxv::restore::ignored_damaged",
        "{document}"
    );
    let text = document.to_string();
    assert!(text.contains("app/.env"), "{document}");
    assert!(text.contains("mxv restore triage --force"), "{document}");
    assert!(!setup.workspace().exists(), "{document}");
    let (exit, restored) = setup.run(&["restore", "triage", "--yes", "--force"]);
    assert_eq!(exit, 0, "{restored}");
    assert_eq!(
        restored["data"]["lost"],
        serde_json::json!(["app/.env"]),
        "{restored}"
    );
    assert!(setup.checkout().is_dir(), "{restored}");
    assert!(!setup.checkout().join(".env").exists(), "{restored}");
}

#[test]
fn an_ignored_file_over_the_limit_refuses_the_archive_and_names_itself() {
    let setup = Setup::new();
    setup.ignore_env();
    write(
        &setup.root().join("config/mxv/config.toml"),
        "archive_max_file = \"4B\"\n",
    );
    let (exit, document) = setup.run(&["archive", "-w", "triage", "--yes"]);
    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["code"], "mxv::archive::unkeepable", "{document}");
    assert!(
        document.to_string().contains(
            "app: the ignored file \\\".env\\\" is 9 bytes, over archive_max_file (4 bytes). Move it out of the workspace. Only a person decides to delete it."
        ),
        "{document}"
    );
    assert!(setup.checkout().join(".env").is_file());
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
    // `mxv repair` keeps it too, because the archive may hold the only
    // copies of the workspace's files.
    let (_, document) = setup.run(&["repair", "triage", "--yes"]);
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
fn a_workspace_record_written_back_beside_its_finished_archive_keeps_the_archive_through_repair() {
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
    let (_, document) = setup.run(&["repair", "triage", "--yes"]);
    assert!(record.exists(), "{document}");
    assert_eq!(setup.first_pin(), (pin, pinned), "{document}");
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
        grants::before(&self.root().join("state/mxv"), args);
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
fn an_archive_refuses_while_a_name_is_taken_by_another_archive() {
    let setup = Setup::new();
    setup.archive();
    let (exit, document) = setup.run(&["new", "triage", "--repo", "app"]);
    assert_eq!(exit, 0, "{document}");
    let (exit, document) = setup.run(&["archive", "-w", "triage", "--yes"]);
    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["code"], "mxv::archive::name_taken");
    let (exit, document) = setup.run(&["restore", "triage", "--yes"]);
    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["code"], "mxv::restore::name_taken");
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
fn mxv_restore_refuses_an_archive_that_another_host_made_and_names_the_owner() {
    let setup = Setup::new();
    setup.archive();
    let path = setup.root().join("state/mxv/archives/triage/archive.json");
    let record = fs::read_to_string(&path)
        .unwrap()
        .replace("\"version\": 3", "\"version\": 4")
        .replacen(
            "\"id\":",
            "\"host\": {\"profile\": \"example\", \"values\": {\"runner\": \"local\"}},\n  \"id\":",
            1,
        );
    write(&path, &record);
    let (exit, document) = setup.run(&["restore", "triage", "--yes"]);
    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["code"], "mxv::workspace::other_host", "{document}");
    let text = document.to_string();
    assert!(text.contains("example"), "{document}");
    assert_eq!(fs::read_to_string(&path).unwrap(), record);
    assert!(!setup.workspace().exists());
}

#[test]
fn an_unfinished_archive_is_a_degraded_row_that_names_the_command_that_finishes_it() {
    let setup = Setup::new();
    setup.archive();
    setup.mark_retired();
    for args in [&["list"][..], &["list", "--archived"][..]] {
        let (exit, document) = setup.run(args);
        assert_eq!(exit, 1, "{args:?}: {document}");
        assert_eq!(document["total"], 1, "{args:?}: {document}");
        let row = &document["data"][0];
        assert_eq!(row["name"], "triage");
        assert_eq!(row["problem"], "the archive stopped before it finished");
        assert_eq!(row["repair"], "mxv archive -w triage");
    }
    let (exit, document) = setup.run(&["restore", "triage", "--yes"]);
    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["code"], "mxv::restore::unfinished");
    let (exit, document) = setup.run(&["remove", "--archived", "triage", "--yes"]);
    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["code"], "mxv::archive::unfinished");
    let (exit, document) = setup.run(&["archive", "-w", "triage", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    let (exit, document) = setup.run(&["restore", "triage", "--yes"]);
    assert_eq!(exit, 0, "{document}");
}

#[test]
fn an_archive_stopped_after_it_deleted_the_checkout_names_archive_and_not_remove() {
    let setup = Setup::new();
    let workspace = setup.root().join("state/mxv/workspaces/triage.json");
    let kept = fs::read_to_string(&workspace).unwrap();
    setup.archive();
    // A kill after the checkout was deleted and before the workspace record
    // was removed leaves both records, the archive's still retiring.
    write(&workspace, &kept);
    let path = setup.root().join("state/mxv/archives/triage/archive.json");
    let record = fs::read_to_string(&path)
        .unwrap()
        .replace("\"state\": \"archived\"", "\"state\": \"retiring\"");
    write(&path, &record);
    let (exit, document) = setup.run(&["list"]);
    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["total"], 1, "{document}");
    assert_eq!(
        document["data"][0]["path"],
        setup.workspace().display().to_string()
    );
    assert_eq!(document["data"][0]["repair"], "mxv archive -w triage");
    let (exit, document) = setup.run(&["archive", "-w", "triage", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    let (exit, document) = setup.run(&["list"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(document["total"], 0, "{document}");
}

impl Setup {
    /// Returns the path of the archive record of `name`.
    fn archive_record(&self, name: &str) -> PathBuf {
        self.root()
            .join("state/mxv/archives")
            .join(name)
            .join("archive.json")
    }

    /// Marks the archive `triage` as retired, as a run that stopped after
    /// it deleted the workspace's record and before it marked the archive
    /// finished would leave it.
    fn mark_retired(&self) {
        self.mark("retired");
    }

    /// Marks the retired archive `triage` as archived again.
    fn mark_archived(&self) {
        let path = self.archive_record("triage");
        let record = fs::read_to_string(&path)
            .unwrap()
            .replace("\"state\": \"retired\"", "\"state\": \"archived\"");
        write(&path, &record);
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
fn a_retiring_record_with_no_pins_is_never_marked_archived() {
    let setup = Setup::new();
    setup.archive();
    setup.mark_retired();
    setup.delete_pins();
    for args in [&["list"][..], &["list", "--archived"][..]] {
        let (exit, document) = setup.run(args);
        assert_eq!(exit, 1, "{args:?}: {document}");
        let row = &document["data"][0];
        assert_eq!(row["name"], "triage", "{args:?}: {document}");
        assert_eq!(
            row["problem"],
            "the archive stopped before it finished, and its pins are gone"
        );
        assert_eq!(row["repair"], "mxv repair triage");
    }
    let (exit, document) = setup.run(&["archive", "-w", "triage", "--yes"]);
    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["code"], "mxv::archive::pins_gone", "{document}");
    assert!(setup.archive_record("triage").exists());

    let (exit, document) = setup.run(&["repair", "triage", "--dry-run"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(document["data"]["state"], "would_move_aside", "{document}");
    assert!(setup.archive_record("triage").exists());
    let (exit, document) = setup.run(&["repair", "triage"]);
    assert_eq!(exit, 1, "{document}");
    assert_eq!(
        document["code"], "mxv::confirmation::needs_yes",
        "{document}"
    );
    assert!(setup.archive_record("triage").exists());

    let (exit, document) = setup.run(&["repair", "triage", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(document["data"]["state"], "moved_aside", "{document}");
    let kept = PathBuf::from(document["data"]["kept"][0].as_str().unwrap());
    assert!(kept.join("archive.json").exists(), "{document}");
    assert!(!setup.archive_record("triage").exists());
    let (exit, document) = setup.run(&["list", "--archived"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(document["total"], 0, "{document}");
    let (exit, document) = setup.run(&["repair", "triage", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(document["data"]["state"], "unchanged", "{document}");
}

#[test]
fn a_stale_retiring_archive_beside_a_newer_workspace_is_finished_under_a_dated_name() {
    let setup = Setup::new();
    let head = setup.head();
    setup.archive();
    setup.mark_retired();
    let (exit, document) = setup.run(&["new", "triage", "--repo", "app"]);
    assert_eq!(exit, 0, "{document}");
    let (exit, document) = setup.run(&["list"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(document["data"][0]["problem"], "");
    let (exit, document) = setup.run(&["list", "--archived"]);
    assert_eq!(exit, 1, "{document}");
    let row = &document["data"][0];
    assert_eq!(
        row["problem"],
        "an older archive beside a newer workspace triage"
    );
    assert_eq!(row["repair"], "mxv repair triage");

    let (exit, document) = setup.run(&["repair", "triage", "--dry-run"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(document["data"]["state"], "would_finish", "{document}");
    assert!(setup.archive_record("triage").exists());

    let (exit, document) = setup.run(&["repair", "triage", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(document["data"]["state"], "finished", "{document}");
    let dated = document["data"]["archive"].as_str().unwrap().to_owned();
    let date = dated.strip_prefix("triage-").unwrap();
    assert_eq!(date.len(), "2026-11-02".len(), "{dated}");
    assert!(!setup.archive_record("triage").exists());

    let (exit, document) = setup.run(&["list", "--archived"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(document["total"], 1, "{document}");
    assert_eq!(document["data"][0]["name"], dated.as_str());
    let (exit, document) = setup.run(&["restore", &dated, "--yes"]);
    assert_eq!(exit, 0, "{document}");
    let restored = setup.root().join("mxv").join(&dated).join("app");
    assert_eq!(git(&restored, &["rev-parse", "HEAD"]).trim(), head);
    assert!(setup.checkout().join(".git").exists());
}

impl Setup {
    /// Writes a copy of the record of the archive `triage` under its first
    /// dated name, with no other file, as a repair that stopped right after
    /// it wrote the renamed record leaves it, and returns the dated name.
    fn plant_dated_copy(&self) -> String {
        let mut record: Value =
            serde_json::from_str(&fs::read_to_string(self.archive_record("triage")).unwrap())
                .unwrap();
        let days = i64::try_from(record["time"].as_u64().unwrap() / 86_400).unwrap();
        let (year, month, day) = multiverse::phase::calendar::civil_from_days(days);
        let dated = format!("triage-{year:04}-{month:02}-{day:02}");
        let path = PathBuf::from(record["path"].as_str().unwrap()).with_file_name(&dated);
        record["name"] = dated.clone().into();
        record["path"] = path.display().to_string().into();
        for checkout in record["checkouts"].as_array_mut().unwrap() {
            let folder = checkout["folder"].as_str().unwrap().to_owned();
            checkout["path"] = path.join(folder).display().to_string().into();
        }
        let file = self.archive_record(&dated);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        write(&file, &serde_json::to_string_pretty(&record).unwrap());
        dated
    }
}

#[test]
fn a_stopped_rename_with_no_workspace_left_is_finished_by_mxv_repair_of_either_name() {
    for older in [true, false] {
        let setup = Setup::new();
        let head = setup.head();
        setup.archive();
        setup.mark_retired();
        let dated = setup.plant_dated_copy();
        for args in [&["list"][..], &["list", "--archived"][..]] {
            let (exit, document) = setup.run(args);
            assert_eq!(exit, 1, "{args:?}: {document}");
            assert_eq!(document["total"], 2, "{args:?}: {document}");
            for row in document["data"].as_array().unwrap() {
                assert_eq!(
                    row["problem"], "a repair stopped while it moved the archive to its dated name",
                    "{document}"
                );
                assert_eq!(row["repair"], "mxv repair triage", "{document}");
            }
        }
        for name in ["triage", dated.as_str()] {
            let (exit, document) = setup.run(&["archive", "-w", name, "--yes"]);
            assert_eq!(exit, 1, "{name}: {document}");
            assert_eq!(
                document["code"], "mxv::archive::rename_unfinished",
                "{name}: {document}"
            );
        }

        let given = if older { "triage" } else { dated.as_str() };
        let (exit, document) = setup.run(&["repair", given, "--yes"]);
        assert_eq!(exit, 0, "{given}: {document}");
        assert_eq!(document["data"]["state"], "finished", "{document}");
        assert_eq!(document["data"]["older"], "triage", "{document}");
        assert_eq!(document["data"]["archive"], dated.as_str(), "{document}");
        assert!(!setup.archive_record("triage").exists());

        let (exit, document) = setup.run(&["list", "--archived"]);
        assert_eq!(exit, 0, "{document}");
        assert_eq!(document["total"], 1, "{document}");
        assert_eq!(document["data"][0]["name"], dated.as_str());
        let (exit, document) = setup.run(&["restore", &dated, "--yes"]);
        assert_eq!(exit, 0, "{document}");
        let restored = setup.root().join("mxv").join(&dated).join("app");
        assert_eq!(git(&restored, &["rev-parse", "HEAD"]).trim(), head);
    }
}

#[test]
fn a_stopped_rename_beside_a_newer_workspace_is_finished_by_mxv_repair_of_the_dated_name() {
    let setup = Setup::new();
    let head = setup.head();
    setup.archive();
    setup.mark_retired();
    let dated = setup.plant_dated_copy();
    let (exit, document) = setup.run(&["new", "triage", "--repo", "app"]);
    assert_eq!(exit, 0, "{document}");
    let (exit, document) = setup.run(&["list", "--archived"]);
    assert_eq!(exit, 1, "{document}");
    for row in document["data"].as_array().unwrap() {
        assert_eq!(row["repair"], "mxv repair triage", "{document}");
    }

    let (exit, document) = setup.run(&["repair", &dated, "--yes"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(document["data"]["state"], "finished", "{document}");
    assert_eq!(document["data"]["older"], "triage", "{document}");
    assert_eq!(document["data"]["archive"], dated.as_str(), "{document}");
    assert!(!setup.archive_record("triage").exists());
    assert!(setup.checkout().join(".git").exists());

    let (exit, document) = setup.run(&["list", "--archived"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(document["total"], 1, "{document}");
    let (exit, document) = setup.run(&["restore", &dated, "--yes"]);
    assert_eq!(exit, 0, "{document}");
    let restored = setup.root().join("mxv").join(&dated).join("app");
    assert_eq!(git(&restored, &["rev-parse", "HEAD"]).trim(), head);
}

#[test]
fn repair_of_a_name_whose_archive_record_cannot_be_read_returns_the_read_error() {
    let setup = Setup::new();
    setup.archive();
    write(&setup.archive_record("triage"), "not a record\n");
    let (exit, document) = setup.run(&["repair", "triage", "--yes"]);
    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["code"], "mxv::record::corrupt", "{document}");
    assert!(setup.archive_record("triage").exists());
}

#[test]
fn an_older_archive_whose_pins_are_gone_beside_a_newer_workspace_is_moved_aside() {
    let setup = Setup::new();
    setup.archive();
    setup.mark_retired();
    setup.delete_pins();
    let (exit, document) = setup.run(&["new", "triage", "--repo", "app"]);
    assert_eq!(exit, 0, "{document}");
    let (exit, document) = setup.run(&["repair", "triage", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(document["data"]["state"], "moved_aside", "{document}");
    let (exit, document) = setup.run(&["list", "--archived"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(document["total"], 0, "{document}");
    assert!(setup.checkout().join(".git").exists());
}

#[test]
fn a_restore_stopped_before_it_deleted_its_archive_is_finished_by_mxv_repair() {
    let setup = Setup::new();
    setup.archive();
    let path = setup.archive_record("triage");
    let record = fs::read_to_string(&path).unwrap();
    let (exit, document) = setup.run(&["restore", "triage", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    // A kill after the pins were deleted and before the record was leaves
    // the record of the finished archive beside the restored workspace.
    write(&path, &record);
    for args in [&["list"][..], &["list", "--archived"][..]] {
        let (exit, document) = setup.run(args);
        assert_eq!(exit, 1, "{args:?}: {document}");
        assert_eq!(document["total"], 1, "{args:?}: {document}");
        let row = &document["data"][0];
        assert_eq!(
            row["problem"],
            "the restore stopped before it deleted the archive"
        );
        assert_eq!(row["repair"], "mxv repair triage");
    }
    let (exit, document) = setup.run(&["repair", "triage", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(document["data"]["state"], "deleted", "{document}");
    assert!(!path.exists());
    assert!(setup.checkout().join(".git").exists());
    let (exit, document) = setup.run(&["list"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(document["total"], 1, "{document}");
}

impl Setup {
    /// Leaves the archive `triage` as a restore that died after it made the
    /// workspace's directory leaves it: the record holds the mark, and the
    /// directory holds a file that the restore wrote. Returns the directory.
    fn plant_a_stopped_restore(&self) -> PathBuf {
        let path = self.archive_record("triage");
        let mut record: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        record["restoring"] = serde_json::json!({ "directory": true, "agents": true });
        write(&path, &serde_json::to_string_pretty(&record).unwrap());
        let directory = PathBuf::from(record["path"].as_str().unwrap());
        write(&directory.join("AGENTS.md"), "half written\n");
        directory
    }
}

#[test]
fn a_restore_that_died_is_named_by_list_and_undone_by_mxv_repair_and_the_archive_stays_whole() {
    let setup = Setup::new();
    let head = setup.head();
    setup.archive();
    let directory = setup.plant_a_stopped_restore();
    for args in [&["list"][..], &["list", "--archived"][..]] {
        let (exit, document) = setup.run(args);
        assert_eq!(exit, 1, "{args:?}: {document}");
        let row = &document["data"][0];
        assert_eq!(
            row["problem"],
            "the restore stopped before it finished, and left what it made"
        );
        assert_eq!(row["repair"], "mxv repair triage");
    }
    let (exit, document) = setup.run(&["repair", "triage", "--dry-run"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(document["data"]["state"], "would_undo", "{document}");
    assert_eq!(
        document["data"]["directory"],
        directory.display().to_string()
    );
    assert!(directory.join("AGENTS.md").exists());
    let (exit, document) = setup.run(&["repair", "triage", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(document["data"]["state"], "undone", "{document}");
    assert!(!directory.exists());
    let record: Value =
        serde_json::from_str(&fs::read_to_string(setup.archive_record("triage")).unwrap()).unwrap();
    assert!(record.get("restoring").is_none(), "{record}");
    let (exit, document) = setup.run(&["list", "--archived"]);
    assert_eq!(exit, 0, "{document}");
    let (exit, document) = setup.run(&["restore", "triage", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(setup.head(), head);
}

#[test]
fn removing_an_archive_beside_a_stopped_restore_that_holds_the_persons_file_refuses_in_a_dry_run_too()
 {
    let setup = Setup::new();
    setup.archive();
    let directory = setup.plant_a_stopped_restore();
    write(&directory.join("mine.txt"), "mine\n");
    for last in ["--dry-run", "--yes"] {
        let (exit, document) = setup.run(&["remove", "--archived", "triage", last]);
        assert_eq!(exit, 1, "{last}: {document}");
        assert_eq!(
            document["code"], "mxv::restore::stopped_holds_other_files",
            "{last}: {document}"
        );
        assert!(document.to_string().contains("mine.txt"), "{document}");
    }
    assert_eq!(
        fs::read_to_string(directory.join("mine.txt")).unwrap(),
        "mine\n"
    );
    let record: Value =
        serde_json::from_str(&fs::read_to_string(setup.archive_record("triage")).unwrap()).unwrap();
    assert!(record.get("restoring").is_some(), "{record}");
}

#[test]
fn a_restore_after_a_restore_that_died_finishes_instead_of_refusing_with_name_taken() {
    let setup = Setup::new();
    let head = setup.head();
    setup.archive();
    let directory = setup.plant_a_stopped_restore();
    let (exit, document) = setup.run(&["restore", "triage", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    assert_ne!(
        fs::read_to_string(directory.join("AGENTS.md")).unwrap(),
        "half written\n"
    );
    assert_eq!(setup.head(), head);
    assert!(!setup.archive_record("triage").exists());
}

#[test]
fn a_restore_refuses_a_directory_that_the_person_made_even_beside_a_mark_that_covers_none() {
    let setup = Setup::new();
    setup.archive();
    let path = setup.archive_record("triage");
    let mut record: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    record["restoring"] = serde_json::json!({});
    write(&path, &serde_json::to_string_pretty(&record).unwrap());
    let directory = PathBuf::from(record["path"].as_str().unwrap());
    write(&directory.join("mine.txt"), "mine\n");
    let (exit, document) = setup.run(&["restore", "triage", "--yes"]);
    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["code"], "mxv::restore::name_taken", "{document}");
    assert_eq!(
        fs::read_to_string(directory.join("mine.txt")).unwrap(),
        "mine\n"
    );
}

#[test]
fn repair_of_a_name_with_nothing_broken_has_nothing_to_do() {
    let setup = Setup::new();
    for name in ["triage", "missing"] {
        let (exit, document) = setup.run(&["repair", name, "--yes"]);
        assert_eq!(exit, 0, "{name}: {document}");
        assert_eq!(document["data"]["state"], "unchanged", "{name}: {document}");
    }
}

#[test]
fn repair_of_an_unfinished_archive_names_the_command_that_finishes_it() {
    let setup = Setup::new();
    setup.archive();
    setup.mark_retired();
    let (exit, document) = setup.run(&["repair", "triage", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(document["data"]["state"], "unchanged", "{document}");
    assert_eq!(document["data"]["repair"], "mxv archive -w triage");
    assert!(setup.archive_record("triage").exists());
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
        &setup.checkout().join("mxv.toml"),
        "[processes.sleeper]\nargv = [\"sh\", \"-c\", \"exec sleep 600\"]\n",
    );
    let (exit, document) = setup.run(&["up", "-w", "triage"]);
    assert_eq!(exit, 0, "{document}");
    // An archive cannot keep a socket, so it refuses.
    let socket = std::os::unix::net::UnixListener::bind(setup.workspace().join("socket")).unwrap();
    let (exit, document) = setup.run(&["archive", "-w", "triage", "--yes"]);
    drop(socket);
    let (_, status) = setup.run(&["status", "-w", "triage"]);
    let (_, _) = setup.run(&["down", "-w", "triage"]);
    assert_eq!(exit, 1, "{document}");
    assert_eq!(status["data"][0]["state"], "running", "{document} {status}");
}

#[test]
fn removing_an_archive_with_delete_volumes_keeps_it_when_docker_does_not_answer() {
    let setup = Setup::new();
    setup.archive();
    let path = setup.root().join("state/mxv/archives/triage/archive.json");
    let record = fs::read_to_string(&path).unwrap().replacen(
        "\"state\": \"archived\",",
        "\"state\": \"archived\",\n  \"containers_ran\": true,",
        1,
    );
    write(&path, &record);
    let socket = format!("unix://{}", setup.root().join("none.sock").display());
    let output = setup
        .command(&setup.root())
        .args([
            "remove",
            "--archived",
            "triage",
            "--delete-volumes",
            "--yes",
            "--json",
        ])
        .env("DOCKER_HOST", socket)
        .output()
        .unwrap();
    assert_eq!(
        output.status.code(),
        Some(1),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
    let (_, listed) = setup.run(&["list", "--archived"]);
    assert_eq!(listed["data"].as_array().unwrap().len(), 1);
}

#[test]
fn removing_an_archive_with_delete_volumes_refuses_while_a_live_workspace_has_its_id() {
    let setup = Setup::new();
    setup.archive();
    let archives = setup.root().join("state/mxv/archives");
    let path = archives.join("triage/archive.json");
    let record = fs::read_to_string(&path).unwrap();
    let (exit, document) = setup.run(&["restore", "triage", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    write(
        &path,
        &record.replacen(
            "\"state\": \"archived\",",
            "\"state\": \"archived\",\n  \"containers_ran\": true,",
            1,
        ),
    );
    fs::create_dir_all(archives.join("triage/root")).unwrap();
    let (exit, document) = setup.run(&[
        "remove",
        "--archived",
        "triage",
        "--delete-volumes",
        "--yes",
    ]);
    assert_eq!(exit, 1, "{document}");
    assert_eq!(
        document["code"], "mxv::archive::volumes_in_use",
        "{document}"
    );
    // The caller's `--yes` was about the volumes too, so a person confirms
    // the deletion of the archive alone.
    assert_eq!(
        document["recovery"]["call"], "mxv remove --archived triage --dry-run",
        "{document}"
    );
    let step = &document["alternatives"][0]["then"];
    assert_eq!(
        *step,
        serde_json::json!({"kind": "terminal", "call": "mxv remove --archived triage"})
    );
    let args = ["remove", "--archived", "triage"];
    let answered = Prompted::of(&setup, &args).answer("y");
    assert!(answered.contains("\"done\""), "{answered}");
    assert!(!path.exists());
    assert!(setup.checkout().is_dir());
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
fn yes_alone_refuses_a_path_that_only_the_repository_manifest_makes_disposable() {
    let setup = Setup::new();
    setup.declare_manifest_disposable();
    let (exit, document) = setup.run(&["archive", "-w", "triage", "--yes"]);
    assert_eq!(exit, 1, "{document}");
    assert_eq!(
        document["code"], "mxv::archive::manifest_disposable",
        "{document}"
    );
    assert!(setup.checkout().join("cache-dir/data").is_file());
}

/// Commits an `mxv.toml` in the checkout of `setup` that alone declares
/// `web/test-results/` disposable, ignores that directory, and writes a
/// report into it, as a test run would.
fn declare_test_results(setup: &Setup) {
    let checkout = setup.checkout();
    write(&checkout.join(".git/info/exclude"), "web/test-results/\n");
    write(
        &checkout.join("mxv.toml"),
        "disposable = [\"web/test-results/\"]\n",
    );
    git(&checkout, &["add", "mxv.toml"]);
    git(
        &checkout,
        &["commit", "--quiet", "-m", "Declare test results"],
    );
    write(&checkout.join("web/test-results/report.html"), "<p>ok</p>");
}

/// Returns the words after `mxv` of the command line `call`, which a step
/// names.
fn words(call: &Value) -> Vec<String> {
    let call = call.as_str().unwrap_or_else(|| panic!("{call} is no call"));
    let mut words = call.split(' ').map(str::to_owned);
    assert_eq!(words.next().as_deref(), Some("mxv"), "{call}");
    words.collect()
}

/// Runs `mxv` with the words of `call` at the root of `setup`, and returns
/// the exit code and the document that it printed.
fn run_call(setup: &Setup, call: &Value) -> (i32, Value) {
    let words = words(call);
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    setup.run(&words)
}

/// Refuses `mxv archive -w triage --yes` for the declared test results,
/// checks that the refusal keeps its code and offers the steps in order, runs
/// the step that deletes the declared paths, and checks what it deleted.
/// tests/archive_steps.rs takes the other steps.
fn clean_as_the_refusal_names(setup: &Setup) {
    let checkout = setup.checkout();
    let (exit, document) = setup.run(&["archive", "-w", "triage", "--yes"]);
    assert_eq!(exit, 1, "{document}");
    assert_eq!(
        document["code"], "mxv::archive::manifest_disposable",
        "{document}"
    );
    assert_eq!(
        document["fields"]["paths"][0], "app: web/test-results/",
        "{document}"
    );
    // tests/archive_steps.rs takes each step, and this one checks the clean
    // that a person confirms, with the `--yes` that answers it.
    let step = &document["alternatives"][0]["then"];
    assert_eq!(
        *step,
        serde_json::json!({
            "kind": "terminal",
            "call": "mxv clean triage --disposable --idle 0s",
        })
    );
    assert!(checkout.join("web/test-results/report.html").exists());
    let (exit, cleaned) = run_call(
        setup,
        &Value::from(format!("{} --yes", step["call"].as_str().unwrap())),
    );
    assert_eq!(exit, 0, "{cleaned}");
    assert!(!checkout.join("web/test-results").exists(), "{cleaned}");
}

#[test]
fn an_archive_refused_for_a_manifest_only_path_names_a_clean_that_keeps_an_uncommitted_file() {
    let setup = Setup::new();
    declare_test_results(&setup);
    write(&setup.checkout().join("notes.txt"), "keep me\n");
    clean_as_the_refusal_names(&setup);
    assert_eq!(
        fs::read_to_string(setup.checkout().join("notes.txt")).unwrap(),
        "keep me\n"
    );
    setup.archive();
    let (exit, document) = setup.run(&["restore", "triage", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(
        fs::read_to_string(setup.checkout().join("notes.txt")).unwrap(),
        "keep me\n",
        "the archive kept the file as uncommitted work"
    );
}

#[test]
fn an_archive_refused_for_many_long_manifest_only_paths_lists_every_one_in_text_and_json() {
    let setup = Setup::new();
    let checkout = setup.checkout();
    let names: Vec<String> = (0..40)
        .map(|index| {
            format!(
                "{}{index:02}",
                "nightly-end-to-end-browser-suite-reports-".repeat(4)
            )
        })
        .collect();
    let globs: Vec<String> = names
        .iter()
        .map(|name| format!("\"web/{name}/\""))
        .collect();
    let excluded: String = names.iter().map(|name| format!("web/{name}/\n")).collect();
    write(&checkout.join(".git/info/exclude"), &excluded);
    write(
        &checkout.join("mxv.toml"),
        &format!("disposable = [{}]\n", globs.join(", ")),
    );
    git(&checkout, &["add", "mxv.toml"]);
    git(&checkout, &["commit", "--quiet", "-m", "Declare reports"]);
    for name in &names {
        write(&checkout.join("web").join(name).join("report.html"), "ok");
    }
    let output = setup
        .command(&setup.root())
        .args(["archive", "-w", "triage", "--yes"])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{text}");
    let (exit, document) = setup.run(&["archive", "-w", "triage", "--yes"]);
    assert_eq!(exit, 1, "{document}");
    assert_eq!(
        document["code"], "mxv::archive::manifest_disposable",
        "{document}"
    );
    let message = document["message"].as_str().unwrap();
    let mut listed: Vec<String> = document["fields"]["paths"]
        .as_array()
        .unwrap()
        .iter()
        .map(|path| path.as_str().unwrap().to_owned())
        .collect();
    listed.sort();
    let mut expected: Vec<String> = names
        .iter()
        .map(|name| format!("app: web/{name}/"))
        .collect();
    expected.sort();
    assert_eq!(listed, expected, "{document}");
    for path in &expected {
        assert!(text.contains(path.as_str()), "{path} is not in\n{text}");
        assert!(
            message.contains(path.as_str()),
            "{path} is not in {message}"
        );
    }
}

#[test]
fn an_archive_with_yes_succeeds_after_the_clean_that_its_refusal_names() {
    let setup = Setup::new();
    declare_test_results(&setup);
    clean_as_the_refusal_names(&setup);
    setup.archive();
    assert!(!setup.checkout().exists());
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

#[test]
fn a_record_over_the_limit_refuses_with_its_code_before_anything_changes() {
    let setup = Setup::new();
    let many = setup.root().join("mxv/triage/many");
    for index in 0..12_000 {
        write(&many.join(format!("file-{index:05}.txt")), "x");
    }
    let (exit, document) = setup.run(&["archive", "-w", "triage", "--yes"]);
    assert_eq!(exit, 1, "{document}");
    assert_eq!(
        document["code"], "mxv::archive::record_too_large",
        "{document}"
    );
    assert!(setup.checkout().join(".git").exists());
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
    let prompted = Prompted::start(&setup, &[]);
    let question = prompted.question.clone();
    prompted.answer("n");
    assert!(
        question.contains("It keeps the uncommitted work of \"app\" on pins"),
        "{question}"
    );
    assert_eq!(setup.head(), head, "a declined archive commits nothing");
    assert!(setup.checkout().join("draft.txt").is_file());
}

#[test]
fn the_question_names_the_ignored_files_that_the_archive_keeps() {
    let setup = Setup::new();
    setup.ignore_env();
    let prompted = Prompted::start(&setup, &[]);
    let question = prompted.question.clone();
    prompted.answer("n");
    assert!(
        question.contains(
            "It keeps 1 ignored file of \"app\" in a private file that only you can read, and restore writes them back."
        ),
        "{question}"
    );
    assert!(setup.checkout().join(".env").is_file());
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
        "mxv would keep the untracked file app/draft.txt with the uncommitted work.",
        "mxv would keep 1 stash of app.",
        "mxv would keep the local branch spike-cache of app.",
        "mxv would keep 1 ignored file of app, 9 B in all, in a private file that only you can read: app/.env.",
        "mxv would delete the disposable directory app/target/ (",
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
        "mxv put back the uncommitted work of app: 1 untracked file.",
        "mxv put back 1 stash of app.",
        "mxv put back the local branch spike-cache of app.",
        "mxv put back 1 ignored file of app: app/.env.",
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

#[test]
fn a_retiring_archive_that_meets_a_new_workspace_names_the_way_out() {
    let setup = Setup::new();
    setup.archive();
    let path = setup.root().join("state/mxv/archives/triage/archive.json");
    let record = fs::read_to_string(&path)
        .unwrap()
        .replace("\"state\": \"archived\"", "\"state\": \"retiring\"");
    write(&path, &record);
    let (exit, document) = setup.run(&["new", "triage", "--repo", "app"]);
    assert_eq!(exit, 0, "{document}");
    let (exit, document) = setup.run(&["archive", "-w", "triage", "--yes"]);
    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["code"], "mxv::archive::name_taken");
    let hint = document.to_string();
    assert!(hint.contains("mxv repair triage"), "{document}");
    assert!(!hint.contains("remove --archived"), "{document}");
}

impl Setup {
    /// Returns the data directory of the archive `triage`, which holds its
    /// ignored files.
    fn archive_data(&self) -> PathBuf {
        let record: Value =
            serde_json::from_str(&fs::read_to_string(self.archive_record("triage")).unwrap())
                .unwrap();
        let id = record["id"].as_str().unwrap();
        self.root().join("data/mxv/archives").join(id)
    }

    /// Moves the archive `triage` aside through `mxv repair`, as a repair
    /// of an archive whose pins are gone does, and returns the directory
    /// it moved to and its data directory.
    fn move_archive_aside(&self) -> (PathBuf, PathBuf) {
        self.ignore_env();
        self.archive();
        self.mark_retired();
        self.delete_pins();
        let data = self.archive_data();
        let (exit, document) = self.run(&["repair", "triage", "--yes"]);
        assert_eq!(exit, 0, "{document}");
        let aside = PathBuf::from(document["data"]["kept"][0].as_str().unwrap());
        assert!(aside.exists() && data.exists(), "{document}");
        (aside, data)
    }

    /// Writes a data directory of ignored files whose archive id no record
    /// names, as a person who deleted a moved-aside archive by hand leaves
    /// one, and returns it.
    fn plant_unnamed_data(&self) -> PathBuf {
        let data = self
            .root()
            .join("data/mxv/archives/0123456789abcdef0123456789abcdef");
        write(&data.join("ignored.tar"), "the only copy\n");
        data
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
    let (aside, data) = setup.move_archive_aside();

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
        assert!(aside.exists() && data.exists());
    }

    let (exit, document) = setup.run(&["repair", "--orphans", "--delete-aside", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(document["data"]["state"], "swept", "{document}");
    assert_eq!(orphan_row(&document, "moved_aside")["state"], "deleted");
    assert!(!aside.exists(), "{document}");
    assert!(!data.exists(), "{document}");

    let (exit, document) = setup.run(&["repair", "--orphans", "--delete-aside", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(document["data"]["state"], "unchanged", "{document}");
    assert!(orphan_rows(&document).is_empty(), "{document}");
}

#[test]
fn an_ignored_tarball_with_no_record_is_deleted_by_orphans_with_delete_aside() {
    let setup = Setup::new();
    setup.ignore_env();
    setup.archive();
    let named = setup.archive_data();
    let data = setup.plant_unnamed_data();

    let (exit, document) = setup.run(&["repair", "--orphans", "--delete-aside", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(orphan_rows(&document).len(), 1, "{document}");
    let row = orphan_row(&document, "ignored_files");
    assert_eq!(row["state"], "deleted", "{document}");
    assert_eq!(row["path"], data.display().to_string());
    assert!(!data.exists());
    assert!(named.join("ignored.tar").exists(), "{document}");
}

#[test]
fn repair_orphans_lists_and_dry_runs_without_writing_anything() {
    let setup = Setup::new();
    setup.move_archive_aside();
    setup.plant_unnamed_data();
    // mxv's own usage log in state/mxv grows with each command, so only the
    // archives and their data directories are compared.
    let archives = setup.root().join("state/mxv/archives");
    let before = tree(&archives);
    let data_before = tree(&setup.root().join("data"));

    let (exit, document) = setup.run(&["repair", "--orphans"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(orphan_rows(&document).len(), 2, "{document}");
    let (exit, document) = setup.run(&[
        "repair",
        "--orphans",
        "--delete-aside",
        "--dry-run",
        "--yes",
    ]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(document["data"]["state"], "would_sweep", "{document}");
    assert_eq!(orphan_rows(&document).len(), 2, "{document}");
    for row in orphan_rows(&document) {
        assert_eq!(row["state"], "would_delete", "{document}");
    }
    assert_eq!(tree(&archives), before);
    assert_eq!(tree(&setup.root().join("data")), data_before);
}

#[test]
fn repair_orphans_refuses_and_deletes_nothing_while_an_archive_record_cannot_be_read() {
    let setup = Setup::new();
    let (aside, data) = setup.move_archive_aside();
    let unnamed = setup.plant_unnamed_data();
    write(&setup.archive_record("other"), "not a record\n");

    let (exit, document) = setup.run(&["repair", "--orphans", "--delete-aside", "--yes"]);
    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["code"], "mxv::record::corrupt", "{document}");
    assert!(aside.exists() && data.exists() && unnamed.exists());
}

#[test]
fn repair_orphans_refuses_while_a_moved_aside_record_cannot_be_read() {
    let setup = Setup::new();
    let (aside, data) = setup.move_archive_aside();
    let unnamed = setup.plant_unnamed_data();
    write(&aside.join("archive.json"), "not a record\n");

    let (exit, document) = setup.run(&["repair", "--orphans", "--delete-aside", "--yes"]);
    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["code"], "mxv::record::corrupt", "{document}");
    assert!(aside.exists() && data.exists() && unnamed.exists());
}

#[test]
fn a_hidden_directory_without_its_own_record_is_kept_by_orphans_and_never_deleted() {
    let setup = Setup::new();
    let (aside, data) = setup.move_archive_aside();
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
    assert!(!aside.exists() && !data.exists(), "{document}");
    assert!(empty.join("notes.md").exists(), "{document}");
    assert!(other.join("archive.json").exists(), "{document}");
}

#[test]
fn a_sweep_whose_deletion_fails_names_what_it_deleted_and_exits_with_the_failure() {
    use std::os::unix::fs::PermissionsExt as _;

    let setup = Setup::new();
    let (aside, data) = setup.move_archive_aside();
    let unnamed = setup.plant_unnamed_data();
    // A directory without write permission keeps its file, so its deletion
    // fails after the moved-aside archive, which sorts first, is deleted.
    fs::set_permissions(&unnamed, fs::Permissions::from_mode(0o555)).unwrap();

    let (exit, document) = setup.run(&["repair", "--orphans", "--delete-aside", "--yes"]);
    fs::set_permissions(&unnamed, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["data"]["state"], "swept", "{document}");
    assert_eq!(orphan_row(&document, "moved_aside")["state"], "deleted");
    // The deletion began, so the row does not claim the item is whole.
    let row = orphan_row(&document, "ignored_files");
    assert_eq!(row["state"], "partly_deleted", "{document}");
    assert_eq!(row["deleted"], serde_json::json!([]), "{document}");
    assert_eq!(row["reasons"].as_array().unwrap().len(), 1, "{document}");
    let failures = document["failures"].as_array().unwrap();
    assert_eq!(failures.len(), 1, "{document}");
    assert_eq!(failures[0]["code"], "mxv::file::unwritable", "{document}");
    assert!(!aside.exists() && !data.exists(), "{document}");
    assert!(unnamed.join("ignored.tar").exists(), "{document}");
}

#[test]
fn a_moved_aside_archive_whose_data_cannot_be_deleted_names_its_deleted_directory() {
    use std::os::unix::fs::PermissionsExt as _;

    let setup = Setup::new();
    let (aside, data) = setup.move_archive_aside();
    // The archive's directory is deleted first, and then its data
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

    // A second sweep lists the data directory as unnamed and deletes it.
    let (exit, document) = setup.run(&["repair", "--orphans", "--delete-aside", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(orphan_row(&document, "ignored_files")["state"], "deleted");
    assert!(!data.exists(), "{document}");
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
fn delete_volumes_keeps_the_logs_and_deletes_nothing_when_docker_does_not_answer() {
    let setup = Setup::new();
    let id = "0123456789abcdef0123456789abcdef";
    let logs = setup.root().join("state/mxv/phase/logs").join(id);
    write(&logs.join("web.log"), "ready\n");
    let socket = format!("unix://{}", setup.root().join("none.sock").display());

    let output = setup
        .command(&setup.root())
        .args(["repair", "--orphans", "--delete-volumes", "--yes", "--json"])
        .env("DOCKER_HOST", socket)
        .output()
        .unwrap();
    let document: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(output.status.code(), Some(1), "{document}");
    // The listing asks docker for the volumes of ids that no record holds,
    // so it fails before the sweep deletes anything, and the logs keep the
    // id listed for the next sweep.
    let code = document["code"].as_str().unwrap();
    assert!(code.starts_with("mxv::docker::"), "{document}");
    assert!(logs.join("web.log").exists(), "{document}");

    let (exit, document) = setup.run(&["repair", "--orphans", "--dry-run"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(orphan_row(&document, "run_record")["id"], id, "{document}");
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

impl Setup {
    /// Archives the workspace `triage`, then puts back its record in the
    /// state `retiring` that names the archive, and gives the archive
    /// `state`, as an archive that stopped partway leaves the two. With
    /// `archived_record` false, the archive record is deleted instead, as
    /// a run that stopped right after the workspace's state leaves it.
    fn stopped_archive(&self, state: &str, archived_record: bool) {
        let path = self.root().join("state/mxv/workspaces/triage.json");
        let mut kept: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        self.archive();
        let archive: Value =
            serde_json::from_str(&fs::read_to_string(self.archive_record("triage")).unwrap())
                .unwrap();
        kept["state"] = serde_json::json!({ "retiring": { "archive": archive["id"] } });
        write(&path, &serde_json::to_string_pretty(&kept).unwrap());
        if archived_record {
            self.mark(state);
        } else {
            fs::remove_dir_all(self.archive_record("triage").parent().unwrap()).unwrap();
        }
    }
}

/// Returns the warnings of `document`, a result of `mxv remove`.
fn warnings(document: &Value) -> String {
    document["data"]["warnings"].to_string()
}

#[test]
fn a_workspace_removed_after_its_archive_stopped_partway_leaves_an_archive_that_only_repair_moves()
{
    let setup = Setup::new();
    setup.stopped_archive("retiring", true);
    let (exit, document) = setup.run(&["remove", "triage", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    let warned = warnings(&document);
    assert!(warned.contains("can no longer be resumed"), "{warned}");
    assert!(warned.contains("mxv repair triage"), "{warned}");

    let (exit, document) = setup.run(&["archive", "-w", "triage", "--yes"]);
    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["code"], "mxv::archive::workspace_removed");
    assert!(
        document.to_string().contains("mxv repair triage"),
        "{document}"
    );
    let (exit, document) = setup.run(&["list", "--archived"]);
    assert_eq!(exit, 1, "{document}");
    let row = &document["data"][0];
    assert_eq!(
        row["problem"],
        "the archive stopped before it finished, and its workspace was removed"
    );
    assert_eq!(row["repair"], "mxv repair triage");
    let (exit, document) = setup.run(&["repair", "triage", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(document["data"]["state"], "moved_aside", "{document}");
    let (exit, document) = setup.run(&["list", "--archived"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(document["total"], 0, "{document}");
}

#[test]
fn a_workspace_removed_after_its_archive_retired_every_checkout_leaves_an_archive_that_archive_w_finishes()
 {
    let setup = Setup::new();
    let head = setup.head();
    setup.stopped_archive("retired", true);
    let (exit, document) = setup.run(&["remove", "triage", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    let warned = warnings(&document);
    assert!(warned.contains("mxv archive -w triage"), "{warned}");
    let (exit, document) = setup.run(&["archive", "-w", "triage", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    let (exit, document) = setup.run(&["restore", "triage", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(git(&setup.checkout(), &["rev-parse", "HEAD"]).trim(), head);
}

#[test]
fn removing_a_retiring_workspace_whose_archive_record_was_never_written_warns_of_no_archive() {
    let setup = Setup::new();
    setup.stopped_archive("retiring", false);
    let (exit, document) = setup.run(&["remove", "triage", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    let warned = warnings(&document);
    assert!(!warned.contains("mxv repair"), "{warned}");
    assert!(!warned.contains("mxv archive"), "{warned}");
}

#[test]
fn pin_on_a_retiring_workspace_keeps_its_state() {
    let setup = Setup::new();
    let path = setup.root().join("state/mxv/workspaces/triage.json");
    let mut record: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    let state = serde_json::json!({ "retiring": { "archive": "a".repeat(32) } });
    record["state"] = state.clone();
    write(&path, &serde_json::to_string_pretty(&record).unwrap());
    let (exit, document) = setup.run(&["pin", "-w", "triage"]);
    assert_eq!(exit, 0, "{document}");
    let record: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(record["state"], state, "{record}");
    assert_eq!(record["pinned"], true, "{record}");
}

#[test]
fn removing_a_retired_archive_is_refused_and_an_archived_one_is_deleted() {
    let setup = Setup::new();
    setup.archive();
    setup.mark_retired();
    let (exit, document) = setup.run(&["remove", "--archived", "triage", "--yes"]);
    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["code"], "mxv::archive::unfinished");
    assert!(setup.archive_record("triage").exists());
    setup.mark_archived();
    let (exit, document) = setup.run(&["remove", "--archived", "triage", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    assert!(!setup.archive_record("triage").exists());
}

/// Returns the recovery text of `document`, a failure.
fn recovery(document: &Value) -> String {
    document["recovery"].to_string()
}

#[test]
fn the_unfinished_refusals_of_an_archive_whose_workspace_was_removed_name_mxv_repair() {
    let setup = Setup::new();
    setup.stopped_archive("retiring", true);
    let (exit, document) = setup.run(&["remove", "triage", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    for (args, code) in [
        (
            &["restore", "triage", "--yes"][..],
            "mxv::restore::unfinished",
        ),
        (
            &["remove", "--archived", "triage", "--yes"][..],
            "mxv::archive::unfinished",
        ),
    ] {
        let (exit, document) = setup.run(args);
        assert_eq!(exit, 1, "{args:?}: {document}");
        assert_eq!(document["code"], code, "{document}");
        let text = recovery(&document);
        assert!(text.contains("mxv repair triage"), "{text}");
        assert!(!text.contains("mxv archive -w"), "{text}");
    }
}

#[test]
fn the_unfinished_refusals_of_a_retired_archive_whose_workspace_was_removed_name_mxv_archive_w() {
    let setup = Setup::new();
    setup.stopped_archive("retired", true);
    let (exit, document) = setup.run(&["remove", "triage", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    for (args, code) in [
        (
            &["restore", "triage", "--yes"][..],
            "mxv::restore::unfinished",
        ),
        (
            &["remove", "--archived", "triage", "--yes"][..],
            "mxv::archive::unfinished",
        ),
    ] {
        let (exit, document) = setup.run(args);
        assert_eq!(exit, 1, "{args:?}: {document}");
        assert_eq!(document["code"], code, "{document}");
        let text = recovery(&document);
        assert!(text.contains("mxv archive --workspace triage"), "{text}");
        assert!(!text.contains("mxv repair"), "{text}");
    }
}

#[test]
fn a_retiring_archive_beside_a_newer_workspace_names_repair_that_moves_it_aside() {
    let setup = Setup::new();
    setup.archive();
    setup.mark("retiring");
    let (exit, document) = setup.run(&["new", "triage", "--repo", "app"]);
    assert_eq!(exit, 0, "{document}");
    let (exit, document) = setup.run(&["archive", "-w", "triage", "--yes"]);
    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["code"], "mxv::archive::name_taken");
    let text = recovery(&document);
    assert!(text.contains("mxv repair triage"), "{text}");
    let message = document["message"].as_str().unwrap();
    assert!(message.ends_with("a repair moves it aside"), "{message}");
}

#[test]
fn a_retired_archive_beside_a_newer_workspace_names_repair_that_finishes_it_under_a_dated_name() {
    let setup = Setup::new();
    setup.archive();
    setup.mark_retired();
    let (exit, document) = setup.run(&["new", "triage", "--repo", "app"]);
    assert_eq!(exit, 0, "{document}");
    let (exit, document) = setup.run(&["archive", "-w", "triage", "--yes"]);
    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["code"], "mxv::archive::name_taken");
    let text = recovery(&document);
    assert!(text.contains("mxv repair triage"), "{text}");
    let message = document["message"].as_str().unwrap();
    assert!(
        message.contains("a repair finishes it under a dated name"),
        "{message}"
    );
}

/// Takes the `state` key out of the record of `triage`, as an older mxv
/// that rewrites the record does, and gives the record the stable id `id`
/// when one is given.
fn drop_state(setup: &Setup, id: Option<&str>) {
    let path = setup.root().join("state/mxv/workspaces/triage.json");
    let mut record: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    record.as_object_mut().unwrap().remove("state");
    if let Some(id) = id {
        record["id"] = Value::from(id);
    }
    write(&path, &serde_json::to_string_pretty(&record).unwrap());
}

#[test]
fn removing_a_workspace_whose_state_an_older_mxv_dropped_warns_of_the_stopped_archive_of_its_id() {
    let setup = Setup::new();
    setup.stopped_archive("retiring", true);
    drop_state(&setup, None);
    let (exit, document) = setup.run(&["remove", "triage", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    let warned = warnings(&document);
    assert!(warned.contains("can no longer be resumed"), "{warned}");
    assert!(warned.contains("mxv repair triage"), "{warned}");
}

#[test]
fn removing_a_workspace_beside_a_stopped_archive_of_another_id_warns_of_nothing() {
    let setup = Setup::new();
    setup.stopped_archive("retiring", true);
    drop_state(&setup, Some(&"b".repeat(32)));
    let (exit, document) = setup.run(&["remove", "triage", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    let warned = warnings(&document);
    assert!(!warned.contains("mxv repair"), "{warned}");
    assert!(!warned.contains("mxv archive"), "{warned}");
}

#[test]
fn remove_archived_reports_archive_changed_when_the_archive_was_replaced() {
    let setup = Setup::new();
    let id = setup.archive_with_containers();
    let state = setup.root().join("state/mxv");
    let record = state.join("archives/triage/archive.json");
    let blocked = setup.root().join("docker-blocked");
    let release = setup.root().join("docker-release");
    // The fake docker blocks the first volume listing, which the command
    // makes after it has read the archive and before it asks.
    let docker =
        FakeDocker::new_blocking(&setup.root(), &state, &id, &["data"], (&blocked, &release));

    let (exit, document, replaced_id) = std::thread::scope(|scope| {
        let waiting = scope.spawn(|| {
            setup.run_with_docker(
                &docker,
                &[
                    "remove",
                    "--archived",
                    "triage",
                    "--delete-volumes",
                    "--yes",
                ],
            )
        });
        let released = Release(release.clone());
        wait_for_file(&blocked, || waiting.is_finished());
        // A new archive takes the name meanwhile, which has another id.
        let mut replaced: Value =
            serde_json::from_str(&fs::read_to_string(&record).unwrap()).unwrap();
        let replaced_id: String = replaced["id"].as_str().unwrap().chars().rev().collect();
        replaced["id"] = Value::from(replaced_id.clone());
        write(&record, &serde_json::to_string_pretty(&replaced).unwrap());
        drop(released);
        let (exit, document) = waiting.join().unwrap();
        (exit, document, replaced_id)
    });

    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["code"], "mxv::archive::changed", "{document}");
    assert_eq!(
        document["recovery"]["then"],
        serde_json::json!({"kind": "run", "call": "mxv remove --archived triage --delete-volumes --dry-run"}),
        "{document}"
    );
    let step = &document["alternatives"][0];
    assert_eq!(
        step["then"],
        serde_json::json!({"kind": "terminal", "call": "mxv remove --archived triage --delete-volumes"}),
        "{document}"
    );
    let check = step["repair"].as_str().unwrap();
    assert!(check.contains("docker volumes"), "{check}");
    let kept: Value = serde_json::from_str(&fs::read_to_string(&record).unwrap()).unwrap();
    assert_eq!(kept["state"], "archived", "{kept}");
    assert_eq!(kept["id"], replaced_id.as_str(), "{kept}");
    assert!(
        !docker.logged().contains("volume rm"),
        "{}",
        docker.logged()
    );
    let again = [
        "remove",
        "--archived",
        "triage",
        "--delete-volumes",
        "--yes",
    ];
    let (exit, document) = setup.run_with_docker(&docker, &again);
    assert_eq!(exit, 0, "{document}");
    assert!(!record.exists());
}

/// The fake docker of a test of an archive's volumes. It lists the volumes
/// of one workspace id and logs each call. From its second listing on, it
/// also lists `extra`, as docker does when a volume appears between the
/// question and the deletion.
struct FakeDocker {
    /// The directory that holds the fake `docker` program.
    bin: PathBuf,
    /// The file that logs each call.
    calls: PathBuf,
}

impl FakeDocker {
    /// Writes a fake docker that lists `volumes` of the workspace id `id`
    /// under the state directory `state`, and `extra` from the second
    /// listing on.
    fn new(root: &Path, state: &Path, id: &str, volumes: &[&str], extra: Option<&str>) -> Self {
        Self::build(root, state, id, volumes, extra, None)
    }

    /// Writes a fake docker that lists `volumes` of the workspace id `id`,
    /// and whose volume listings create the file `blocked` and then wait
    /// until the file `release` exists.
    fn new_blocking(
        root: &Path,
        state: &Path,
        id: &str,
        volumes: &[&str],
        (blocked, release): (&Path, &Path),
    ) -> Self {
        Self::build(root, state, id, volumes, None, Some((blocked, release)))
    }

    /// Writes the fake docker for [`FakeDocker::new`] and
    /// [`FakeDocker::new_blocking`].
    fn build(
        root: &Path,
        state: &Path,
        id: &str,
        volumes: &[&str],
        extra: Option<&str>,
        block: Option<(&Path, &Path)>,
    ) -> Self {
        let wait = block.map_or_else(String::new, |(blocked, release)| {
            format!(
                ": > '{}'; while [ ! -e '{}' ]; do sleep 0.1; done;",
                blocked.display(),
                release.display()
            )
        });
        let bin = root.join("fake-bin");
        let calls = root.join("docker-calls");
        let lists = root.join("docker-lists");
        let hash = volume_hash(id);
        let named = |kind: &str| format!("phase-{hash}.{kind}");
        let first: Vec<String> = volumes.iter().map(|kind| named(kind)).collect();
        let extra = extra.map(named).unwrap_or_default();
        let labels = |kind: &str| {
            serde_json::json!({
                "mxv.volume": kind,
                "mxv.workspace-id": id,
                "mxv.run-record": state.join(format!("phase/runs/{id}.json")).display().to_string(),
            })
        };
        let script = format!(
            "#!/bin/sh\n\
             echo \"$*\" >> '{calls}'\n\
             for last; do :; done\n\
             case \"$1 $2\" in\n\
             'volume ls')\n\
             {wait}\n\
             echo x >> '{lists}'\n\
             n=$(wc -l < '{lists}')\n\
             for volume in {first}; do echo \"$volume\"; done\n\
             if [ \"$n\" -ge 2 ] && [ -n '{extra}' ]; then echo '{extra}'; fi ;;\n\
             'volume inspect')\n\
             case \"$last\" in\n\
             *.data) echo '{data}' ;;\n\
             *) echo '{other}' ;;\n\
             esac ;;\n\
             'container ls') ;;\n\
             'volume rm') echo \"$last\" ;;\n\
             *) echo 'the fake docker has no answer' >&2; exit 1 ;;\n\
             esac\n",
            calls = calls.display(),
            lists = lists.display(),
            first = first.join(" "),
            data = labels("data"),
            other = labels("search"),
        );
        fs::create_dir_all(&bin).unwrap();
        write(&bin.join("docker"), &script);
        let made = Command::new("chmod")
            .args(["+x", &bin.join("docker").display().to_string()])
            .env("PATH", PATH)
            .output()
            .unwrap();
        assert!(made.status.success());
        Self { bin, calls }
    }

    /// Returns what the fake docker logged.
    fn logged(&self) -> String {
        fs::read_to_string(&self.calls).unwrap_or_default()
    }
}

impl Setup {
    /// Archives `triage` as a workspace whose containers ran, and returns
    /// the workspace's stable id.
    fn archive_with_containers(&self) -> String {
        self.archive();
        let path = self.root().join("state/mxv/archives/triage/archive.json");
        let record = fs::read_to_string(&path).unwrap();
        write(
            &path,
            &record.replacen(
                "\"state\": \"archived\",",
                "\"state\": \"archived\",\n  \"containers_ran\": true,",
                1,
            ),
        );
        let record: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        record["workspace_id"].as_str().unwrap().to_owned()
    }

    /// Runs `mxv` with `args` and `--json` with `docker` first on the
    /// search path.
    fn run_with_docker(&self, docker: &FakeDocker, args: &[&str]) -> (i32, Value) {
        let path = format!("{}:{PATH}", docker.bin.display());
        Self::finished(self.command(&self.root()).env("PATH", &path), args)
    }
}

#[test]
fn removing_an_archive_with_delete_volumes_asks_before_it_deletes_the_volumes() {
    let setup = Setup::new();
    let id = setup.archive_with_containers();
    let state = setup.root().join("state/mxv");
    let docker = FakeDocker::new(&setup.root(), &state, &id, &["data", "search"], None);

    let (exit, document) = setup.run_with_docker(
        &docker,
        &["remove", "--archived", "triage", "--delete-volumes"],
    );

    assert_eq!(exit, 1, "{document}");
    assert_eq!(
        document["code"], "mxv::confirmation::needs_yes",
        "{document}"
    );
    assert!(
        !docker.logged().contains("volume rm"),
        "{}",
        docker.logged()
    );
    assert!(state.join("archives/triage/archive.json").exists());
    let (exit, document) = setup.run_with_docker(
        &docker,
        &[
            "remove",
            "--archived",
            "triage",
            "--delete-volumes",
            "--yes",
        ],
    );
    assert_eq!(exit, 0, "{document}");
    let data = format!("phase-{}.data", volume_hash(&id));
    let search = format!("phase-{}.search", volume_hash(&id));
    assert_eq!(
        document["data"]["volumes"],
        serde_json::json!([data, search])
    );
    assert!(!state.join("archives/triage/archive.json").exists());
}

#[test]
fn an_archive_deletion_refuses_a_volume_that_the_question_did_not_name() {
    let setup = Setup::new();
    let id = setup.archive_with_containers();
    let state = setup.root().join("state/mxv");
    // The first listing, before the question, holds one volume. The second,
    // under the lock, holds another that the question did not name.
    let docker = FakeDocker::new(&setup.root(), &state, &id, &["data"], Some("search"));

    let (exit, document) = setup.run_with_docker(
        &docker,
        &[
            "remove",
            "--archived",
            "triage",
            "--delete-volumes",
            "--yes",
        ],
    );

    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["code"], "mxv::archive::changed", "{document}");
    assert!(
        !docker.logged().contains("volume rm"),
        "{}",
        docker.logged()
    );
    assert!(state.join("archives/triage/archive.json").exists());
}

impl Setup {
    /// Returns the stable id of the workspace `triage`.
    fn workspace_id(&self) -> String {
        let record: Value = serde_json::from_str(
            &fs::read_to_string(self.root().join("state/mxv/workspaces/triage.json")).unwrap(),
        )
        .unwrap();
        record["id"].as_str().unwrap().to_owned()
    }

    /// Archives `triage` as a workspace whose containers ran, and marks
    /// the archive retired, as a run that stopped after it retired every
    /// checkout leaves it. It returns the workspace's stable id.
    fn retired_with_containers(&self) -> String {
        let id = self.archive_with_containers();
        self.mark_retired();
        id
    }
}

#[test]
fn finishing_an_archive_with_delete_volumes_asks_before_it_deletes_the_volumes() {
    let setup = Setup::new();
    let id = setup.retired_with_containers();
    let state = setup.root().join("state/mxv");
    let docker = FakeDocker::new(&setup.root(), &state, &id, &["data", "search"], None);

    let (exit, document) =
        setup.run_with_docker(&docker, &["archive", "-w", "triage", "--delete-volumes"]);

    assert_eq!(exit, 1, "{document}");
    assert_eq!(
        document["code"], "mxv::confirmation::needs_yes",
        "{document}"
    );
    assert!(
        !docker.logged().contains("volume rm"),
        "{}",
        docker.logged()
    );
    let kept: Value =
        serde_json::from_str(&fs::read_to_string(setup.archive_record("triage")).unwrap()).unwrap();
    assert_eq!(kept["state"], "retired", "{kept}");
    let (exit, document) = setup.run_with_docker(
        &docker,
        &["archive", "-w", "triage", "--delete-volumes", "--yes"],
    );
    assert_eq!(exit, 0, "{document}");
    let data = format!("phase-{}.data", volume_hash(&id));
    let search = format!("phase-{}.search", volume_hash(&id));
    assert_eq!(
        document["data"]["volumes"],
        serde_json::json!([data, search])
    );
    let kept: Value =
        serde_json::from_str(&fs::read_to_string(setup.archive_record("triage")).unwrap()).unwrap();
    assert_eq!(kept["state"], "archived", "{kept}");
}

#[test]
fn finishing_an_archive_without_volumes_asks_nothing() {
    // Without `--delete-volumes`, the finish deletes no volume.
    let setup = Setup::new();
    let id = setup.retired_with_containers();
    let state = setup.root().join("state/mxv");
    let docker = FakeDocker::new(&setup.root(), &state, &id, &["data"], None);
    let (exit, document) = setup.run_with_docker(&docker, &["archive", "-w", "triage"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(document["data"]["state"], "done", "{document}");
    assert!(
        !docker.logged().contains("volume rm"),
        "{}",
        docker.logged()
    );

    // With `--delete-volumes` and no volume to delete, nothing needs a yes.
    let setup = Setup::new();
    setup.archive();
    setup.mark_retired();
    let (exit, document) = setup.run(&["archive", "-w", "triage", "--delete-volumes"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(document["data"]["state"], "done", "{document}");
}

#[test]
fn an_archive_refuses_a_volume_that_the_question_did_not_name() {
    let setup = Setup::new();
    let id = setup.workspace_id();
    let state = setup.root().join("state/mxv");
    // The note says that a container of the workspace ran, so the archive
    // asks docker for its volumes.
    write(&state.join("runs/triage/.containers"), "");
    // The first listing, before the question, holds one volume. The second,
    // under the lock, holds another that the question did not name.
    let docker = FakeDocker::new(&setup.root(), &state, &id, &["data"], Some("search"));

    let (exit, document) = setup.run_with_docker(
        &docker,
        &["archive", "-w", "triage", "--delete-volumes", "--yes"],
    );

    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["code"], "mxv::archive::changed", "{document}");
    assert_eq!(
        document["recovery"]["then"],
        serde_json::json!({"kind": "run", "call": "mxv archive --workspace triage --delete-volumes --dry-run"}),
        "{document}"
    );
    let step = &document["alternatives"][0];
    assert_eq!(
        step["then"],
        serde_json::json!({"kind": "terminal", "call": "mxv archive --workspace triage --delete-volumes"}),
        "{document}"
    );
    let check = step["repair"].as_str().unwrap();
    assert!(check.contains("docker volumes"), "{check}");
    assert!(
        !docker.logged().contains("volume rm"),
        "{}",
        docker.logged()
    );
    assert!(setup.checkout().is_dir());
    assert!(state.join("workspaces/triage.json").exists());
    assert!(!state.join("archives/triage").exists());
    let again = ["archive", "-w", "triage", "--delete-volumes", "--yes"];
    let (exit, document) = setup.run_with_docker(&docker, &again);
    assert_eq!(exit, 0, "{document}");
}

#[test]
fn an_archive_refuses_a_unit_that_started_after_the_question_and_mxv_up_runs_meanwhile() {
    let setup = Setup::new();
    let id = setup.workspace_id();
    let state = setup.root().join("state/mxv");
    write(
        &setup.checkout().join("mxv.toml"),
        "[processes.sleeper]\nargv = [\"sh\", \"-c\", \"exec sleep 600\"]\n",
    );
    write(&state.join("runs/triage/.containers"), "");
    let blocked = setup.root().join("docker-blocked");
    let release = setup.root().join("docker-release");
    // The archive lists the volumes after it read which units run and
    // before it asks, so the blocked listing stands for the open question.
    let docker =
        FakeDocker::new_blocking(&setup.root(), &state, &id, &["data"], (&blocked, &release));

    let (archived, started) = std::thread::scope(|scope| {
        let archiving = scope.spawn(|| {
            setup.run_with_docker(
                &docker,
                &["archive", "-w", "triage", "--delete-volumes", "--yes"],
            )
        });
        let released = Release(release.clone());
        wait_for_file(&blocked, || archiving.is_finished());
        // The archive holds no lock while its question is open, so `up`
        // starts the unit instead of failing busy.
        let started = setup.run(&["up", "-w", "triage"]);
        drop(released);
        (archiving.join().unwrap(), started)
    });
    let (_, status) = setup.run(&["status", "-w", "triage"]);
    let _ = setup.run(&["down", "-w", "triage"]);

    let (exit, document) = started;
    assert_eq!(exit, 0, "{document}");
    let (exit, document) = archived;
    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["code"], "mxv::archive::changed", "{document}");
    // The caller's `--delete-volumes` can lose data, so a person runs it.
    assert_eq!(
        document["alternatives"][0]["then"],
        serde_json::json!({
            "kind": "terminal",
            "call": "mxv archive --workspace triage --delete-volumes",
        }),
        "{document}"
    );
    assert_eq!(status["data"][0]["state"], "running", "{status}");
    assert!(
        !docker.logged().contains("volume rm"),
        "{}",
        docker.logged()
    );
    assert!(setup.checkout().is_dir());
    setup.archive();
}

#[test]
fn a_plain_archive_whose_workspace_changed_while_it_asked_can_run_again() {
    let setup = Setup::new();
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

impl Setup {
    /// Leaves the records that an archive stopped before it deleted any
    /// checkout leaves: the workspace whole and retiring into an archive
    /// record that is still retiring. It archives and restores the
    /// workspace, then writes the archive's record back as retiring.
    fn plant_an_archive_that_deleted_no_checkout(&self) {
        let archive = self.archive_record("triage");
        let saved = fs::read_to_string(&archive).unwrap();
        let (exit, document) = self.run(&["restore", "triage", "--yes"]);
        assert_eq!(exit, 0, "{document}");
        let mut record: Value = serde_json::from_str(&saved).unwrap();
        record["state"] = Value::from("retiring");
        fs::create_dir_all(archive.parent().unwrap()).unwrap();
        write(&archive, &serde_json::to_string_pretty(&record).unwrap());
        let path = self.workspace_record();
        let mut workspace: Value =
            serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        workspace["state"] = serde_json::json!({ "retiring": { "archive": record["id"] } });
        write(&path, &serde_json::to_string_pretty(&workspace).unwrap());
    }
}

#[test]
fn an_archive_that_deleted_no_checkout_is_listed_with_repair_and_abandoned_by_it() {
    let setup = Setup::new();
    setup.archive();
    setup.plant_an_archive_that_deleted_no_checkout();
    for args in [&["list"][..], &["list", "--archived"][..]] {
        let (exit, document) = setup.run(args);
        assert_eq!(exit, 1, "{args:?}: {document}");
        let row = &document["data"][0];
        assert_eq!(row["name"], "triage", "{args:?}");
        assert_eq!(
            row["problem"],
            "the archive stopped before it deleted any checkout; `mxv archive -w triage` carries it on instead",
            "{args:?}"
        );
        assert_eq!(row["repair"], "mxv repair triage", "{args:?}");
    }
    let (exit, document) = setup.run(&["repair", "triage", "--dry-run"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(document["data"]["state"], "would_abandon", "{document}");
    assert!(setup.archive_record("triage").exists());

    let (exit, document) = setup.run(&["repair", "triage", "--yes"]);

    assert_eq!(exit, 0, "{document}");
    assert_eq!(document["data"]["state"], "abandoned", "{document}");
    assert_eq!(document["data"]["pins"].as_array().unwrap().len(), 1);
    assert!(!setup.archive_record("triage").parent().unwrap().exists());
    let workspace: Value =
        serde_json::from_str(&fs::read_to_string(setup.workspace_record()).unwrap()).unwrap();
    assert_eq!(workspace["state"], "live", "{workspace}");
    assert!(setup.checkout().is_dir());
    let (exit, document) = setup.run(&["list"]);
    assert_eq!(exit, 0, "{document}");
    let (exit, document) = setup.run(&["repair", "triage", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(document["data"]["state"], "unchanged", "{document}");
    setup.archive();
}

#[test]
fn restore_and_remove_archived_name_repair_for_an_archive_that_deleted_no_checkout() {
    let setup = Setup::new();
    setup.archive();
    setup.plant_an_archive_that_deleted_no_checkout();
    for args in [
        &["restore", "triage", "--yes"][..],
        &["remove", "--archived", "triage", "--yes"][..],
    ] {
        let (exit, document) = setup.run(args);
        assert_eq!(exit, 1, "{args:?}: {document}");
        let text = recovery(&document);
        assert!(text.contains("mxv repair triage"), "{args:?}: {text}");
        assert!(!text.contains("mxv archive -w"), "{args:?}: {text}");
    }
    assert!(setup.archive_record("triage").exists());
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
    grants::before(
        &setup.root().join("state/mxv"),
        &["restore", "triage", "--yes"],
    );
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

/// A workspace `triage` whose restore was killed after it wrote the
/// workspace's files and before it wrote the workspace's record.
struct Killed {
    setup: Setup,
    /// The commit that the archive holds.
    commit: String,
}

impl Killed {
    /// Archives `triage`, a clone with the root file `notes.txt` and a local
    /// commit, and leaves it as a killed restore does.
    fn of_clone() -> Self {
        let killed = Self::archived_clone();
        killed.kill_restore();
        killed
    }

    /// Archives `triage`, a clone with the root file `notes.txt` and a local
    /// commit.
    fn archived_clone() -> Self {
        let setup = Setup::new();
        write(&setup.workspace().join("notes.txt"), "archived\n");
        let commit = setup.commit_locally();
        setup.archive();
        Self { setup, commit }
    }

    /// Archives `triage` as a workspace of a git worktree, which mxv made
    /// before clones, and leaves it as a killed restore that created the
    /// branch does. The branch holds one local commit when `local` is set.
    fn of_worktree(local: bool) -> Self {
        let killed = Self::archived_worktree(local);
        killed.kill_restore();
        killed
    }

    /// Archives `triage` as a workspace of a git worktree, whose branch is
    /// then deleted, so a restore creates it.
    fn archived_worktree(local: bool) -> Self {
        let setup = Setup {
            dir: tempfile::tempdir().unwrap(),
        };
        let source = repository(&setup.root());
        let checkout = setup.checkout();
        fs::create_dir_all(setup.workspace()).unwrap();
        write(&setup.workspace().join("notes.txt"), "archived\n");
        git(
            &source,
            &[
                "worktree",
                "add",
                "--quiet",
                "--no-track",
                "-b",
                "triage",
                checkout.to_str().unwrap(),
                "origin/main",
            ],
        );
        let record = serde_json::json!({
            "version": 1,
            "name": "triage",
            "path": setup.workspace(),
            "checkouts": [{
                "name": "app",
                "backend": "git",
                "source": source,
                "path": checkout,
                "branch": "triage",
                "base": "refs/remotes/origin/main",
                "commit": setup.head(),
            }],
        });
        write(&setup.workspace_record(), &record.to_string());
        let commit = if local {
            setup.commit_locally()
        } else {
            setup.head()
        };
        setup.archive();
        git(&source, &["branch", "-D", "triage"]);
        Self { setup, commit }
    }

    /// Returns the repository of the worktree.
    fn source(&self) -> PathBuf {
        self.setup.root().join("app")
    }

    /// Restores the archive, and writes the archive's record back with the
    /// mark and the pin, and deletes the workspace's record, as a restore
    /// that was killed just before it wrote that record leaves them.
    fn kill_restore(&self) {
        self.restore_and_keep_the_mark();
        fs::remove_file(self.setup.workspace_record()).unwrap();
    }

    /// Restores the archive, and writes the archive's record back with the
    /// mark and the pin.
    fn restore_and_keep_the_mark(&self) {
        let path = self.setup.archive_record("triage");
        let mut record = self.record();
        let saved = tree(path.parent().unwrap());
        let (exit, document) = self.setup.run(&["restore", "triage", "--yes"]);
        assert_eq!(exit, 0, "{document}");
        // The archive's copies of the root files go back beside its record.
        for (file, bytes) in saved {
            if let Some(bytes) = bytes {
                write(&file, &String::from_utf8(bytes).unwrap());
            }
        }
        let checkout = &record["checkouts"][0];
        let holder = checkout["mirror"]
            .as_str()
            .or(checkout["source"].as_str())
            .unwrap();
        let pin = checkout["pin"].as_str().unwrap();
        git(Path::new(holder), &["update-ref", pin, &self.commit]);
        record["restoring"] = if checkout["mirror"].is_string() {
            serde_json::json!({
                "directory": true, "agents": true, "marker": true, "clones": 1
            })
        } else {
            serde_json::json!({
                "directory": true, "agents": true, "marker": true, "branches": [self.commit]
            })
        };
        write(&path, &serde_json::to_string_pretty(&record).unwrap());
    }

    /// Returns the archive's record.
    fn record(&self) -> Value {
        let text = fs::read_to_string(self.setup.archive_record("triage")).unwrap();
        serde_json::from_str(&text).unwrap()
    }

    /// Writes `record` as the archive's record.
    fn write_record(&self, record: &Value) {
        write(
            &self.setup.archive_record("triage"),
            &serde_json::to_string_pretty(record).unwrap(),
        );
    }

    /// Moves the workspace's directory away, as a person who saves its files
    /// would, leaves a symbolic link to it at the old path, and returns
    /// where the files are.
    fn move_away_and_link(&self) -> PathBuf {
        let saved = self.setup.root().join("saved");
        fs::rename(self.setup.workspace(), &saved).unwrap();
        std::os::unix::fs::symlink(&saved, self.setup.workspace()).unwrap();
        saved
    }

    /// Runs mxv with `args` without `--json`, and returns what it printed on
    /// standard error when it failed.
    fn failure(&self, args: &[&str]) -> String {
        let output = self
            .setup
            .command(&self.setup.root())
            .args(args)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(1), "{args:?}: {output:?}");
        String::from_utf8_lossy(&output.stderr).into_owned()
    }

    /// Returns the pin of the archive's checkout.
    fn pin(&self) -> String {
        self.record()["checkouts"][0]["pin"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    /// Changes the root file, as a person who found the directory would.
    fn edit(&self) {
        write(&self.setup.workspace().join("notes.txt"), "edited\n");
    }

    /// Returns the tip of the branch `triage` in the worktree's repository,
    /// or nothing when it has no such branch.
    fn branch(&self) -> String {
        let args = [
            "for-each-ref",
            "--format=%(objectname)",
            "refs/heads/triage",
        ];
        git(&self.source(), &args).trim().to_owned()
    }

    /// Runs mxv with `args` without `--json`, and returns the text that it
    /// printed.
    fn text(&self, args: &[&str]) -> String {
        let output = self
            .setup
            .command(&self.setup.root())
            .args(args)
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&output.stdout).into_owned();
        assert!(output.status.success(), "{args:?}: {text}: {output:?}");
        text
    }

    /// Returns the question that mxv asks when it runs with `args`, without
    /// what the terminal adds, after it declines the question.
    fn question(&self, args: &[&str]) -> String {
        let prompted = Prompted::of(&self.setup, args);
        let question = prompted.question.clone();
        prompted.answer("n");
        question
    }
}

/// The words that start the question of the archive's removal.
const REMOVE_QUESTION: &str = "Delete the archive triage and its pins? `mxv restore` cannot bring the workspace back afterwards. It deletes the secrets that mxv saved for the archive's workspace in the login Keychain, when no live workspace uses them.";

#[test]
fn removing_an_archive_names_the_directory_of_a_killed_restore_before_and_after_it_deletes_it() {
    let killed = Killed::of_clone();
    killed.edit();
    killed.setup.commit_locally_again();
    let directory = killed.setup.workspace();
    let shown = directory.display().to_string();
    let pin = killed.pin();

    let question = killed.question(&["remove", "--archived", "triage"]);
    let expected = format!(
        "{REMOVE_QUESTION} It deletes the directory \"{shown}\", which a stopped restore left, with everything in it, including files that you changed and commits that you made there since. [y/N]"
    );
    assert!(question.contains(&expected), "{question}\n{expected}");
    assert!(directory.join("notes.txt").exists());

    let planned = killed.text(&["remove", "--archived", "triage", "--dry-run"]);
    assert_eq!(
        planned,
        format!(
            "mxv would delete the pin {pin}.\nmxv would delete the directory \"{shown}\", which a stopped restore left, with everything in it.\nmxv would delete the secrets that it saved for the archive's workspace in the login Keychain, when no live workspace uses them.\nmxv would delete the archive triage.\n"
        )
    );
    let (exit, document) = killed
        .setup
        .run(&["remove", "--archived", "triage", "--dry-run"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(document["data"]["directory"], "removed", "{document}");
    assert_eq!(document["data"]["path"], shown, "{document}");
    assert_eq!(
        document["data"]["branches_deleted"],
        serde_json::json!([]),
        "{document}"
    );
    assert!(directory.join("notes.txt").exists());

    let done = killed.text(&["remove", "--archived", "triage", "--yes"]);
    assert_eq!(
        done,
        format!(
            "mxv deleted the pin {pin}.\nmxv deleted the directory \"{shown}\", which a stopped restore left, with everything in it.\nmxv deleted the secrets that it saved for the archive's workspace in the login Keychain, when no live workspace uses them.\nmxv deleted the archive triage.\n"
        )
    );
    assert!(!directory.exists());
    assert!(!killed.setup.archive_record("triage").exists());
}

#[test]
fn removing_an_archive_that_no_killed_restore_marked_names_no_directory_and_no_branch() {
    for killed in [Killed::archived_clone(), Killed::archived_worktree(true)] {
        let pin = killed.pin();
        let question = killed.question(&["remove", "--archived", "triage"]);
        assert!(
            question.contains(&format!("{REMOVE_QUESTION} [y/N]")),
            "{question}"
        );
        assert_eq!(
            killed.text(&["remove", "--archived", "triage", "--dry-run"]),
            format!(
                "mxv would delete the pin {pin}.\nmxv would delete the secrets that it saved for the archive's workspace in the login Keychain, when no live workspace uses them.\nmxv would delete the archive triage.\n"
            )
        );
        let (exit, document) = killed
            .setup
            .run(&["remove", "--archived", "triage", "--yes"]);
        assert_eq!(exit, 0, "{document}");
        assert_eq!(document["data"]["directory"], "missing", "{document}");
        assert_eq!(
            document["data"]["branches_deleted"],
            serde_json::json!([]),
            "{document}"
        );
    }
}

#[test]
fn removing_an_archive_names_the_branch_that_a_killed_restore_created_and_its_unmerged_commits() {
    for (local, although, unmerged) in [
        (
            true,
            ", although it holds 1 commit that is not on its base",
            1,
        ),
        (false, "", 0),
    ] {
        let killed = Killed::of_worktree(local);
        killed.edit();
        let directory = killed.setup.workspace();
        let shown = directory.display().to_string();
        let source = killed.source().display().to_string();
        let pin = killed.pin();

        let question = killed.question(&["remove", "--archived", "triage"]);
        let expected = format!(
            "{REMOVE_QUESTION} It deletes the directory \"{shown}\", which a stopped restore left, with everything in it, including files that you changed there since. It deletes the branch \"triage\" of \"{source}\"{although}. [y/N]"
        );
        assert!(question.contains(&expected), "{question}\n{expected}");
        assert_eq!(
            killed.text(&["remove", "--archived", "triage", "--dry-run"]),
            format!(
                "mxv would delete the pin {pin}.\nmxv would delete the directory \"{shown}\", which a stopped restore left, with everything in it.\nmxv would delete the branch \"triage\" of \"{source}\"{although}.\nmxv would delete the secrets that it saved for the archive's workspace in the login Keychain, when no live workspace uses them.\nmxv would delete the archive triage.\n"
            )
        );
        assert_eq!(killed.branch(), killed.commit);
        let rows = serde_json::json!([
            { "repository": source, "branch": "triage", "unmerged_commits": unmerged }
        ]);
        for last in ["--dry-run", "--yes"] {
            let (exit, document) = killed.setup.run(&["remove", "--archived", "triage", last]);
            assert_eq!(exit, 0, "{document}");
            assert_eq!(document["data"]["directory"], "removed", "{document}");
            assert_eq!(document["data"]["branches_deleted"], rows, "{document}");
        }
        assert!(!directory.exists());
        assert_eq!(killed.branch(), "");
    }
}

#[test]
fn both_questions_name_the_commits_of_a_worktree_whose_head_is_detached_now() {
    for (archived_detached, detached_now) in
        [(false, true), (true, true), (true, false), (false, false)]
    {
        let what = format!("archived detached: {archived_detached}, now: {detached_now}");
        let killed = Killed::of_worktree(true);
        if archived_detached {
            let mut record = killed.record();
            record["checkouts"][0]["detached"] = Value::from(true);
            record["restoring"]["branches"] = serde_json::json!([null]);
            killed.write_record(&record);
        }
        if detached_now {
            git(
                &killed.setup.checkout(),
                &["checkout", "--quiet", "--detach"],
            );
            killed.setup.commit_locally_again();
        }
        let since = if detached_now {
            "including files that you changed and commits that you made there since."
        } else {
            "including files that you changed there since."
        };
        for args in [
            &["remove", "--archived", "triage"][..],
            &["restore", "triage"],
        ] {
            let question = killed.question(args);
            assert!(question.contains(since), "{what}: {question}");
        }
        let planned = killed.text(&["restore", "triage", "--dry-run"]);
        assert!(planned.contains(since), "{what}: {planned}");
    }
}

#[test]
fn the_result_of_removing_an_archive_names_the_deleted_branch_below_the_directory() {
    let killed = Killed::of_worktree(true);
    let shown = killed.setup.workspace().display().to_string();
    let source = killed.source().display().to_string();
    let pin = killed.pin();
    assert_eq!(
        killed.text(&["remove", "--archived", "triage", "--yes"]),
        format!(
            "mxv deleted the pin {pin}.\nmxv deleted the directory \"{shown}\", which a stopped restore left, with everything in it.\nmxv deleted the branch \"triage\" of \"{source}\", although it holds 1 commit that is not on its base.\nmxv deleted the secrets that it saved for the archive's workspace in the login Keychain, when no live workspace uses them.\nmxv deleted the archive triage.\n"
        )
    );
}

#[test]
fn removing_an_archive_neither_names_nor_deletes_a_branch_that_moved_after_the_killed_restore() {
    let killed = Killed::of_worktree(true);
    let moved = killed.setup.commit_locally_again();
    let question = killed.question(&["remove", "--archived", "triage"]);
    assert!(
        question.contains("files that you changed there since. [y/N]"),
        "{question}"
    );
    let (exit, document) = killed
        .setup
        .run(&["remove", "--archived", "triage", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(document["data"]["directory"], "removed", "{document}");
    assert_eq!(
        document["data"]["branches_deleted"],
        serde_json::json!([]),
        "{document}"
    );
    assert_eq!(killed.branch(), moved);
}

#[test]
fn a_restore_killed_while_the_question_is_open_makes_the_removal_of_the_archive_delete_nothing() {
    for killed in [Killed::archived_clone(), Killed::archived_worktree(true)] {
        let prompted = Prompted::of(&killed.setup, &["remove", "--archived", "triage"]);
        killed.kill_restore();
        killed.edit();
        let before = killed.record();
        let shown = prompted.answer("y");
        assert!(shown.contains("mxv::archive::changed"), "{shown}");
        assert_eq!(killed.record(), before);
        assert_eq!(
            fs::read_to_string(killed.setup.workspace().join("notes.txt")).unwrap(),
            "edited\n"
        );
        assert_eq!(killed.setup.head(), killed.commit);
    }
}

#[test]
fn a_repair_while_the_question_is_open_lets_the_removal_of_the_archive_finish() {
    for killed in [Killed::of_clone(), Killed::of_worktree(true)] {
        let prompted = Prompted::of(&killed.setup, &["remove", "--archived", "triage"]);
        assert!(
            prompted.question.contains("It deletes the directory"),
            "{}",
            prompted.question
        );
        let (exit, document) = killed.setup.run(&["repair", "triage", "--yes"]);
        assert_eq!(exit, 0, "{document}");
        let shown = prompted.answer("y");
        assert!(shown.contains(r#""directory":"missing""#), "{shown}");
        assert!(shown.contains(r#""branches_deleted":[]"#), "{shown}");
        assert!(!killed.setup.archive_record("triage").exists(), "{shown}");
    }
}

#[test]
fn removing_the_marked_archive_of_a_live_workspace_names_and_deletes_nothing_of_the_workspace() {
    for killed in [Killed::archived_clone(), Killed::archived_worktree(true)] {
        killed.restore_and_keep_the_mark();
        let question = killed.question(&["remove", "--archived", "triage"]);
        assert!(
            question.contains(&format!("{REMOVE_QUESTION} [y/N]")),
            "{question}"
        );
        let (exit, document) = killed
            .setup
            .run(&["remove", "--archived", "triage", "--yes"]);
        assert_eq!(exit, 0, "{document}");
        assert_eq!(document["data"]["directory"], "missing", "{document}");
        assert_eq!(
            document["data"]["branches_deleted"],
            serde_json::json!([]),
            "{document}"
        );
        assert_eq!(killed.setup.head(), killed.commit);
        assert!(killed.setup.workspace_record().exists());
    }
}

#[test]
fn a_restore_after_a_killed_one_names_the_directory_that_it_first_deletes() {
    for (killed, since) in [
        (
            Killed::of_clone(),
            "files that you changed and commits that you made there since",
        ),
        (
            Killed::of_worktree(true),
            "files that you changed there since",
        ),
    ] {
        killed.edit();
        let shown = killed.setup.workspace().display().to_string();
        let question = killed.question(&["restore", "triage"]);
        let expected = format!(
            "Restore the workspace triage at \"{shown}\"? A restore of it stopped, so mxv first deletes that directory, with everything in it, including {since}. [y/N]"
        );
        assert!(question.contains(&expected), "{question}\n{expected}");

        let restored = format!(
            "The checkout {shown}/app is on triage at {}.\n",
            killed.commit
        );
        assert_eq!(
            killed.text(&["restore", "triage", "--dry-run"]),
            format!(
                "Warning: a restore of this workspace stopped, so mxv first deletes the directory \"{shown}\", with everything in it, including {since}.\n{restored}mxv would restore the workspace triage at {shown}.\n"
            )
        );
        let (exit, document) = killed.setup.run(&["restore", "triage", "--dry-run"]);
        assert_eq!(exit, 0, "{document}");
        assert_eq!(document["data"]["directory_deleted"], shown, "{document}");
        assert_eq!(
            fs::read_to_string(killed.setup.workspace().join("notes.txt")).unwrap(),
            "edited\n"
        );

        assert_eq!(
            killed.text(&["restore", "triage", "--yes"]),
            format!(
                "mxv deleted the directory \"{shown}\", which a stopped restore left, with everything in it.\n{restored}mxv restored the workspace triage at {shown}.\n"
            )
        );
        assert_eq!(
            fs::read_to_string(killed.setup.workspace().join("notes.txt")).unwrap(),
            "archived\n"
        );
        assert_eq!(killed.setup.head(), killed.commit);
    }
}

#[test]
fn a_restore_names_no_deleted_directory_when_no_killed_restore_left_one() {
    for killed in [Killed::archived_clone(), Killed::archived_worktree(true)] {
        let shown = killed.setup.workspace().display().to_string();
        let question = killed.question(&["restore", "triage"]);
        assert!(
            question.contains(&format!(
                "Restore the workspace triage at \"{shown}\"? [y/N]"
            )),
            "{question}"
        );
        for last in ["--dry-run", "--yes"] {
            let (exit, document) = killed.setup.run(&["restore", "triage", last]);
            assert_eq!(exit, 0, "{document}");
            assert_eq!(
                document["data"].get("directory_deleted"),
                Some(&Value::Null),
                "{document}"
            );
        }
    }
}

#[test]
fn a_restore_after_one_that_was_killed_before_it_made_the_directory_names_no_directory() {
    let killed = Killed::archived_clone();
    let mut record = killed.record();
    record["restoring"] = serde_json::json!({});
    write(
        &killed.setup.archive_record("triage"),
        &serde_json::to_string_pretty(&record).unwrap(),
    );
    let question = killed.question(&["restore", "triage"]);
    assert!(
        question.contains(
            "? A restore of it stopped, so mxv first deletes what that restore left. [y/N]"
        ),
        "{question}"
    );
    let planned = killed.text(&["restore", "triage", "--dry-run"]);
    assert!(
        planned.starts_with(
            "Warning: a restore of this workspace stopped, so mxv first deletes what that restore left.\n"
        ),
        "{planned}"
    );
    let (exit, document) = killed.setup.run(&["restore", "triage", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(
        document["data"].get("directory_deleted"),
        Some(&Value::Null),
        "{document}"
    );
}

#[test]
fn a_restore_killed_while_the_question_of_another_is_open_makes_that_one_change_nothing() {
    for killed in [Killed::archived_clone(), Killed::archived_worktree(true)] {
        let prompted = Prompted::of(&killed.setup, &["restore", "triage"]);
        killed.kill_restore();
        killed.edit();
        let before = killed.record();
        let shown = prompted.answer("y");
        assert!(shown.contains("mxv::restore::changed"), "{shown}");
        assert_eq!(killed.record(), before);
        assert_eq!(
            fs::read_to_string(killed.setup.workspace().join("notes.txt")).unwrap(),
            "edited\n"
        );
        assert!(!killed.setup.workspace_record().exists());
    }
}

#[test]
fn a_repair_while_the_question_of_a_restore_is_open_lets_the_restore_finish() {
    for killed in [Killed::of_clone(), Killed::of_worktree(true)] {
        let prompted = Prompted::of(&killed.setup, &["restore", "triage"]);
        let (exit, document) = killed.setup.run(&["repair", "triage", "--yes"]);
        assert_eq!(exit, 0, "{document}");
        let shown = prompted.answer("y");
        assert!(shown.contains(r#""directory_deleted":null"#), "{shown}");
        assert_eq!(killed.setup.head(), killed.commit, "{shown}");
        assert!(!killed.setup.archive_record("triage").exists(), "{shown}");
    }
}

#[test]
fn a_link_at_the_path_of_a_killed_restore_refuses_the_removal_and_the_repair() {
    for killed in [Killed::of_clone(), Killed::of_worktree(true)] {
        killed.edit();
        write(&killed.setup.checkout().join("draft.txt"), "draft\n");
        let saved = killed.move_away_and_link();
        let (files, record) = (tree(&saved), killed.record());
        let link = killed.setup.workspace();
        let shown = link.display();

        for args in [
            &["remove", "--archived", "triage", "--dry-run"][..],
            &["remove", "--archived", "triage", "--yes"],
            &["repair", "triage", "--dry-run"],
            &["repair", "triage", "--yes"],
        ] {
            let failure = killed.failure(args);
            assert!(
                failure.contains(&format!(
                    "a stopped restore of triage made the directory \"{shown}\", where a symbolic link is now, so mxv deleted nothing and kept the record of what the restore made\n"
                )),
                "{args:?}: {failure}"
            );
            assert!(
                failure.contains(&format!(
                    "move the symbolic link \"{shown}\" away, which the stopped restore did not make, then run"
                )),
                "{args:?}: {failure}"
            );
            let (exit, document) = killed.setup.run(args);
            assert_eq!(exit, 1, "{document}");
            assert_eq!(
                document["code"], "mxv::restore::stopped_holds_other_files",
                "{document}"
            );
            assert_eq!(tree(&saved), files, "{args:?}");
            assert_eq!(killed.record(), record, "{args:?}");
            assert!(link.is_symlink(), "{args:?}");
        }
        let (exit, document) = killed.setup.run(&["restore", "triage", "--yes"]);
        assert_eq!(exit, 1, "{document}");
        assert_eq!(document["code"], "mxv::restore::name_taken", "{document}");
        assert_eq!(tree(&saved), files);

        // Without the link, the removal finishes and the saved files stay.
        fs::remove_file(&link).unwrap();
        let (exit, document) = killed
            .setup
            .run(&["remove", "--archived", "triage", "--yes"]);
        assert_eq!(exit, 0, "{document}");
        assert_eq!(document["data"]["directory"], "missing", "{document}");
        assert_eq!(tree(&saved), files);
    }
}

#[test]
fn a_link_put_at_the_path_while_the_question_is_open_makes_the_removal_delete_nothing() {
    for killed in [Killed::of_clone(), Killed::of_worktree(true)] {
        killed.edit();
        write(&killed.setup.checkout().join("draft.txt"), "draft\n");
        let prompted = Prompted::of(&killed.setup, &["remove", "--archived", "triage"]);
        assert!(
            prompted.question.contains("It deletes the directory"),
            "{}",
            prompted.question
        );
        let saved = killed.move_away_and_link();
        let (files, record) = (tree(&saved), killed.record());
        let shown = prompted.answer("y");
        assert!(
            shown.contains("mxv::restore::stopped_holds_other_files"),
            "{shown}"
        );
        assert_eq!(tree(&saved), files);
        assert_eq!(killed.record(), record);
        assert!(killed.setup.workspace().is_symlink());
    }
}

#[test]
fn a_restore_that_fails_after_it_deleted_the_directory_of_a_killed_one_names_the_directory() {
    for marked in [true, false] {
        let killed = Killed::archived_clone();
        let shown = killed.setup.workspace().display().to_string();
        let mut record = killed.record();
        if marked {
            fs::create_dir_all(killed.setup.workspace()).unwrap();
            write(&killed.setup.workspace().join("notes.txt"), "edited\n");
            record["restoring"] = serde_json::json!({ "directory": true, "agents": true });
        }
        // The archive lists an ignored file that its tar lacks, which a
        // restore finds only while it rebuilds the workspace.
        record["ignored"] = serde_json::json!([{
            "path": "app/.env",
            "kind": "file",
            "mode": 0o600,
            "size": 9,
            "digest": "0".repeat(64),
        }]);
        killed.write_record(&record);
        let cause =
            "the archive's copy of \"app/.env\" is missing or differs from its recorded digest\n";
        let failure = killed.failure(&["restore", "triage", "--yes"]);
        let expected = if marked {
            format!(
                "error: mxv deleted the directory \"{shown}\", which a stopped restore left, with everything in it, and then failed: {cause}"
            )
        } else {
            format!("error: {cause}")
        };
        assert!(failure.starts_with(&expected), "{failure}\n{expected}");
        assert!(failure.contains("mxv restore triage --force"), "{failure}");
        assert!(!killed.setup.workspace().exists());

        if marked {
            fs::create_dir_all(killed.setup.workspace()).unwrap();
        }
        killed.write_record(&record);
        let (exit, document) = killed.setup.run(&["restore", "triage", "--yes"]);
        assert_eq!(exit, 1, "{document}");
        assert_eq!(
            document["code"], "mxv::restore::ignored_damaged",
            "{document}"
        );
        assert_eq!(
            document["fields"].get("directory_deleted"),
            marked.then(|| Value::from(shown)).as_ref(),
            "{document}"
        );
    }
}
