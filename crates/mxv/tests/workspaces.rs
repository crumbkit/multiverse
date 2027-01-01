//! End-to-end tests of the workspace verbs `new`, `list`, `show`, `cd` and
//! `remove`. Each test builds a bare `origin` and a clone of it in a
//! temporary directory, and runs the built `mxv` binary with its own state
//! directory and workspace root there.

#![cfg(test)]
#![expect(
    clippy::disallowed_methods,
    reason = "the tests read the real clock and the files and directories that they and the code under test write"
)]

#[path = "support/held_lock.rs"]
#[expect(
    dead_code,
    reason = "these tests only hold a lock, and the helper also deletes a record while it holds one"
)]
mod held_lock;
#[path = "support/secret_origins.rs"]
#[expect(
    dead_code,
    reason = "these tests use the origins that mxv reads, and the helper also has some that it refuses"
)]
mod secret_origins;
#[path = "support/ssh.rs"]
mod ssh;
#[path = "support/git.rs"]
mod support;
#[path = "support/terminal.rs"]
#[expect(
    dead_code,
    reason = "these tests read what a person sees at a terminal, and the helper also reads a JSON document there"
)]
mod terminal;

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;
use snapbox::cmd::Command;
use tempfile::TempDir;

use crate::secret_origins::{origins_without_a_scheme, secret_origins, unreadable_origins};
use crate::ssh::{SSH_ORIGIN, fake_ssh};
use crate::support::{GIT_ENV, PATH, git, repository};

/// A temporary directory with a repository, a workspace root and a state
/// directory.
struct Setup {
    /// The temporary directory.
    dir: TempDir,
    /// The clone `app`.
    clone: PathBuf,
}

impl Setup {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let clone = repository(&dir.path().canonicalize().unwrap());
        Self { dir, clone }
    }

    fn root(&self) -> PathBuf {
        self.dir.path().canonicalize().unwrap()
    }

    /// Runs `mxv` with `args` and `--json`, and returns the exit code and
    /// the JSON document.
    fn json(&self, args: &[&str]) -> (i32, Value) {
        Self::run_json(self.command(args))
    }

    /// Runs `mxv` with `args` and `--json` in `dir`, and returns the exit
    /// code and the JSON document.
    fn json_in(&self, dir: &Path, args: &[&str]) -> (i32, Value) {
        Self::run_json(self.command(args).current_dir(dir))
    }

    /// Runs `mxv` with `args`, and returns the exit code and standard
    /// output.
    fn text(&self, args: &[&str]) -> (i32, String) {
        let output = self.command(args).output().unwrap();
        (
            output.status.code().unwrap(),
            String::from_utf8(output.stdout).unwrap(),
        )
    }

    /// Returns the command `mxv` with `args`, with `MXV_ROOT` set to the
    /// directory `workspaces`.
    fn command(&self, args: &[&str]) -> Command {
        self.without_mxv_root(args)
            .env("MXV_ROOT", self.root().join("workspaces"))
    }

    /// Returns the command `mxv` with `args`, a home directory and base
    /// directories of its own, and no `MXV_ROOT`.
    fn without_mxv_root(&self, args: &[&str]) -> Command {
        self.with_environment(Command::new(env!("CARGO_BIN_EXE_mxv")).args(args))
    }

    /// Returns `command` in the setup's directory with the environment of
    /// every run: a home directory and base directories of its own, and no
    /// `MXV_ROOT`.
    fn with_environment(&self, command: Command) -> Command {
        let root = self.root();
        command
            .current_dir(&root)
            .env_clear()
            .env("PATH", PATH)
            .envs(GIT_ENV.iter().copied())
            .env("HOME", root.join("home"))
            .env("XDG_CONFIG_HOME", root.join("config"))
            .env("XDG_DATA_HOME", root.join("data"))
            .env("XDG_STATE_HOME", root.join("state"))
    }

    /// Runs `command` with `--json`, and returns the exit code and the JSON
    /// document.
    fn run_json(command: Command) -> (i32, Value) {
        let output = command.arg("--json").output().unwrap();
        let document = serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
            panic!(
                "printed no JSON ({error}): {}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            )
        });
        (output.status.code().unwrap(), document)
    }

    /// Writes `text` as the config file `$XDG_CONFIG_HOME/mxv/config.toml`.
    fn config(&self, text: &str) {
        let dir = self.root().join("config").join("mxv");
        fs::create_dir_all(&dir).unwrap();
        write_text(&dir.join("config.toml"), text);
    }

    fn workspace(&self, name: &str) -> PathBuf {
        self.root().join("workspaces").join(name)
    }
}

fn created(setup: &Setup, name: &str) -> PathBuf {
    let (exit, document) = setup.json(&["new", name, "--repo", "app"]);
    assert_eq!(exit, 0, "{document}");
    setup.workspace(name)
}

/// Makes the workspace `name` as mxv made workspaces before clones: its
/// checkout `app` is a git worktree of the clone `app` on a new branch
/// `name` from `origin/main`, and its record has version 1 and no `kind`.
/// The workspaces `inbox-ingest` and `auth-tenants-users` of a person who
/// used that mxv are such records. Returns the workspace's directory.
fn worktrees(setup: &Setup, name: &str) -> PathBuf {
    let workspace = setup.workspace(name);
    let checkout = workspace.join("app");
    fs::create_dir_all(&workspace).unwrap();
    git(&setup.clone, &["branch", "--no-track", name, "origin/main"]);
    git(
        &setup.clone,
        &[
            "worktree",
            "add",
            "--quiet",
            checkout.to_str().unwrap(),
            name,
        ],
    );
    let commit = git(&checkout, &["rev-parse", "HEAD"]);
    let record = serde_json::json!({
        "version": 1,
        "name": name,
        "path": workspace,
        "checkouts": [{
            "name": "app",
            "backend": "git",
            "source": setup.clone,
            "path": checkout,
            "branch": name,
            "base": "refs/remotes/origin/main",
            "commit": commit.trim(),
        }],
    });
    let records = setup.root().join("state").join("mxv").join("workspaces");
    fs::create_dir_all(&records).unwrap();
    write_text(&records.join(format!("{name}.json")), &record.to_string());
    workspace
}

#[test]
fn new_checks_out_the_repository_inside_the_workspace_directory_on_a_branch_of_the_workspaces_name()
{
    let setup = Setup::new();
    let (exit, document) = setup.json(&["new", "reading-list", "--repo", "app"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(document["schema"], "mxv/new/v1");
    let workspace = setup.workspace("reading-list");
    let checkout = workspace.join("app");
    assert_eq!(document["data"]["path"], workspace.display().to_string());
    assert_eq!(document["data"]["branch"], "reading-list");
    assert_eq!(
        git(&checkout, &["branch", "--show-current"]).trim(),
        "reading-list"
    );
    assert_eq!(
        git(&checkout, &["rev-parse", "HEAD"]),
        git(&setup.clone, &["rev-parse", "origin/main"])
    );
    let agents = fs::read_to_string(workspace.join("AGENTS.md")).unwrap();
    assert!(
        agents.contains("mxv archive -w reading-list --yes"),
        "{agents}"
    );
}

#[test]
fn mxv_new_writes_an_empty_deadband_workspace_marker_in_the_workspace_directory() {
    use std::os::unix::fs::PermissionsExt as _;
    let setup = Setup::new();
    let workspace = created(&setup, "reading-list");
    let metadata = fs::symlink_metadata(workspace.join(".deadband-workspace")).unwrap();
    assert!(metadata.is_file());
    assert_eq!(metadata.len(), 0);
    assert_eq!(metadata.permissions().mode() & 0o777, 0o644);
}

#[test]
fn new_makes_and_reuses_a_mirror_when_git_refuses_to_discover_bare_repositories() {
    let setup = Setup::new();
    let config = setup.root().join("explicit.gitconfig");
    write_text(&config, "[safe]\n\tbareRepository = explicit\n");
    for name in ["reading-list", "triage"] {
        let command = setup
            .command(&["new", name, "--repo", "app"])
            .env("GIT_CONFIG_GLOBAL", &config);
        let (exit, document) = Setup::run_json(command);
        assert_eq!(exit, 0, "{document}");
        let checkout = setup.workspace(name).join("app");
        assert_eq!(git(&checkout, &["branch", "--show-current"]).trim(), name);
    }
}

#[test]
fn list_show_and_cd_report_the_new_workspace() {
    let setup = Setup::new();
    let workspace = created(&setup, "reading-list");
    let (exit, listed) = setup.json(&["list"]);
    assert_eq!(exit, 0);
    assert_eq!(listed["total"], 1);
    assert_eq!(listed["data"][0]["name"], "reading-list");
    let (exit, shown) = setup.json(&["show", "reading-list"]);
    assert_eq!(exit, 0);
    assert_eq!(shown["data"][0]["path"], workspace.display().to_string());
    let (exit, path) = setup.text(&["cd", "reading-list"]);
    assert_eq!(exit, 0);
    assert_eq!(path, format!("{}\n", workspace.display()));
}

#[test]
fn a_dry_run_of_new_creates_nothing() {
    let setup = Setup::new();
    let (exit, document) = setup.json(&["new", "reading-list", "--repo", "app", "--dry-run"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(document["dry_run"], true);
    assert!(!setup.workspace("reading-list").exists());
    assert_eq!(setup.json(&["list"]).1["total"], 0);
}

#[test]
fn new_of_a_path_that_does_not_exist_fails_with_repository_not_found() {
    let setup = Setup::new();
    let (exit, document) = setup.json(&["new", "reading-list", "--repo", "missing"]);
    assert_eq!(exit, 1);
    assert_eq!(document["code"], "mxv::repository::not_found");
}

#[test]
fn new_of_a_directory_outside_any_repository_fails_with_repository_not_found() {
    let setup = Setup::new();
    fs::create_dir(setup.root().join("plain")).unwrap();
    let (exit, document) = setup.json(&["new", "reading-list", "--repo", "plain"]);
    assert_eq!(exit, 1);
    assert_eq!(document["code"], "mxv::repository::not_found");
}

#[test]
fn new_of_a_repository_whose_origin_has_no_commits_fails_with_empty_origin_and_says_to_push_one() {
    let setup = Setup::new();
    empty_repository(&setup.root());
    let (exit, document) = setup.json(&["new", "reading-list", "--repo", "fresh"]);
    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["code"], "mxv::repository::empty_origin");
    let hint = document["recovery"].to_string();
    assert!(hint.contains("push an initial commit"), "{hint}");
    assert!(!setup.workspace("reading-list").exists());
    assert_eq!(setup.json(&["list"]).1["total"], 0);
}

#[test]
fn a_second_workspace_with_the_same_name_fails_with_exists() {
    let setup = Setup::new();
    created(&setup, "reading-list");
    let (exit, document) = setup.json(&["new", "reading-list", "--repo", "app"]);
    assert_eq!(exit, 1);
    assert_eq!(document["code"], "mxv::workspace::exists");
}

#[test]
fn a_name_with_a_slash_fails_with_bad_name() {
    let setup = Setup::new();
    let (exit, document) = setup.json(&["new", "a/b", "--repo", "app"]);
    assert_eq!(exit, 1);
    assert_eq!(document["code"], "mxv::workspace::bad_name");
}

#[test]
fn show_prints_the_workspaces_it_finds_and_a_failure_for_each_name_it_does_not() {
    let setup = Setup::new();
    created(&setup, "reading-list");
    let (exit, document) = setup.json(&["show", "reading-list", "missing"]);
    assert_eq!(exit, 1);
    assert_eq!(document["data"][0]["name"], "reading-list");
    assert_eq!(document["failures"][0]["code"], "mxv::workspace::not_found");
}

#[test]
fn cd_of_a_name_that_no_workspace_has_fails_with_not_found() {
    let setup = Setup::new();
    let (exit, document) = setup.json(&["cd", "missing"]);
    assert_eq!(exit, 1);
    assert_eq!(document["code"], "mxv::workspace::not_found");
}

#[test]
fn remove_deletes_a_clean_workspace_its_merged_branch_and_its_record() {
    let setup = Setup::new();
    let workspace = created(&setup, "reading-list");
    let (exit, document) = setup.json(&["remove", "reading-list", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(document["data"]["checkouts"][0]["branch_fate"], "deleted");
    assert!(!workspace.exists());
    assert!(git(&setup.clone, &["branch", "--list", "reading-list"]).is_empty());
    assert_eq!(setup.json(&["list"]).1["total"], 0);
}

#[test]
fn a_removal_that_cannot_delete_the_run_files_is_unfinished_and_its_recovery_deletes_them() {
    use std::os::unix::fs::PermissionsExt as _;
    let setup = Setup::new();
    let workspace = created(&setup, "reading-list");
    let run_files = setup.root().join("state/mxv/runs/reading-list");
    let locked = run_files.join("locked");
    fs::create_dir_all(&locked).unwrap();
    write_text(&locked.join("web.log"), "ready\n");
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o555)).unwrap();

    let (exit, document) = setup.json(&["remove", "reading-list", "--yes"]);

    fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["code"], "mxv::remove::unfinished", "{document}");
    assert_eq!(
        document["recovery"],
        serde_json::json!({"kind": "run", "call": "mxv repair --orphans --dry-run"}),
        "{document}"
    );
    assert_eq!(
        document["alternatives"][0]["then"],
        serde_json::json!({"kind": "terminal", "call": "mxv repair --orphans"}),
        "{document}"
    );
    assert!(!workspace.exists());
    assert_eq!(setup.json(&["list"]).1["total"], 0);
    assert!(run_files.is_dir());

    let (exit, document) = setup.json(&["repair", "--orphans", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    assert!(!run_files.exists(), "{document}");
}

/// What stops a removal of [`Leftover`] after it deleted the record.
#[derive(Clone, Copy, Debug)]
enum Blocked {
    /// A directory of the run files that mxv cannot write.
    RunFiles,
    /// A docker that says each volume is in use.
    Volumes,
    /// A directory of the service data that mxv cannot write.
    ServiceData,
    /// A directory of phase's logs of the stable id that mxv cannot write.
    Logs,
}

/// The workspace `triage` with run files, a docker volume and service
/// data, and a fake docker that keeps each volume as a file.
struct Leftover {
    setup: Setup,
    /// The directory with one file for each docker volume, named after the
    /// volume, which holds the stable id of its workspace.
    volumes: PathBuf,
}

impl Leftover {
    fn new() -> Self {
        let setup = Setup::new();
        created(&setup, "triage");
        let root = setup.root();
        let volumes = root.join("volumes");
        fs::create_dir_all(&volumes).unwrap();
        let bin = root.join("fake-bin");
        fs::create_dir_all(&bin).unwrap();
        // `volume ls --quiet` lists one workspace's volumes and the other
        // listing every workspace's, as phase asks docker for each.
        let script = r#"#!/bin/sh
cd 'VOLUMES' || exit 1
for last; do :; done
case "$1 $2" in
'volume ls')
  for volume in *; do
    [ -e "$volume" ] || continue
    id=$(cat "$volume")
    if [ "$3" = --quiet ]; then
      case "$*" in *"workspace-id=$id"*) echo "$volume" ;; esac
    else
      printf '%s\t%s\t%s\n' "$volume" "$id" "RUNS/$id.json"
    fi
  done ;;
'volume inspect')
  [ -e "$last" ] || { echo "Error: No such volume: $last" >&2; exit 1; }
  id=$(cat "$last")
  printf '{"mxv.volume":"%s","mxv.workspace-id":"%s","mxv.run-record":"%s"}\n' "${last#*.}" "$id" "RUNS/$id.json" ;;
'volume rm')
  [ ! -e ../in-use ] || { echo "Error response from daemon: remove $last: volume is in use" >&2; exit 1; }
  rm -- "$last" && echo "$last" ;;
'container ls') ;;
version*) echo 29.1.0 ;;
*) echo 'the fake docker has no answer' >&2; exit 1 ;;
esac
"#
        .replace("VOLUMES", &volumes.display().to_string())
        .replace(
            "RUNS",
            &root.join("state/mxv/phase/runs").display().to_string(),
        );
        write_text(&bin.join("docker"), &script);
        set_mode(&bin.join("docker"), 0o755);
        let leftover = Self { setup, volumes };
        leftover.fill();
        leftover
    }

    /// Runs `mxv` with `args` and `--json` with the fake docker first on
    /// the search path.
    fn json(&self, args: &[&str]) -> (i32, Value) {
        let path = format!("{}:{PATH}", self.setup.root().join("fake-bin").display());
        Setup::run_json(self.setup.command(args).env("PATH", path))
    }

    /// Runs `mxv` with `args` as [`Leftover::json`] does, without `--json`,
    /// and returns what it prints on standard output.
    fn text(&self, args: &[&str]) -> String {
        let path = format!("{}:{PATH}", self.setup.root().join("fake-bin").display());
        let output = self.setup.command(args).env("PATH", path).output().unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap()
    }

    fn record(&self) -> PathBuf {
        self.setup.root().join("state/mxv/workspaces/triage.json")
    }

    fn archive_record(&self) -> PathBuf {
        self.setup
            .root()
            .join("state/mxv/archives/triage/archive.json")
    }

    fn run_files(&self) -> PathBuf {
        self.setup.root().join("state/mxv/runs/triage")
    }

    /// Returns the stable id of the workspace `triage`.
    fn id(&self) -> String {
        read_json(&self.record())["id"].as_str().unwrap().to_owned()
    }

    fn services(&self, id: &str) -> PathBuf {
        self.setup.root().join("data/mxv/services").join(id)
    }

    /// Gives `triage` run files, with the note that its containers ran, a
    /// docker volume and service data.
    fn fill(&self) {
        let id = self.id();
        fs::create_dir_all(self.run_files().join("locked")).unwrap();
        write_text(&self.run_files().join(".containers"), "");
        write_text(&self.run_files().join("locked/web.log"), "ready\n");
        self.volume(&id, "data");
        self.service_data(&id);
    }

    /// Makes the docker volume `kind` of the workspace id `id`, and returns
    /// its docker name.
    fn volume(&self, id: &str, kind: &str) -> String {
        let name = format!("phase-{}.{kind}", volume_hash(id));
        write_text(&self.volumes.join(&name), id);
        name
    }

    /// Makes the service data of the workspace id `id`.
    fn service_data(&self, id: &str) {
        let dir = self.services(id);
        fs::create_dir_all(&dir).unwrap();
        set_mode(&dir, 0o700);
        write_text(&dir.join("secret"), "secret\n");
        fs::create_dir_all(dir.join("postgres")).unwrap();
        write_text(&dir.join("postgres/PG_VERSION"), "18\n");
    }

    /// Archives `triage`, and gives the archive record `state`, as an
    /// archive that stopped partway leaves it. With `same`, the workspace
    /// that the archive was retiring is back with its run files, and
    /// otherwise a newer workspace has the name.
    fn stopped_archive(&self, state: &str, same: bool) {
        let mut kept = read_json(&self.record());
        let (exit, document) = self.json(&["archive", "-w", "triage", "--yes"]);
        assert_eq!(exit, 0, "{document}");
        let mut archive = read_json(&self.archive_record());
        assert_eq!(archive["containers_ran"], true, "{archive}");
        archive["state"] = Value::from(state);
        write_text(&self.archive_record(), &archive.to_string());
        if same {
            kept["state"] = serde_json::json!({ "retiring": { "archive": archive["id"] } });
            write_text(&self.record(), &kept.to_string());
        } else {
            created(&self.setup, "triage");
        }
        self.fill();
    }

    /// Archives `triage` and restores it, and writes the archive's record
    /// and pin back, as a restore that stopped before it deleted them leaves
    /// them. The archive's record says that containers had run only when
    /// `containers_ran`, and the restored workspace has run them since.
    fn finished_archive(&self, containers_ran: bool) {
        let (exit, document) = self.json(&["archive", "-w", "triage", "--yes"]);
        assert_eq!(exit, 0, "{document}");
        let mut archive = read_json(&self.archive_record());
        assert_eq!(archive["state"], "archived", "{archive}");
        archive["containers_ran"] = Value::from(containers_ran);
        let (exit, document) = self.json(&["restore", "triage", "--yes"]);
        assert_eq!(exit, 0, "{document}");
        assert_eq!(archive["workspace_id"], self.id(), "{archive}");
        fs::create_dir_all(self.archive_record().parent().unwrap()).unwrap();
        write_text(&self.archive_record(), &archive.to_string());
        self.pin(&archive, true);
        self.fill();
    }

    /// Writes the mark that a restore keeps in the archive's record into the
    /// record that [`Leftover::finished_archive`] wrote back, as a restore
    /// that was killed after it wrote the workspace's record and before it
    /// cleared the mark leaves it.
    fn mark_restoring(&self) {
        let mut archive = read_json(&self.archive_record());
        archive["restoring"] = serde_json::json!({
            "directory": true, "agents": true, "marker": true, "clones": 1
        });
        write_text(&self.archive_record(), &archive.to_string());
    }

    /// Checks that `failure` says in its message, which prints before the
    /// first step, that the commands of an archive can delete the directory of
    /// `triage`, where it is, and to move files out of it.
    fn assert_names_directory(&self, failure: &Value, case: &str) {
        let message = failure["message"].as_str().unwrap();
        let directory = self.setup.workspace("triage");
        let warning = format!(
            " The removal of that archive and a restore of triage can also delete the workspace's directory \"{}\", so first move the files that you want to keep out of it",
            directory.display()
        );
        let (_, after) = message
            .split_once(&warning)
            .unwrap_or_else(|| panic!("{case}: the failure has no warning: {message}"));
        assert!(!after.contains("mxv "), "{case}: {message}");
    }

    /// Writes the pin of the first checkout of `archive` when `there`, and
    /// deletes it otherwise.
    fn pin(&self, archive: &Value, there: bool) {
        let checkout = &archive["checkouts"][0];
        let text = |key: &str| checkout[key].as_str();
        let holder = Path::new(text("mirror").or_else(|| text("source")).unwrap());
        let pin = text("pin").unwrap();
        if there {
            git(holder, &["update-ref", pin, text("commit").unwrap()]);
        } else {
            git(holder, &["update-ref", "-d", pin]);
        }
    }

    /// Returns the directory that stops a removal while mxv cannot write
    /// it, or `None` when docker is what stops the removal.
    fn locked(&self, blocked: Blocked) -> Option<PathBuf> {
        let dir = match blocked {
            Blocked::RunFiles => self.run_files(),
            Blocked::Volumes => return None,
            Blocked::ServiceData => self.services(&self.id()),
            Blocked::Logs => self.logs(&self.id()),
        };
        Some(dir.join("locked"))
    }

    fn logs(&self, id: &str) -> PathBuf {
        self.setup.root().join("state/mxv/phase/logs").join(id)
    }

    /// Removes `triage` while `blocked` stops the removal, ends what
    /// stopped it, and returns the failure.
    fn unfinished(&self, blocked: Blocked) -> Value {
        let in_use = self.setup.root().join("in-use");
        let locked = self.locked(blocked);
        match &locked {
            Some(locked) => {
                fs::create_dir_all(locked).unwrap();
                write_text(&locked.join("file"), "");
                set_mode(locked, 0o555);
            }
            None => write_text(&in_use, ""),
        }
        let (exit, document) = self.json(&["remove", "triage", "--delete-volumes", "--yes"]);
        match &locked {
            Some(locked) => set_mode(locked, 0o755),
            None => fs::remove_file(&in_use).unwrap(),
        }
        assert_eq!(exit, 1, "{blocked:?}: {document}");
        assert_eq!(document["code"], "mxv::remove::unfinished", "{document}");
        assert!(!self.record().exists(), "{document}");
        document
    }

    /// Runs each of `commands`, such as `mxv repair triage`, with `--yes`.
    fn run_each(&self, commands: &[String]) {
        for command in commands {
            let args: Vec<&str> = command.split(' ').skip(1).chain(["--yes"]).collect();
            let (exit, document) = self.json(&args);
            assert_eq!(exit, 0, "{command}: {document}");
        }
    }

    /// Checks that nothing of the workspace id `id` remains, and no run
    /// files of `triage`.
    fn assert_gone(&self, id: &str, case: &str) {
        assert!(!self.run_files().exists(), "{case}: the run files remain");
        assert!(
            !self.services(id).exists(),
            "{case}: the service data remains"
        );
        let volume = format!("phase-{}.data", volume_hash(id));
        assert!(
            !self.volumes.join(volume).exists(),
            "{case}: the docker volume remains"
        );
        assert!(!self.logs(id).exists(), "{case}: the logs remain");
    }

    /// Checks that `mxv repair --orphans` finds nothing that no record
    /// names, docker volumes included.
    fn assert_no_orphans(&self, case: &str) {
        let (exit, document) = self.json(&["repair", "--orphans", "--delete-volumes", "--dry-run"]);
        assert_eq!(exit, 0, "{case}: {document}");
        assert_eq!(
            document["data"]["orphans"],
            serde_json::json!([]),
            "{case}: {document}"
        );
    }
}

/// Returns the JSON document in the file `path`.
fn read_json(path: &Path) -> Value {
    serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap()
}

fn set_mode(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt as _;
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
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

/// Returns the command lines of the steps of `failure`, in order.
fn in_order(failure: &Value) -> Vec<String> {
    let others = failure["alternatives"].as_array().into_iter().flatten();
    std::iter::once(&failure["recovery"])
        .chain(others)
        .map(|step| {
            let step = if step["kind"] == "after" {
                &step["then"]
            } else {
                step
            };
            step["call"].as_str().unwrap().to_owned()
        })
        .collect()
}

#[test]
fn an_unfinished_removal_beside_its_stopped_archive_names_the_commands_that_delete_everything() {
    let aside = &[
        "mxv repair triage",
        "mxv repair --orphans --delete-aside",
        "mxv repair --orphans --delete-volumes",
    ][..];
    for (state, pinned, expected) in [
        ("retiring", true, aside),
        ("retired", false, aside),
        (
            "retired",
            true,
            &[
                "mxv archive --workspace triage",
                "mxv remove --archived triage --delete-volumes",
                "mxv repair --orphans --delete-volumes",
            ][..],
        ),
    ] {
        for blocked in [Blocked::RunFiles, Blocked::Volumes] {
            let leftover = Leftover::new();
            let id = leftover.id();
            leftover.stopped_archive(state, true);
            leftover.pin(&read_json(&leftover.archive_record()), pinned);

            let failure = leftover.unfinished(blocked);

            let case = format!("{state}, pinned: {pinned}, {blocked:?}");
            let message = failure["message"].as_str().unwrap();
            assert!(message.contains("archive of triage"), "{case}: {message}");
            leftover.assert_names_directory(&failure, &case);
            let commands = in_order(&failure);
            assert_eq!(commands, expected, "{case}");
            leftover.run_each(&commands);
            leftover.assert_gone(&id, &case);
            assert!(!leftover.archive_record().exists(), "{case}");
            let (exit, document) = leftover.json(&["repair", "--orphans", "--dry-run"]);
            assert_eq!(exit, 0, "{case}: {document}");
            assert_eq!(
                document["data"]["orphans"],
                serde_json::json!([]),
                "{case}: {document}"
            );
        }
    }
}

#[test]
fn an_unfinished_removal_beside_its_finished_archive_names_the_commands_that_delete_everything() {
    // `mxv remove --archived` deletes docker volumes only when the archive
    // says that containers had run, and it never deletes run files.
    let archived = "mxv remove --archived triage";
    let archived_volumes = "mxv remove --archived triage --delete-volumes";
    let kept = "mxv restore triage --dry-run";
    let orphans = "mxv repair --orphans";
    let orphan_volumes = "mxv repair --orphans --delete-volumes";
    for (blocked, containers_ran, expected) in [
        (
            Blocked::RunFiles,
            true,
            &[kept, archived_volumes, orphans][..],
        ),
        (Blocked::Logs, true, &[kept, archived_volumes, orphans]),
        (Blocked::Volumes, true, &[kept, archived_volumes]),
        (Blocked::ServiceData, true, &[kept, archived]),
        (Blocked::RunFiles, false, &[kept, archived, orphan_volumes]),
        (Blocked::Volumes, false, &[kept, archived, orphan_volumes]),
        (Blocked::ServiceData, false, &[kept, archived]),
    ] {
        let case = format!("{blocked:?}, containers ran: {containers_ran}");
        let leftover = Leftover::new();
        let id = leftover.id();
        leftover.finished_archive(containers_ran);

        let failure = leftover.unfinished(blocked);

        assert_eq!(in_order(&failure), expected, "{case}");
        assert_eq!(failure["alternatives"][0]["then"]["kind"], "terminal");
        let message = failure["message"].as_str().unwrap();
        assert!(
            !message.contains("until a repair deletes"),
            "{case}: {message}"
        );
        leftover.assert_names_directory(&failure, &case);
        leftover.run_each(&in_order(&failure));
        leftover.assert_gone(&id, &case);
        assert!(!leftover.archive_record().exists(), "{case}");
        leftover.assert_no_orphans(&case);
    }
}

#[test]
fn an_unfinished_removal_beside_the_archive_of_a_killed_restore_names_the_directory_that_goes_with_it()
 {
    // `mxv remove --archived` deletes the workspace's directory only when
    // the archive still has the mark of a restore, and the failure says in
    // both cases that it can.
    for (marked, command) in [(true, "remove"), (true, "restore"), (false, "remove")] {
        let case = format!("marked: {marked}, {command}");
        let leftover = Leftover::new();
        let note = leftover.setup.workspace("triage").join("note.txt");
        write_text(&note, "archived\n");
        leftover.finished_archive(true);
        // The archive's own copy of the file, which such a restore keeps.
        let copies = leftover.archive_record().with_file_name("root");
        fs::create_dir_all(&copies).unwrap();
        write_text(&copies.join("note.txt"), "archived\n");
        if marked {
            leftover.mark_restoring();
        }
        write_text(&note, "edited\n");

        let failure = leftover.unfinished(Blocked::Volumes);

        assert_eq!(fs::read_to_string(&note).unwrap(), "edited\n", "{case}");
        leftover.assert_names_directory(&failure, &case);
        let commands = in_order(&failure);
        assert_eq!(
            commands,
            [
                "mxv restore triage --dry-run",
                "mxv remove --archived triage --delete-volumes"
            ],
            "{case}"
        );
        // The note is the person's when no restore marked the directory as
        // its own, so the directory is in the way of a restore.
        let check = failure["recovery"]["repair"].as_str().unwrap();
        let in_the_way = check.starts_with("move the workspace's directory out of the way, ");
        assert_eq!(in_the_way, !marked, "{case}: {check}");
        if in_the_way {
            let aside = leftover.setup.root().join("aside");
            fs::rename(note.parent().unwrap(), &aside).unwrap();
            leftover.run_each(&commands[..1]);
            fs::rename(&aside, note.parent().unwrap()).unwrap();
        }
        let commands = &commands[usize::from(in_the_way)..];
        if command == "restore" {
            leftover.run_each(&["mxv restore triage".to_owned()]);
            assert_eq!(fs::read_to_string(&note).unwrap(), "archived\n", "{case}");
        } else {
            leftover.run_each(commands);
            assert_eq!(note.exists(), !marked, "{case}");
        }
    }
}

#[test]
fn an_unfinished_removal_beside_a_retired_archive_names_the_repair_for_volumes_that_the_archive_keeps()
 {
    let leftover = Leftover::new();
    let id = leftover.id();
    leftover.stopped_archive("retired", true);
    let mut archive = read_json(&leftover.archive_record());
    archive["containers_ran"] = Value::from(false);
    write_text(&leftover.archive_record(), &archive.to_string());

    let failure = leftover.unfinished(Blocked::Volumes);

    let commands = in_order(&failure);
    let (last, first) = commands.split_last().unwrap();
    leftover.run_each(first);
    let volume = leftover
        .volumes
        .join(format!("phase-{}.data", volume_hash(&id)));
    assert!(volume.exists());
    assert_eq!(last, "mxv repair --orphans --delete-volumes");
    leftover.run_each(std::slice::from_ref(last));
    leftover.assert_gone(&id, "retired, no container ran");
    leftover.assert_no_orphans("retired, no container ran");
}

#[test]
fn an_unfinished_removal_without_an_archive_names_only_the_repair_that_deletes_everything() {
    for (blocked, remain, them, command, lists) in [
        (
            Blocked::RunFiles,
            "Its run files, its docker volumes and its service data",
            "remain until a repair deletes them",
            "mxv repair --orphans --delete-volumes",
            "lists everything",
        ),
        (
            Blocked::Volumes,
            "Its docker volumes and its service data",
            "remain until a repair deletes them",
            "mxv repair --orphans --delete-volumes",
            "lists everything",
        ),
        (
            Blocked::ServiceData,
            "Its service data",
            "remains until a repair deletes it",
            "mxv repair --orphans",
            "keeps docker data volumes, lists everything else",
        ),
    ] {
        let case = format!("{blocked:?}");
        let leftover = Leftover::new();
        let id = leftover.id();

        let failure = leftover.unfinished(blocked);

        let message = failure["message"].as_str().unwrap();
        let services = failure["fields"]["services"].as_str().unwrap();
        // A deletion that stopped inside the service data may have deleted
        // the cluster already, in the order that the file system lists.
        let held = if Path::new(services).join("postgres").exists() {
            ", which holds the PostgreSQL cluster and its secret,"
        } else {
            assert_eq!(case, "ServiceData");
            ""
        };
        assert!(
            message.ends_with(&format!(
                ". {remain} at \"{services}\"{held} {them}. That repair {lists} that no record names, including what other removed workspaces left, and deletes it after you confirm, except that it keeps each archive that a repair moved aside and what that archive holds; with `--dry-run` it only lists"
            )),
            "{case}: {message}"
        );
        assert_eq!(
            in_order(&failure),
            [&format!("{command} --dry-run"), command],
            "{case}: {failure}"
        );
        assert_eq!(failure["alternatives"][0]["then"]["kind"], "terminal");
        leftover.run_each(&[command.to_owned()]);
        leftover.assert_gone(&id, &case);
        leftover.assert_no_orphans(&case);
    }
}

#[test]
fn an_unfinished_removal_that_left_only_its_run_directory_keeps_the_finished_archive() {
    let leftover = Leftover::new();
    let id = leftover.id();
    leftover.finished_archive(false);
    fs::remove_file(leftover.run_files().join(".containers")).unwrap();
    fs::remove_dir_all(&leftover.volumes).unwrap();
    fs::create_dir(&leftover.volumes).unwrap();
    fs::remove_dir_all(leftover.services(&id)).unwrap();

    let failure = leftover.unfinished(Blocked::RunFiles);

    let command = "mxv repair --orphans";
    assert_eq!(
        in_order(&failure),
        [&format!("{command} --dry-run"), command],
        "{failure}"
    );
    assert_eq!(failure["alternatives"][0]["then"]["kind"], "terminal");
    let message = failure["message"].as_str().unwrap();
    assert!(
        message.contains(". Its run files remain until a repair deletes them. "),
        "{message}"
    );
    leftover.run_each(&[command.to_owned()]);
    leftover.assert_gone(&id, "the run directory alone");
    assert!(leftover.archive_record().exists());
}

#[test]
fn an_unfinished_removal_whose_finished_archive_holds_only_the_logs_names_the_archive() {
    let leftover = Leftover::new();
    let id = leftover.id();
    leftover.finished_archive(false);
    fs::remove_file(leftover.run_files().join(".containers")).unwrap();
    fs::remove_dir_all(&leftover.volumes).unwrap();
    fs::create_dir(&leftover.volumes).unwrap();
    fs::remove_dir_all(leftover.services(&id)).unwrap();

    let failure = leftover.unfinished(Blocked::Logs);

    let commands = in_order(&failure);
    assert_eq!(
        commands,
        [
            "mxv restore triage --dry-run",
            "mxv remove --archived triage",
            "mxv repair --orphans"
        ]
    );
    leftover.run_each(&commands);
    leftover.assert_gone(&id, "the logs");
}

#[test]
fn the_finished_archive_that_an_unfinished_removal_names_can_be_kept_and_a_dry_run_checks_its_commits()
 {
    for pinned in [true, false] {
        let leftover = Leftover::new();
        let id = leftover.id();
        leftover.finished_archive(true);
        let failure = leftover.unfinished(Blocked::Volumes);
        assert_eq!(
            failure["recovery"],
            serde_json::json!({
                "kind": "after",
                "repair": "keep the archive, with which the docker volumes and the service data stay, and check that the commits that a restore needs are still there",
                "then": {"kind": "run", "call": "mxv restore triage --dry-run"},
            }),
            "{failure}"
        );
        // A restore deletes the pins before the record, so it may have
        // stopped between them.
        leftover.pin(&read_json(&leftover.archive_record()), pinned);

        // While the archive stays, so does what it holds.
        leftover.run_each(&["mxv repair --orphans --delete-volumes".to_owned()]);
        assert!(leftover.services(&id).join("secret").exists());
        let volume = format!("phase-{}.data", volume_hash(&id));
        assert!(leftover.volumes.join(volume).exists());

        let expected = i32::from(!pinned);
        let (exit, document) = leftover.json(&["restore", "triage", "--dry-run"]);
        assert_eq!(exit, expected, "{document}");
        let (exit, document) = leftover.json(&["restore", "triage", "--yes"]);
        assert_eq!(exit, expected, "{document}");
        assert_eq!(leftover.record().exists(), pinned, "{document}");
    }
}

#[test]
fn an_unfinished_removal_whose_run_files_an_older_stopped_archive_holds_names_the_commands_that_delete_them()
 {
    for (state, first) in [
        ("retiring", "mxv repair triage"),
        ("retired", "mxv archive --workspace triage"),
    ] {
        let leftover = Leftover::new();
        leftover.stopped_archive(state, false);
        let newer = leftover.id();

        let failure = leftover.unfinished(Blocked::RunFiles);

        leftover.assert_names_directory(&failure, state);
        let commands = in_order(&failure);
        assert_eq!(
            commands,
            [first, "mxv repair --orphans --delete-volumes"],
            "{state}"
        );
        leftover.run_each(&commands);
        leftover.assert_gone(&newer, state);
        let check = failure["alternatives"][0]["repair"].as_str().unwrap();
        assert!(
            check.ends_with(", and keeps each archive that a repair moved aside"),
            "{state}: {check}"
        );
        // The first command moved a `retiring` archive aside.
        let kept = leftover.text(&["repair", "--orphans", "--dry-run"]);
        assert_eq!(
            kept.contains("an archive that mxv repair moved aside"),
            state == "retiring",
            "{state}: {kept}"
        );
    }
}

#[test]
fn an_unfinished_removal_that_no_stopped_archive_holds_back_runs_repair_orphans() {
    // An older archive of the name holds only the run files, which are
    // gone when the docker volumes are what mxv cannot delete.
    for (older, blocked) in [
        (None, Blocked::RunFiles),
        (None, Blocked::Volumes),
        (Some("retiring"), Blocked::Volumes),
        (Some("retired"), Blocked::Volumes),
    ] {
        let leftover = Leftover::new();
        if let Some(state) = older {
            leftover.stopped_archive(state, false);
        }
        let id = leftover.id();

        let failure = leftover.unfinished(blocked);

        let command = "mxv repair --orphans --delete-volumes";
        assert_eq!(
            in_order(&failure),
            [&format!("{command} --dry-run"), command],
            "{failure}"
        );
        assert_eq!(failure["alternatives"][0]["then"]["kind"], "terminal");
        let message = failure["message"].as_str().unwrap();
        assert!(!message.contains("archive of triage"), "{message}");
        leftover.run_each(&[command.to_owned()]);
        leftover.assert_gone(&id, &format!("{older:?}, {blocked:?}"));
    }
}

#[test]
fn the_dry_run_that_an_unfinished_removal_names_lists_what_other_removed_workspaces_left() {
    let leftover = Leftover::new();
    let id = leftover.id();
    // The other id has logs, so its volumes are part of the item of the logs.
    let other = "0123456789abcdef0123456789abcdef";
    let volumes = [
        leftover.volume(other, "books"),
        leftover.volume(other, "photos"),
    ];
    leftover.service_data(other);
    let logs = leftover
        .setup
        .root()
        .join("state/mxv/phase/logs")
        .join(other);
    fs::create_dir_all(&logs).unwrap();

    let failure = leftover.unfinished(Blocked::Volumes);

    let message = failure["message"].as_str().unwrap();
    assert!(
        message.contains("including what other removed workspaces left"),
        "{message}"
    );
    assert!(
        message.ends_with("; with `--dry-run` it only lists"),
        "{message}"
    );
    let call = failure["recovery"]["call"].as_str().unwrap();
    let args: Vec<&str> = call.split(' ').skip(1).collect();
    let listed = leftover.text(&args);
    for name in volumes
        .iter()
        .chain([&format!("phase-{}.data", volume_hash(&id))])
    {
        assert!(listed.contains(name.as_str()), "{name}: {listed}");
        assert!(leftover.volumes.join(name).exists(), "{name}: {listed}");
    }
    for id in [id.as_str(), other] {
        let dir = leftover.services(id);
        assert!(listed.contains(&dir.display().to_string()), "{listed}");
        assert!(dir.exists(), "{listed}");
    }
}

#[test]
fn the_repair_without_delete_volumes_that_an_unfinished_removal_names_keeps_docker_data_volumes() {
    let leftover = Leftover::new();
    let other = "0123456789abcdef0123456789abcdef";
    let volume = leftover.volume(other, "books");
    leftover.service_data(other);

    let failure = leftover.unfinished(Blocked::ServiceData);

    let message = failure["message"].as_str().unwrap();
    assert!(
        message.contains("That repair keeps docker data volumes, lists everything else that no record names, including what other removed workspaces left"),
        "{message}"
    );
    let calls = in_order(&failure);
    assert_eq!(
        calls,
        ["mxv repair --orphans --dry-run", "mxv repair --orphans"],
        "{failure}"
    );
    let (exit, document) = leftover.json(&["repair", "--orphans", "--dry-run"]);
    assert_eq!(exit, 0, "{document}");
    let listed = document.to_string();
    let services = leftover.services(other);
    assert!(
        listed.contains(&services.display().to_string()),
        "{document}"
    );
    assert!(!listed.contains(&volume), "{document}");
    leftover.run_each(&calls[1..]);
    assert!(!services.exists());
    assert!(leftover.volumes.join(&volume).exists());
}

#[test]
fn remove_refuses_a_workspace_that_a_process_outside_phase_works_in_and_names_it() {
    let setup = Setup::new();
    let workspace = created(&setup, "reading-list");
    #[expect(
        clippy::disallowed_methods,
        reason = "the test starts a process outside mxv whose working directory is in the workspace"
    )]
    let mut child = std::process::Command::new("sleep")
        .arg("30")
        .current_dir(workspace.join("app"))
        .spawn()
        .unwrap();
    let (exit, document) = setup.json(&["remove", "reading-list", "--yes"]);
    child.kill().unwrap();
    child.wait().unwrap();
    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["code"], "mxv::remove::in_use");
    assert!(
        document.to_string().contains(&child.id().to_string()),
        "{document}"
    );
    assert!(workspace.join("app").is_dir());
    assert_eq!(document["recovery"]["then"]["kind"], "retry", "{document}");
    let repair = document["recovery"]["repair"].as_str().unwrap();
    assert!(
        repair.starts_with(
            "stop that process or move it out of the workspace; the same command also deletes"
        ),
        "{document}"
    );
    assert_eq!(
        document["alternatives"][0]["then"],
        serde_json::json!({"kind": "terminal", "call": "mxv remove reading-list --force"}),
        "{document}"
    );
}

#[test]
fn a_forced_remove_removes_a_workspace_that_a_process_outside_phase_works_in() {
    let setup = Setup::new();
    let workspace = created(&setup, "reading-list");
    #[expect(
        clippy::disallowed_methods,
        reason = "the test starts a process outside mxv whose working directory is in the workspace"
    )]
    let mut child = std::process::Command::new("sleep")
        .arg("30")
        .current_dir(workspace.join("app"))
        .spawn()
        .unwrap();
    let (exit, document) = setup.json(&["remove", "reading-list", "--force", "--yes"]);
    child.kill().unwrap();
    child.wait().unwrap();
    assert_eq!(exit, 0, "{document}");
    assert!(!workspace.exists());
}

#[test]
fn remove_without_yes_and_without_a_terminal_asks_for_yes() {
    let setup = Setup::new();
    let workspace = created(&setup, "reading-list");
    let (exit, document) = setup.json(&["remove", "reading-list"]);
    assert_eq!(exit, 1);
    assert_eq!(document["code"], "mxv::confirmation::needs_yes");
    assert!(workspace.exists());
}

#[test]
fn remove_refuses_a_workspace_with_an_untracked_file_unless_forced() {
    let setup = Setup::new();
    let workspace = created(&setup, "reading-list");
    write(&workspace.join("app").join("notes.md"));
    let (exit, document) = setup.json(&["remove", "reading-list", "--yes"]);
    assert_eq!(exit, 1);
    assert_eq!(document["code"], "mxv::workspace::dirty");
    assert_eq!(document["fields"]["changes"][0], "app: ?? notes.md");
    assert!(workspace.join("app").join("notes.md").exists());
    let (exit, document) = setup.json(&["remove", "reading-list", "--yes", "--force"]);
    assert_eq!(exit, 0, "{document}");
    assert!(!workspace.exists());
}

#[test]
fn remove_refuses_a_workspace_with_an_uncommitted_change() {
    let setup = Setup::new();
    let workspace = created(&setup, "reading-list");
    let checkout = workspace.join("app");
    write(&checkout.join("notes.md"));
    git(&checkout, &["add", "notes.md"]);
    let (exit, document) = setup.json(&["remove", "reading-list", "--yes"]);
    assert_eq!(exit, 1);
    assert_eq!(document["code"], "mxv::workspace::dirty");
}

#[test]
fn remove_keeps_a_branch_with_unmerged_commits_unless_forced() {
    let setup = Setup::new();
    let workspace = worktrees(&setup, "reading-list");
    git(
        &workspace.join("app"),
        &["commit", "--quiet", "--allow-empty", "-m", "Work"],
    );
    let (exit, document) = setup.json(&["remove", "reading-list", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(
        document["data"]["checkouts"][0]["branch_fate"],
        "kept_unmerged"
    );
    assert_eq!(document["data"]["checkouts"][0]["unmerged_commits"], 1);
    assert!(!git(&setup.clone, &["branch", "--list", "reading-list"]).is_empty());
}

#[test]
fn force_discards_changes_but_keeps_an_unmerged_branch() {
    let setup = Setup::new();
    let workspace = worktrees(&setup, "reading-list");
    let checkout = workspace.join("app");
    git(
        &checkout,
        &["commit", "--quiet", "--allow-empty", "-m", "Work"],
    );
    write(&checkout.join("notes.md"));
    let (exit, document) = setup.json(&["remove", "reading-list", "--yes", "--force"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(
        document["data"]["checkouts"][0]["branch_fate"],
        "kept_unmerged"
    );
    assert_eq!(document["data"]["discarded"][0], "app: ?? notes.md");
    assert!(!workspace.exists());
    assert!(!git(&setup.clone, &["branch", "--list", "reading-list"]).is_empty());
}

#[test]
fn delete_unmerged_deletes_a_branch_with_unmerged_commits_and_counts_them() {
    let setup = Setup::new();
    let workspace = created(&setup, "reading-list");
    for _ in 0..2 {
        git(
            &workspace.join("app"),
            &["commit", "--quiet", "--allow-empty", "-m", "Work"],
        );
    }
    let (exit, document) = setup.json(&["remove", "reading-list", "--yes", "--delete-unmerged"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(
        document["data"]["checkouts"][0]["branch_fate"],
        "deleted_unmerged"
    );
    assert_eq!(document["data"]["checkouts"][0]["unmerged_commits"], 2);
    assert!(git(&setup.clone, &["branch", "--list", "reading-list"]).is_empty());
}

#[test]
fn remove_refuses_an_ignored_env_file_but_deletes_an_ignored_target_directory() {
    let setup = Setup::new();
    write_text(&setup.clone.join(".git/info/exclude"), ".env\ntarget/\n");
    let workspace = created(&setup, "reading-list");
    let checkout = workspace.join("app");
    write(&checkout.join(".env"));
    fs::create_dir_all(checkout.join("target")).unwrap();
    write(&checkout.join("target").join("mxv"));
    let (exit, document) = setup.json(&["remove", "reading-list", "--yes"]);
    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["code"], "mxv::workspace::ignored_files");
    assert_eq!(document["fields"]["paths"][0], "app: .env");
    assert!(checkout.join(".env").exists());

    fs::remove_file(checkout.join(".env")).unwrap();
    let (exit, document) = setup.json(&["remove", "reading-list", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(document["data"]["disposable"][0], "app: target/");
    assert!(!workspace.exists());
}

#[test]
fn remove_refuses_commits_on_a_detached_head_unless_unmerged_commits_may_be_deleted() {
    let setup = Setup::new();
    let workspace = worktrees(&setup, "reading-list");
    let checkout = workspace.join("app");
    git(&checkout, &["switch", "--quiet", "--detach"]);
    git(
        &checkout,
        &["commit", "--quiet", "--allow-empty", "-m", "Lost"],
    );
    let (exit, document) = setup.json(&["remove", "reading-list", "--yes", "--force"]);
    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["code"], "mxv::checkout::unreachable_commits");
    assert_eq!(document["fields"]["commits"], 1);
    let (exit, document) = setup.json(&["remove", "reading-list", "--yes", "--delete-unmerged"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(document["data"]["checkouts"][0]["stray_commits"], 1);
}

#[test]
fn without_mxv_root_or_a_config_file_new_puts_the_workspace_in_the_data_directory() {
    let setup = Setup::new();
    let (exit, document) =
        Setup::run_json(setup.without_mxv_root(&["new", "reading-list", "--repo", "app"]));
    assert_eq!(exit, 0, "{document}");
    let root = setup.root().join("data/mxv/workspaces");
    assert_eq!(document["data"]["root"], root.display().to_string());
    assert_eq!(document["data"]["root_source"], "default");
    assert!(root.join("reading-list").join("app").exists());
}

#[test]
fn the_config_file_root_names_the_root_and_show_reports_it() {
    let setup = Setup::new();
    setup.config("root = \"~/work\"\n");
    let (exit, document) =
        Setup::run_json(setup.without_mxv_root(&["new", "reading-list", "--repo", "app"]));
    assert_eq!(exit, 0, "{document}");
    let root = setup.root().join("home/work");
    assert_eq!(document["data"]["root"], root.display().to_string());
    assert_eq!(document["data"]["root_source"], "config");
    let (exit, shown) = Setup::run_json(setup.without_mxv_root(&["show", "reading-list"]));
    assert_eq!(exit, 0, "{shown}");
    assert_eq!(shown["data"][0]["root_source"], "config");
    assert_eq!(
        shown["data"][0]["path"],
        root.join("reading-list").display().to_string()
    );
}

#[test]
fn mxv_root_wins_over_the_config_file() {
    let setup = Setup::new();
    setup.config("root = \"~/work\"\n");
    let (exit, document) = setup.json(&["new", "reading-list", "--repo", "app"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(document["data"]["root_source"], "env");
    assert!(setup.workspace("reading-list").exists());
}

#[test]
fn a_config_file_with_an_unknown_key_fails_with_config_invalid_naming_the_file_and_line() {
    let setup = Setup::new();
    setup.config("root = \"/srv\"\nroots = \"/srv\"\n");
    let (exit, document) =
        Setup::run_json(setup.without_mxv_root(&["new", "reading-list", "--repo", "app"]));
    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["code"], "mxv::config::invalid");
    assert_eq!(document["fields"]["line"], 2);
    assert_eq!(
        document["fields"]["path"],
        setup
            .root()
            .join("config/mxv/config.toml")
            .display()
            .to_string()
    );
}

#[test]
fn a_relative_root_in_the_config_file_fails_with_config_invalid() {
    let setup = Setup::new();
    setup.config("root = \"work\"\n");
    let (exit, document) =
        Setup::run_json(setup.without_mxv_root(&["new", "reading-list", "--repo", "app"]));
    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["code"], "mxv::config::invalid");
    assert_eq!(document["fields"]["line"], 1);
}

#[test]
fn a_relative_mxv_root_fails_with_relative_root() {
    let setup = Setup::new();
    let (exit, document) = Setup::run_json(
        setup
            .without_mxv_root(&["new", "reading-list", "--repo", "app"])
            .env("MXV_ROOT", "work"),
    );
    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["code"], "mxv::environment::relative_root");
}

#[test]
fn changing_the_root_later_leaves_existing_workspaces_where_they_are() {
    let setup = Setup::new();
    let workspace = created(&setup, "reading-list");
    setup.config("root = \"~/elsewhere\"\n");
    let (exit, shown) = Setup::run_json(setup.without_mxv_root(&["show", "reading-list"]));
    assert_eq!(exit, 0, "{shown}");
    assert_eq!(shown["data"][0]["path"], workspace.display().to_string());
    let (exit, listed) = Setup::run_json(setup.without_mxv_root(&["list"]));
    assert_eq!(exit, 0, "{listed}");
    assert_eq!(listed["data"][0]["path"], workspace.display().to_string());
    let (exit, document) =
        Setup::run_json(setup.without_mxv_root(&["new", "triage", "--repo", "app"]));
    assert_eq!(exit, 0, "{document}");
    assert!(setup.root().join("home/elsewhere/triage/app").exists());
    let (exit, document) =
        Setup::run_json(setup.without_mxv_root(&["remove", "reading-list", "--yes"]));
    assert_eq!(exit, 0, "{document}");
    assert!(!workspace.exists());
}

#[test]
fn list_reports_a_corrupt_record_and_still_lists_the_other_workspaces() {
    let setup = Setup::new();
    created(&setup, "reading-list");
    write_text(
        &setup.root().join("state/mxv/workspaces/broken.json"),
        "not json",
    );
    let (exit, listed) = setup.json(&["list"]);
    assert_eq!(exit, 1, "{listed}");
    assert_eq!(listed["total"], 2);
    assert_eq!(listed["data"][0]["name"], "broken");
    assert_ne!(listed["data"][0]["problem"], "");
    let record = setup.root().join("state/mxv/workspaces/broken.json");
    assert_eq!(
        listed["data"][0]["repair"],
        format!(
            "move \"{}\" aside by hand; mxv never deletes a record it cannot read",
            record.display()
        )
    );
    assert_eq!(listed["data"][1]["name"], "reading-list");
    assert_eq!(listed["data"][1]["problem"], "");
    assert_eq!(listed["data"][1]["repair"], "");
}

/// Returns the JSON record of the workspace `name` in the state directory.
fn record(setup: &Setup, name: &str) -> Value {
    let path = setup
        .root()
        .join(format!("state/mxv/workspaces/{name}.json"));
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}

#[test]
fn list_json_prints_the_stable_id_that_the_workspace_record_holds() {
    let setup = Setup::new();
    created(&setup, "reading-list");
    let id = record(&setup, "reading-list")["id"].clone();
    assert!(id.is_string(), "the record holds no id: {id}");
    let (exit, listed) = setup.json(&["list", "--full"]);
    assert_eq!(exit, 0, "{listed}");
    assert_eq!(listed["data"][0]["id"], id, "{listed}");
}

#[test]
fn list_json_fields_name_and_id_prints_the_id() {
    let setup = Setup::new();
    created(&setup, "reading-list");
    let id = record(&setup, "reading-list")["id"].clone();
    let (exit, listed) = setup.json(&["list", "--fields", "name,id"]);
    assert_eq!(exit, 0, "{listed}");
    assert_eq!(
        listed["data"][0],
        serde_json::json!({"name": "reading-list", "id": id}),
        "{listed}"
    );
}

#[test]
fn show_json_prints_the_same_id_as_list() {
    let setup = Setup::new();
    created(&setup, "reading-list");
    let (exit, listed) = setup.json(&["list", "--full"]);
    assert_eq!(exit, 0, "{listed}");
    let (exit, shown) = setup.json(&["show", "reading-list", "--full"]);
    assert_eq!(exit, 0, "{shown}");
    assert!(shown["data"][0]["id"].is_string(), "{shown}");
    assert_eq!(shown["data"][0]["id"], listed["data"][0]["id"]);
}

#[test]
fn new_json_prints_the_id_that_it_wrote_in_the_record() {
    let setup = Setup::new();
    let (exit, document) = setup.json(&["new", "reading-list", "--repo", "app", "--full"]);
    assert_eq!(exit, 0, "{document}");
    let id = record(&setup, "reading-list")["id"].clone();
    assert!(id.is_string(), "the record holds no id: {id}");
    assert_eq!(document["data"]["id"], id, "{document}");
}

#[test]
fn a_record_without_an_id_lists_with_a_null_id_and_list_leaves_the_record_unchanged() {
    let setup = Setup::new();
    created(&setup, "reading-list");
    let path = setup.root().join("state/mxv/workspaces/reading-list.json");
    let mut legacy = record(&setup, "reading-list");
    legacy.as_object_mut().unwrap().remove("id");
    write_text(&path, &serde_json::to_string_pretty(&legacy).unwrap());
    let before = fs::read(&path).unwrap();
    let (exit, listed) = setup.json(&["list", "--full"]);
    assert_eq!(exit, 0, "{listed}");
    assert_eq!(listed["data"][0]["name"], "reading-list", "{listed}");
    let row = listed["data"][0].as_object().unwrap();
    assert_eq!(row.get("id"), Some(&Value::Null), "{listed}");
    assert_eq!(fs::read(&path).unwrap(), before, "list rewrote the record");
}

#[test]
fn a_dry_run_of_new_prints_a_null_id() {
    let setup = Setup::new();
    let (exit, document) = setup.json(&[
        "new",
        "reading-list",
        "--repo",
        "app",
        "--dry-run",
        "--full",
    ]);
    assert_eq!(exit, 0, "{document}");
    let row = document["data"].as_object().unwrap();
    assert_eq!(row.get("id"), Some(&Value::Null), "{document}");
}

#[test]
fn an_unreadable_record_lists_with_a_null_id() {
    let setup = Setup::new();
    created(&setup, "reading-list");
    write_text(
        &setup.root().join("state/mxv/workspaces/broken.json"),
        "not json",
    );
    let (exit, listed) = setup.json(&["list", "--full"]);
    assert_eq!(exit, 1, "{listed}");
    assert_eq!(listed["data"][0]["name"], "broken", "{listed}");
    let row = listed["data"][0].as_object().unwrap();
    assert_eq!(row.get("id"), Some(&Value::Null), "{listed}");
}

#[test]
fn the_default_list_table_has_no_id_column() {
    let setup = Setup::new();
    created(&setup, "reading-list");
    let header = |args: &[&str]| -> Vec<String> {
        let (exit, text) = setup.text(args);
        assert_eq!(exit, 0, "{text}");
        let first = text.lines().next().unwrap_or_default().to_owned();
        first.split_whitespace().map(str::to_owned).collect()
    };
    assert!(!header(&["list"]).contains(&"ID".to_owned()));
    assert!(header(&["list", "--long"]).contains(&"ID".to_owned()));
}

#[test]
fn a_workspace_whose_checkouts_are_all_gone_names_remove_which_removes_it() {
    let setup = Setup::new();
    created(&setup, "reading-list");
    let workspace = created(&setup, "triage");
    fs::remove_dir_all(&workspace).unwrap();
    let (exit, listed) = setup.json(&["list"]);
    assert_eq!(exit, 1, "{listed}");
    let triage = &listed["data"][0];
    assert_eq!(triage["name"], "triage", "{listed}");
    assert_eq!(triage["problem"], "every checkout directory is gone");
    assert_eq!(triage["repair"], "mxv remove triage");
    assert_eq!(listed["data"][1]["name"], "reading-list", "{listed}");
    let (exit, document) = setup.json(&["remove", "triage", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    let (exit, listed) = setup.json(&["list"]);
    assert_eq!(exit, 0, "{listed}");
    assert_eq!(listed["total"], 1, "{listed}");
}

#[test]
fn a_dry_run_of_remove_changes_nothing() {
    let setup = Setup::new();
    let workspace = created(&setup, "reading-list");
    let (exit, text) = setup.text(&["remove", "reading-list", "--dry-run"]);
    assert_eq!(exit, 0);
    assert!(text.contains("would remove the checkout"), "{text}");
    assert!(workspace.join("app").exists());
    assert_eq!(setup.json(&["list"]).1["total"], 1);
}

#[test]
fn removing_a_gone_name_has_nothing_to_do() {
    let setup = Setup::new();
    let (exit, document) = setup.json(&["remove", "missing", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(document["data"]["state"], "unchanged", "{document}");
    assert_eq!(document["data"]["name"], "missing", "{document}");
    let (exit, text) = setup.text(&["remove", "missing", "--yes"]);
    assert_eq!(exit, 0, "{text}");
    assert_eq!(
        text.trim(),
        "There is no workspace named missing, so there is nothing to do."
    );
    // A removal that finished leaves the name gone, so a second one has
    // nothing to do either.
    created(&setup, "reading-list");
    let (exit, document) = setup.json(&["remove", "reading-list", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(document["data"]["state"], "done", "{document}");
    let (exit, document) = setup.json(&["remove", "reading-list", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(document["data"]["state"], "unchanged", "{document}");
}

/// Writes a small file at `path`, as a person working in a checkout would.
fn write(path: &Path) {
    write_text(path, "notes");
}

/// Writes `text` to the file at `path`, as a person editing a file by hand
/// would.
fn write_text(path: &Path, text: &str) {
    #[expect(
        clippy::disallowed_methods,
        reason = "the test writes a file that a person would write by hand"
    )]
    fs::write(path, text).unwrap();
}

/// Creates, in `root`, a bare repository `empty.git` with no commits and a
/// clone of it named `fresh`, as a brand-new repository has. Returns the
/// clone's path.
fn empty_repository(root: &Path) -> PathBuf {
    git(
        root,
        &[
            "init",
            "--quiet",
            "--bare",
            "--initial-branch=main",
            "empty.git",
        ],
    );
    git(root, &["clone", "--quiet", "empty.git", "fresh"]);
    root.join("fresh")
}

#[test]
fn remove_refuses_a_checkout_locked_for_another_reason_and_names_git_worktree_unlock() {
    let setup = Setup::new();
    let workspace = worktrees(&setup, "reading-list");
    let checkout = workspace.join("app");
    git(
        &setup.clone,
        &[
            "worktree",
            "lock",
            "--reason",
            "in use",
            checkout.to_str().unwrap(),
        ],
    );
    let (exit, document) = setup.json(&["remove", "reading-list", "--yes", "--force"]);
    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["code"], "mxv::checkout::locked");
    assert_eq!(document["fields"]["reason"], "in use");
    let repair = document["recovery"]["repair"].as_str().unwrap();
    assert!(repair.contains("worktree unlock"), "{document}");
    assert!(checkout.exists());
}

#[test]
fn remove_keeps_a_branch_whose_base_is_gone_and_reports_an_unknown_count() {
    let setup = Setup::new();
    let workspace = worktrees(&setup, "reading-list");
    git(
        &setup.clone,
        &["update-ref", "-d", "refs/remotes/origin/main"],
    );
    let (exit, document) = setup.json(&["remove", "reading-list", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(
        document["data"]["checkouts"][0]["branch_fate"],
        "kept_unmerged"
    );
    assert!(document["data"]["checkouts"][0]["unmerged_commits"].is_null());
    assert!(!workspace.exists());
    assert!(!git(&setup.clone, &["branch", "--list", "reading-list"]).is_empty());
}

/// Returns the words after `mxv` of `line`, a command line that mxv
/// printed, such as `mxv remove notes --force --yes`, and fails the test
/// when the line does not start with `mxv`.
fn words(line: &str) -> Vec<&str> {
    let mut words = line.split_whitespace();
    assert_eq!(words.next(), Some("mxv"), "{line}");
    words.collect()
}

/// Returns the text between the first pair of backticks in `text` that
/// starts with `start`.
fn quoted<'a>(text: &'a str, start: &str) -> &'a str {
    text.split('`')
        .skip(1)
        .step_by(2)
        .find(|quoted| quoted.starts_with(start))
        .unwrap_or_else(|| panic!("no `{start}...` in {text}"))
}

#[test]
fn a_dry_run_leaves_the_removal_that_deletes_an_unmerged_branch_to_a_person_and_it_runs() {
    let setup = Setup::new();
    let workspace = worktrees(&setup, "reading-list");
    git(
        &workspace.join("app"),
        &["commit", "--quiet", "--allow-empty", "-m", "Work"],
    );
    let (exit, text) = setup.text(&["remove", "reading-list", "--dry-run"]);
    assert_eq!(exit, 0, "{text}");
    let line = quoted(&text, "mxv");
    assert_eq!(line, "mxv remove reading-list --delete-unmerged");
    assert!(text.contains("let a person run"), "{text}");
    // A person answers the question at a terminal, and the test with `--yes`.
    let (exit, result) = setup.json(&[&words(line)[..], &["--yes"]].concat());
    assert_eq!(exit, 0, "{result}");
    assert_eq!(
        result["data"]["checkouts"][0]["branch_fate"],
        "deleted_unmerged"
    );
    assert!(git(&setup.clone, &["branch", "--list", "reading-list"]).is_empty());
}

#[test]
fn a_removal_that_keeps_an_unmerged_branch_names_the_git_command_that_deletes_it() {
    let setup = Setup::new();
    let workspace = worktrees(&setup, "reading-list");
    git(
        &workspace.join("app"),
        &["commit", "--quiet", "--allow-empty", "-m", "Work"],
    );
    let (exit, text) = setup.text(&["remove", "reading-list", "--yes"]);
    assert_eq!(exit, 0, "{text}");
    let start = format!("git -C {} branch", setup.clone.display());
    let line = quoted(&text, &start);
    assert_eq!(
        line,
        format!("git -C {} branch -D reading-list", setup.clone.display())
    );
    let words: Vec<&str> = line.split_whitespace().skip(1).collect();
    git(&setup.root(), &words);
    assert!(git(&setup.clone, &["branch", "--list", "reading-list"]).is_empty());
}

/// Returns every reference and worktree of the clone `app`, which a
/// workspace of clones never changes.
fn repository_state(setup: &Setup) -> String {
    let refs = git(&setup.clone, &["for-each-ref"]);
    let worktrees = git(&setup.clone, &["worktree", "list", "--porcelain"]);
    format!("{refs}\n{worktrees}")
}

#[test]
fn new_makes_a_clone_with_its_own_git_directory_whose_origin_is_the_repositorys_origin() {
    let setup = Setup::new();
    let before = repository_state(&setup);
    let workspace = created(&setup, "reading-list");
    let checkout = workspace.join("app");
    assert!(checkout.join(".git").is_dir());
    let origin = git(&checkout, &["remote", "get-url", "origin"]);
    assert_eq!(
        Path::new(origin.trim()),
        setup.root().join("origin.git").as_path()
    );
    assert_eq!(repository_state(&setup), before);
    let (exit, shown) = setup.json(&["show", "reading-list", "--full"]);
    assert_eq!(exit, 0, "{shown}");
    assert_eq!(shown["data"][0]["kind"], "clone", "{shown}");
    let mirror = shown["data"][0]["checkouts"][0]["mirror"].as_str().unwrap();
    let mirrors = setup.root().join("data").join("mxv").join("mirrors");
    assert!(Path::new(mirror).starts_with(&mirrors), "{shown}");
    assert!(Path::new(mirror).join("HEAD").is_file());
}

#[test]
fn removing_a_clone_keeps_its_mirror_and_leaves_the_repository_as_it_was() {
    let setup = Setup::new();
    let workspace = created(&setup, "reading-list");
    let before = repository_state(&setup);
    let mirrors = setup.root().join("data").join("mxv").join("mirrors");
    let (exit, document) = setup.json(&["remove", "reading-list", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(document["data"]["checkouts"][0]["branch_fate"], "deleted");
    assert!(!workspace.exists());
    assert!(fs::read_dir(&mirrors).unwrap().next().is_some());
    assert_eq!(repository_state(&setup), before);
}

#[test]
fn remove_refuses_a_clone_with_unpushed_commits_and_leaves_their_deletion_to_a_person() {
    let setup = Setup::new();
    let workspace = created(&setup, "reading-list");
    git(
        &workspace.join("app"),
        &["commit", "--quiet", "--allow-empty", "-m", "Work"],
    );
    let (exit, document) = setup.json(&["remove", "reading-list", "--yes"]);
    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["code"], "mxv::checkout::unpushed_commits");
    assert_eq!(document["fields"]["commits"], 1);
    assert!(workspace.exists());
    assert_eq!(
        document["alternatives"][1]["then"],
        serde_json::json!({"kind": "terminal", "call": "mxv remove reading-list --delete-unmerged"}),
        "{document}"
    );
}

/// A commit in a clone that `mxv new` made starts no `git maintenance`.
/// Git's automatic maintenance runs detached in the clone for a moment
/// after the command that started it returns, so the in-use check of an
/// `mxv remove` straight after the commit would count it.
#[test]
fn a_commit_in_a_new_clone_starts_no_detached_git_maintenance() {
    let setup = Setup::new();
    let workspace = created(&setup, "reading-list");
    let trace = setup.root().join("trace2.txt");
    let output = std::process::Command::new("git")
        .arg("-C")
        .arg(workspace.join("app"))
        .args(["commit", "--quiet", "--allow-empty", "-m", "Work"])
        .env("PATH", PATH)
        .envs(GIT_ENV.iter().copied())
        .env("GIT_TRACE2", &trace)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let traced = fs::read_to_string(&trace).unwrap();
    assert!(!traced.contains("maintenance run"), "{traced}");
}

#[test]
fn remove_deletes_a_clone_whose_commits_are_pushed() {
    let setup = Setup::new();
    let workspace = created(&setup, "reading-list");
    let checkout = workspace.join("app");
    git(
        &checkout,
        &["commit", "--quiet", "--allow-empty", "-m", "Work"],
    );
    git(&checkout, &["push", "--quiet", "origin", "reading-list"]);
    let (exit, document) = setup.json(&["remove", "reading-list", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    assert!(!workspace.exists());
}

#[test]
fn remove_refuses_a_clone_with_a_stash_and_leaves_its_deletion_to_a_person() {
    let setup = Setup::new();
    let workspace = created(&setup, "reading-list");
    let checkout = workspace.join("app");
    write(&checkout.join("notes.md"));
    git(
        &checkout,
        &["stash", "push", "--quiet", "--include-untracked"],
    );
    let (exit, document) = setup.json(&["remove", "reading-list", "--yes"]);
    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["code"], "mxv::checkout::stashes");
    assert_eq!(document["fields"]["stashes"], 1);
    assert_eq!(
        document["alternatives"][1]["then"],
        serde_json::json!({"kind": "terminal", "call": "mxv remove reading-list --force"}),
        "{document}"
    );
    let (exit, text) = setup.text(&["remove", "reading-list", "--force", "--dry-run"]);
    assert_eq!(exit, 0, "{text}");
    assert!(
        text.contains("mxv would delete 1 stash entry from the checkout"),
        "{text}"
    );
}

#[test]
fn new_fails_with_mirror_fetch_failed_when_the_origin_is_gone_and_leaves_nothing() {
    let setup = Setup::new();
    fs::remove_dir_all(setup.root().join("origin.git")).unwrap();
    let (exit, document) = setup.json(&["new", "reading-list", "--repo", "app"]);
    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["code"], "mxv::mirror::fetch_failed");
    assert!(
        document["fields"]["origin"]
            .as_str()
            .unwrap()
            .ends_with("origin.git")
    );
    assert!(!setup.workspace("reading-list").exists());
    let (_, listed) = setup.json(&["list"]);
    assert_eq!(listed["total"], 0, "{listed}");
}

/// The most time that a `mxv new` whose fetch fails may take: far less
/// than the fetch deadline of 120 seconds, so a fetch that waited on a
/// question until the deadline ended it fails the test.
const AT_ONCE: std::time::Duration = std::time::Duration::from_secs(30);

#[test]
fn new_over_ssh_that_would_prompt_fails_with_the_ssh_code_names_the_remote_and_leaves_nothing() {
    let setup = Setup::new();
    let ssh = fake_ssh(&setup.root(), &setup.root().join("origin.git"));
    git(&setup.clone, &["remote", "set-url", "origin", SSH_ORIGIN]);
    let started = std::time::Instant::now();
    let (exit, document) = Setup::run_json(
        setup
            .command(&["new", "reading-list", "--repo", "app"])
            .env("GIT_SSH_COMMAND", ssh.command("deny")),
    );
    assert!(started.elapsed() < AT_ONCE, "{:?}", started.elapsed());
    assert_eq!(exit, 1, "{document}\n{}", ssh.logged());
    assert_eq!(document["code"], "mxv::ssh::authentication_failed");
    assert_eq!(document["fields"]["remote"], SSH_ORIGIN);
    assert_eq!(document["fields"]["host"], "example.invalid");
    assert_eq!(document["fields"]["message"], "Permission denied.");
    let repair = document["recovery"]["repair"].as_str().unwrap();
    assert!(
        repair.contains("`ssh -G git@example.invalid`"),
        "{document}"
    );
    assert!(!repair.contains("ssh-add"), "{document}");
    assert!(!setup.workspace("reading-list").exists());
    let (_, listed) = setup.json(&["list"]);
    assert_eq!(listed["total"], 0, "{listed}");
}

#[test]
fn new_keeps_the_ssh_command_the_person_set_in_the_environment() {
    let setup = Setup::new();
    let ssh = fake_ssh(&setup.root(), &setup.root().join("origin.git"));
    git(&setup.clone, &["remote", "set-url", "origin", SSH_ORIGIN]);
    let (exit, document) = Setup::run_json(
        setup
            .command(&["new", "reading-list", "--repo", "app"])
            .env("GIT_SSH_COMMAND", ssh.command("accept")),
    );
    assert_eq!(exit, 0, "{document}\n{}", ssh.logged());
    let logged = ssh.logged();
    assert!(logged.contains("args: accept "), "{logged}");
    assert!(!logged.contains("BatchMode"), "{logged}");
    assert!(logged.contains("SSH_ASKPASS=false\n"), "{logged}");
    assert!(logged.contains("SSH_ASKPASS_REQUIRE=force\n"), "{logged}");
    let checkout = setup.workspace("reading-list").join("app");
    let origin = git(&checkout, &["remote", "get-url", "origin"]);
    assert_eq!(origin.trim(), SSH_ORIGIN);
}

/// Starts an HTTP server on a free local port that answers every request
/// with `401 Unauthorized` and a request for a password, and returns its
/// port. The server runs until the test's process ends.
fn password_server() -> u16 {
    use std::io::{Read as _, Write as _};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut request = Vec::new();
            let mut buffer = [0_u8; 1024];
            while !request.windows(4).any(|window| window == b"\r\n\r\n") {
                match stream.read(&mut buffer) {
                    Ok(0) | Err(_) => break,
                    Ok(read) => request.extend_from_slice(buffer.get(..read).unwrap_or_default()),
                }
            }
            let _ = stream.write_all(
                b"HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Basic realm=\"app\"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            );
        }
    });
    port
}

#[test]
fn new_over_https_that_needs_a_password_still_fails_at_once_with_mirror_fetch_failed() {
    let setup = Setup::new();
    let url = format!("http://127.0.0.1:{}/acme/app.git", password_server());
    git(&setup.clone, &["remote", "set-url", "origin", &url]);
    let started = std::time::Instant::now();
    let (exit, document) = setup.json(&["new", "reading-list", "--repo", "app"]);
    assert!(started.elapsed() < AT_ONCE, "{:?}", started.elapsed());
    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["code"], "mxv::mirror::fetch_failed", "{document}");
    assert_eq!(document["fields"]["origin"], url);
    assert!(!setup.workspace("reading-list").exists());
}

#[test]
fn remove_succeeds_without_contacting_an_origin_that_is_gone() {
    let setup = Setup::new();
    let workspace = created(&setup, "reading-list");
    fs::remove_dir_all(setup.root().join("origin.git")).unwrap();
    let (exit, document) = setup.json(&["remove", "reading-list", "--dry-run"]);
    assert_eq!(exit, 0, "{document}");
    assert!(workspace.exists());
    let (exit, document) = setup.json(&["remove", "reading-list", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    assert!(!workspace.exists());
}

#[test]
fn a_failed_fetch_never_prints_the_credentials_of_the_origin_url() {
    let setup = Setup::new();
    let token = "s3cr3t-token";
    let url = format!("http://someone:{token}@127.0.0.1:9/app.git");
    git(
        &setup.root().join("app"),
        &["remote", "set-url", "origin", &url],
    );
    let (exit, document) = setup.json(&["new", "reading-list", "--repo", "app"]);
    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["code"], "mxv::mirror::fetch_failed");
    assert_eq!(document["fields"]["origin"], "http://127.0.0.1:9/app.git");
    assert!(!document.to_string().contains(token), "{document}");
    let output = setup
        .command(&["new", "reading-list", "--repo", "app"])
        .output()
        .unwrap();
    let printed = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(printed.contains("127.0.0.1:9"), "{printed}");
    assert!(!printed.contains(token), "{printed}");
}

#[test]
fn list_and_show_read_a_workspace_of_worktrees_beside_a_clone() {
    let setup = Setup::new();
    worktrees(&setup, "inbox-ingest");
    created(&setup, "reading-list");
    let (exit, listed) = setup.json(&["list", "--long"]);
    assert_eq!(exit, 0, "{listed}");
    let kinds: Vec<&Value> = listed["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| &row["kind"])
        .collect();
    assert_eq!(kinds, ["worktree", "clone"], "{listed}");
    let (exit, shown) = setup.json(&["show", "inbox-ingest", "--full"]);
    assert_eq!(exit, 0, "{shown}");
    assert_eq!(shown["data"][0]["kind"], "worktree", "{shown}");
    assert!(shown["data"][0]["checkouts"][0]["mirror"].is_null());
}

#[test]
fn remove_of_a_workspace_of_worktrees_removes_the_worktree_and_its_merged_branch() {
    let setup = Setup::new();
    let workspace = worktrees(&setup, "auth-tenants-users");
    let (exit, document) = setup.json(&["remove", "auth-tenants-users", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(document["data"]["checkouts"][0]["branch_fate"], "deleted");
    assert!(!workspace.exists());
    assert!(git(&setup.clone, &["branch", "--list", "auth-tenants-users"]).is_empty());
    assert!(!git(&setup.clone, &["worktree", "list"]).contains("auth-tenants-users"));
}

/// Writes `text` as the template `name` in `$XDG_CONFIG_HOME/mxv/templates`.
fn template(setup: &Setup, name: &str, text: &str) -> PathBuf {
    let dir = setup.root().join("config").join("mxv").join("templates");
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join(name);
    write_text(&path, text);
    path
}

/// Returns a template for the fixture's origin, with `body` before its
/// `[template]` table and a table of another tool after it.
fn app_template(setup: &Setup, body: &str) -> String {
    format!(
        "{body}\n[template]\norigins = [\"{}\"]\n\n[app]\nname = \"app\"\n",
        setup.root().join("origin.git").display()
    )
}

#[test]
fn new_copies_the_manifest_file_it_is_given_above_the_checkout() {
    let setup = Setup::new();
    let file = setup.root().join("reading-list.toml");
    write_text(&file, "ports = [\"web\"]\n\n[app]\nname = \"app\"\n");
    let (exit, document) = setup.json(&[
        "new",
        "reading-list",
        "--repo",
        "app",
        "--manifest",
        "reading-list.toml",
        "--long",
    ]);
    assert_eq!(exit, 0, "{document}");
    let workspace = setup.workspace("reading-list");
    assert_eq!(document["data"]["manifest"], "workspace", "{document}");
    assert_eq!(
        document["data"]["manifest_path"],
        workspace.join("mxv.toml").display().to_string()
    );
    assert_eq!(
        document["data"]["manifest_from"],
        file.display().to_string()
    );
    assert_eq!(
        fs::read_to_string(workspace.join("mxv.toml")).unwrap(),
        "ports = [\"web\"]\n\n[app]\nname = \"app\"\n"
    );
}

#[test]
fn new_copies_the_template_of_the_origin_without_its_template_table() {
    let setup = Setup::new();
    let path = template(
        &setup,
        "app.toml",
        &app_template(&setup, "ports = [\"web\"]\n"),
    );
    template(
        &setup,
        "other.toml",
        "[template]\norigins = [\"github.com/acme/other\"]\n",
    );
    let (exit, document) = setup.json(&["new", "reading-list", "--repo", "app"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(document["data"]["manifest"], "workspace", "{document}");
    assert_eq!(
        document["data"]["manifest_from"],
        path.display().to_string()
    );
    let copied = fs::read_to_string(setup.workspace("reading-list").join("mxv.toml")).unwrap();
    assert!(!copied.contains("[template]"), "{copied}");
    assert!(copied.contains("ports = [\"web\"]"), "{copied}");
    assert!(copied.contains("[app]\nname = \"app\"\n"), "{copied}");
    let (exit, shown) = setup.json(&["show", "reading-list", "--long"]);
    assert_eq!(exit, 0, "{shown}");
    assert_eq!(shown["data"][0]["manifest"], "workspace", "{shown}");
    assert_eq!(shown["data"][0]["ports"], serde_json::json!({}), "{shown}");
}

#[test]
fn a_dry_run_names_the_template_it_would_copy_and_writes_nothing() {
    let setup = Setup::new();
    let path = template(&setup, "app.toml", &app_template(&setup, ""));
    let (exit, document) = setup.json(&["new", "reading-list", "--repo", "app", "--dry-run"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(document["data"]["manifest"], "workspace", "{document}");
    assert_eq!(
        document["data"]["manifest_from"],
        path.display().to_string()
    );
    assert!(!setup.workspace("reading-list").exists());
}

#[test]
fn list_and_show_name_the_manifest_that_each_workspace_reads() {
    let setup = Setup::new();
    created(&setup, "bare");
    write_text(&setup.clone.join("mxv.toml"), "ports = [\"api\"]\n");
    git(&setup.clone, &["add", "mxv.toml"]);
    git(&setup.clone, &["commit", "--quiet", "-m", "Add a manifest"]);
    git(&setup.clone, &["push", "--quiet", "origin", "HEAD"]);
    created(&setup, "repository");
    let file = setup.root().join("own.toml");
    write_text(&file, "ports = [\"web\"]\n");
    let (exit, document) = setup.json(&["new", "own", "--repo", "app", "--manifest", "own.toml"]);
    assert_eq!(exit, 0, "{document}");
    let (exit, listed) = setup.json(&["list", "--long"]);
    assert_eq!(exit, 0, "{listed}");
    let rows: Vec<(String, String, Value)> = listed["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| {
            (
                row["name"].as_str().unwrap().to_owned(),
                row["manifest"].as_str().unwrap().to_owned(),
                row["manifest_path"].clone(),
            )
        })
        .collect();
    assert_eq!(
        rows,
        [
            ("bare".to_owned(), "none".to_owned(), Value::Null),
            (
                "own".to_owned(),
                "workspace".to_owned(),
                Value::from(
                    setup
                        .workspace("own")
                        .join("mxv.toml")
                        .display()
                        .to_string()
                )
            ),
            (
                "repository".to_owned(),
                "repository".to_owned(),
                Value::from(
                    setup
                        .workspace("repository")
                        .join("app/mxv.toml")
                        .display()
                        .to_string()
                )
            ),
        ],
        "{listed}"
    );
    let (exit, text) = setup.text(&["status", "-w", "own", "--long"]);
    assert_eq!(exit, 0, "{text}");
    assert!(
        text.contains("The manifest is the workspace manifest"),
        "{text}"
    );
    let (exit, status) = setup.json(&["status", "-w", "repository"]);
    assert_eq!(exit, 0, "{status}");
    assert!(
        status.to_string().contains("\"manifest\":\"repository\""),
        "{status}"
    );
}

#[test]
fn new_fails_when_two_templates_list_the_origin_and_creates_nothing() {
    let setup = Setup::new();
    let first = template(&setup, "a.toml", &app_template(&setup, ""));
    let second = template(&setup, "b.toml", &app_template(&setup, ""));
    let (exit, document) = setup.json(&["new", "reading-list", "--repo", "app"]);
    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["code"], "mxv::template::ambiguous", "{document}");
    assert_eq!(
        document["fields"]["templates"],
        serde_json::json!([first.display().to_string(), second.display().to_string()])
    );
    assert!(!setup.workspace("reading-list").exists());
}

#[test]
fn new_fails_on_a_malformed_template_of_the_origin_and_names_it() {
    let setup = Setup::new();
    let text = format!(
        "[template]\norigins = [\"{}\"]\nports = [\"web\"]\n",
        setup.root().join("origin.git").display()
    );
    let path = template(&setup, "broken.toml", &text);
    let (exit, document) = setup.json(&["new", "reading-list", "--repo", "app"]);
    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["code"], "mxv::template::invalid", "{document}");
    assert_eq!(document["fields"]["path"], path.display().to_string());
    assert!(!setup.workspace("reading-list").exists());
}

#[test]
fn new_skips_a_malformed_template_of_no_known_origin_and_warns_about_it() {
    let setup = Setup::new();
    let path = template(&setup, "broken.toml", "ports = [\"web\"]\n");
    let (exit, document) = setup.json(&["new", "reading-list", "--repo", "app"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(document["data"]["manifest"], "none", "{document}");
    let warnings = document["data"]["warnings"].as_str().unwrap();
    assert!(
        warnings.contains(&format!("mxv skipped the template \"{}\"", path.display())),
        "{document}"
    );
}

#[test]
fn new_never_copies_a_template_that_is_a_symbolic_link() {
    let setup = Setup::new();
    let real = setup.root().join("real.toml");
    write_text(&real, &app_template(&setup, "disposable = [\"data/\"]\n"));
    let dir = setup.root().join("config").join("mxv").join("templates");
    fs::create_dir_all(&dir).unwrap();
    std::os::unix::fs::symlink(&real, dir.join("app.toml")).unwrap();
    let (exit, document) = setup.json(&["new", "reading-list", "--repo", "app"]);
    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["code"], "mxv::template::invalid", "{document}");
    assert!(document.to_string().contains("symbolic link"), "{document}");
    assert!(!setup.workspace("reading-list").exists());
}

#[test]
fn new_refuses_a_manifest_file_from_a_repository_or_from_another_workspace() {
    let setup = Setup::new();
    write_text(&setup.clone.join("mxv.toml"), "disposable = [\"data/\"]\n");
    let (exit, document) = setup.json_in(
        &setup.clone,
        &["new", "m1", "--repo", ".", "--manifest", "mxv.toml"],
    );
    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["code"], "mxv::manifest::untrusted", "{document}");
    assert!(
        document["fields"]["reason"]
            .as_str()
            .unwrap()
            .contains("inside the git work tree"),
        "{document}"
    );
    assert!(!setup.workspace("m1").exists());
    created(&setup, "other");
    let planted = setup.workspace("other").join("app/planted.toml");
    write_text(&planted, "disposable = [\"data/\"]\n");
    let (exit, document) = setup.json(&[
        "new",
        "m2",
        "--repo",
        "app",
        "--manifest",
        planted.to_str().unwrap(),
    ]);
    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["code"], "mxv::manifest::untrusted", "{document}");
    assert!(!setup.workspace("m2").exists());
}

#[test]
fn a_workspace_manifest_that_links_to_the_repositorys_never_deletes_without_a_confirmation() {
    let setup = Setup::new();
    write_text(&setup.clone.join(".gitignore"), "data/\n");
    write_text(&setup.clone.join("mxv.toml"), "disposable = [\"data/\"]\n");
    git(&setup.clone, &["add", ".gitignore", "mxv.toml"]);
    git(
        &setup.clone,
        &["commit", "--quiet", "-m", "Declare data/ disposable"],
    );
    git(&setup.clone, &["push", "--quiet", "origin", "HEAD"]);
    created(&setup, "s");
    let workspace = setup.workspace("s");
    fs::create_dir_all(workspace.join("app/data")).unwrap();
    write_text(&workspace.join("app/data/file"), "");
    std::os::unix::fs::symlink("app/mxv.toml", workspace.join("mxv.toml")).unwrap();
    let (exit, shown) = setup.json(&["show", "s", "--long", "--sizes"]);
    assert_eq!(exit, 0, "{shown}");
    let paths = &shown["data"][0]["disposable_paths"];
    assert_eq!(paths[0]["path"], "data/", "{shown}");
    assert_eq!(paths[0]["source"], "manifest", "{shown}");
    let (exit, document) = setup.json(&["remove", "s", "--yes"]);
    assert_eq!(exit, 1, "{document}");
    assert_eq!(
        document["code"], "mxv::workspace::ignored_files",
        "{document}"
    );
    assert!(workspace.join("app/data/file").exists());
}

#[test]
fn new_fails_on_a_manifest_file_that_is_invalid_or_missing() {
    let setup = Setup::new();
    write_text(
        &setup.root().join("bad.toml"),
        "[processes.web]\nargv = \"npm\"\n",
    );
    let (exit, document) = setup.json(&[
        "new",
        "reading-list",
        "--repo",
        "app",
        "--manifest",
        "bad.toml",
    ]);
    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["code"], "mxv::manifest::invalid", "{document}");
    let (exit, document) = setup.json(&[
        "new",
        "reading-list",
        "--repo",
        "app",
        "--manifest",
        "missing.toml",
    ]);
    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["code"], "mxv::manifest::unreadable", "{document}");
    assert!(!setup.workspace("reading-list").exists());
}

#[test]
fn remove_deletes_the_workspace_manifest_with_the_workspace() {
    let setup = Setup::new();
    write_text(&setup.root().join("own.toml"), "ports = [\"web\"]\n");
    let (exit, document) = setup.json(&["new", "own", "--repo", "app", "--manifest", "own.toml"]);
    assert_eq!(exit, 0, "{document}");
    let manifest = setup.workspace("own").join("mxv.toml");
    let (exit, text) = setup.text(&["remove", "own", "--dry-run"]);
    assert_eq!(exit, 0, "{text}");
    assert!(
        text.contains(&format!(
            "mxv would delete the workspace manifest \"{}\".",
            manifest.display()
        )),
        "{text}"
    );
    let (exit, document) = setup.json(&["remove", "own", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(
        document["data"]["manifest_deleted"],
        manifest.display().to_string(),
        "{document}"
    );
    assert!(!setup.workspace("own").exists());
}

/// Sets the state of the record of the workspace `name` to `state`, as a
/// `mxv new` that stopped before its last write leaves `creating`.
fn set_state(setup: &Setup, name: &str, state: &str) {
    let path = setup
        .root()
        .join("state/mxv/workspaces")
        .join(format!("{name}.json"));
    let mut record: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    record["state"] = Value::from(state);
    write_text(&path, &serde_json::to_string_pretty(&record).unwrap());
}

#[test]
fn remove_and_a_forced_remove_remove_a_clone_workspace_that_mxv_new_did_not_finish() {
    for force in [false, true] {
        let setup = Setup::new();
        let workspace = created(&setup, "reading-list");
        set_state(&setup, "reading-list", "creating");
        let mut args = vec!["remove", "reading-list", "--yes"];
        if force {
            args.push("--force");
        }
        let (exit, document) = setup.json(&args);
        assert_eq!(exit, 0, "{force}: {document}");
        assert!(!workspace.exists(), "{force}: {document}");
        let (_, listed) = setup.json(&["list"]);
        assert_eq!(listed["data"].as_array().unwrap().len(), 0, "{listed}");
    }
}

#[test]
fn remove_and_a_forced_remove_remove_a_worktree_workspace_that_mxv_new_did_not_finish() {
    for force in [false, true] {
        let setup = Setup::new();
        let workspace = worktrees(&setup, "reading-list");
        let checkout = workspace.join("app");
        // `mxv new` locks a worktree as initializing while it adds it, so a
        // run that stopped there leaves the lock and the new branch.
        git(
            &setup.clone,
            &[
                "worktree",
                "lock",
                "--reason",
                "initializing",
                checkout.to_str().unwrap(),
            ],
        );
        set_state(&setup, "reading-list", "creating");
        let mut args = vec!["remove", "reading-list", "--yes"];
        if force {
            args.push("--force");
        }
        let (exit, document) = setup.json(&args);
        assert_eq!(exit, 0, "{force}: {document}");
        assert!(!workspace.exists(), "{force}: {document}");
        assert!(
            git(&setup.clone, &["branch", "--list", "reading-list"]).is_empty(),
            "{force}: {document}"
        );
        let (_, listed) = setup.json(&["list"]);
        assert_eq!(listed["data"].as_array().unwrap().len(), 0, "{listed}");
    }
}

/// Writes the file that lets the fake ssh of a test continue, when it
/// drops. A test that panics while the fake blocks then still ends, because
/// `std::thread::scope` waits for the blocked `mxv new` before it passes
/// the panic on.
struct Release(PathBuf);

impl Drop for Release {
    fn drop(&mut self) {
        write_text(&self.0, "");
    }
}

#[test]
fn a_remove_during_mxv_new_fails_busy_and_the_new_workspace_is_whole() {
    let setup = Setup::new();
    let root = setup.root();
    let blocked = root.join("ssh-blocked");
    let release = root.join("ssh-release");
    // The mirror's fetch runs after `mxv new` wrote the record, so this ssh
    // holds the creation open between its first write and its last.
    let program = root.join("blocking-ssh");
    write_text(
        &program,
        &format!(
            "#!/bin/sh\nfor word in \"$@\"; do [ \"$word\" = -G ] && exit 0; done\n: > '{blocked}'\nwhile [ ! -e '{release}' ]; do sleep 0.1; done\nexec git upload-pack '{origin}'\n",
            blocked = blocked.display(),
            release = release.display(),
            origin = root.join("origin.git").display(),
        ),
    );
    let made = Command::new("chmod")
        .args(["+x", &program.display().to_string()])
        .env("PATH", PATH)
        .output()
        .unwrap();
    assert!(made.status.success());
    git(&setup.clone, &["remote", "set-url", "origin", SSH_ORIGIN]);
    let record = root.join("state/mxv/workspaces/triage.json");

    let (creating, removed, refused) = std::thread::scope(|scope| {
        let creating = scope.spawn(|| {
            Setup::run_json(
                setup
                    .command(&["new", "triage", "--repo", "app"])
                    .env("GIT_SSH_COMMAND", program.display().to_string()),
            )
        });
        let released = Release(release.clone());
        let deadline = std::time::Instant::now() + AT_ONCE;
        while !blocked.exists() {
            assert!(!creating.is_finished(), "mxv new ended before it fetched");
            assert!(
                std::time::Instant::now() < deadline,
                "mxv new never fetched"
            );
            std::thread::yield_now();
        }
        assert!(record.exists(), "the record is written before the fetch");
        let removed = setup.json(&["remove", "triage", "--yes"]);
        let refused = [
            &["cd", "triage"][..],
            &["cd", "triage", "app"],
            &["run", "-w", "triage"],
            &["exec", "-w", "triage", "--", "true"],
        ]
        .map(|args| (args, setup.command(args).output().unwrap()));
        drop(released);
        (creating.join().unwrap(), removed, refused)
    });

    let (exit, document) = removed;
    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["code"], "mxv::workspace::busy", "{document}");
    for (args, output) in refused {
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert!(!output.status.success(), "{args:?}: {stderr}");
        assert!(output.stdout.is_empty(), "{args:?}");
        assert!(
            stderr.contains("mxv::workspace::busy"),
            "{args:?}: {stderr}"
        );
        assert!(
            stderr.contains("run the same command again"),
            "{args:?}: {stderr}"
        );
        assert!(!stderr.contains("mxv remove"), "{args:?}: {stderr}");
    }
    let (exit, document) = creating;
    assert_eq!(exit, 0, "{document}");
    let (exit, document) = setup.json(&["cd", "triage", "app"]);
    assert_eq!(exit, 0, "{document}");
    assert!(setup.workspace("triage").join("app").is_dir());
    let stored: Value = serde_json::from_str(&fs::read_to_string(&record).unwrap()).unwrap();
    assert_ne!(stored["state"], "creating", "{stored}");
}

#[test]
fn new_of_a_name_whose_workspace_is_locked_reports_exists_without_waiting() {
    let setup = Setup::new();
    created(&setup, "triage");
    let held = held_lock::hold(&setup.root().join("state/mxv"), "triage");
    let started = std::time::Instant::now();

    let (exit, document) = setup.json(&["new", "triage", "--repo", "app"]);

    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["code"], "mxv::workspace::exists", "{document}");
    assert!(
        started.elapsed() < std::time::Duration::from_secs(4),
        "mxv new waited {:?} for the lock",
        started.elapsed()
    );
    drop(held);
}

#[test]
fn a_dry_run_of_new_takes_no_lock() {
    let setup = Setup::new();
    let held = held_lock::hold(&setup.root().join("state/mxv"), "triage");
    let started = std::time::Instant::now();

    let (exit, document) = setup.json(&["new", "triage", "--repo", "app", "--dry-run"]);

    assert_eq!(exit, 0, "{document}");
    assert!(
        started.elapsed() < std::time::Duration::from_secs(4),
        "the dry run waited {:?} for the lock",
        started.elapsed()
    );
    drop(held);
    assert!(!setup.workspace("triage").exists());
}

/// Returns the `file://` URL of the bare origin of `setup`.
fn origin_url(setup: &Setup) -> String {
    format!("file://{}", setup.root().join("origin.git").display())
}

/// Returns the bare mirror that mxv keeps for the origin `key`, such as
/// `example.invalid/acme/app.git`.
fn mirror_of(setup: &Setup, key: &str) -> PathBuf {
    setup.root().join("data/mxv/mirrors").join(key)
}

#[test]
fn new_of_an_origin_url_clones_its_default_branch_on_a_new_branch() {
    let setup = Setup::new();
    let url = origin_url(&setup);
    let (exit, document) = setup.json(&["new", "reading-list", "--repo", &url]);
    assert_eq!(exit, 0, "{document}");
    let checkout = setup.workspace("reading-list").join("origin");
    assert_eq!(
        git(&checkout, &["branch", "--show-current"]).trim(),
        "reading-list"
    );
    assert_eq!(git(&checkout, &["remote", "get-url", "origin"]).trim(), url);
    assert_eq!(
        git(&checkout, &["rev-parse", "HEAD"]),
        git(&setup.root().join("origin.git"), &["rev-parse", "main"])
    );
    let (_, shown) = setup.json(&["show", "reading-list", "--full"]);
    let shown = &shown["data"][0]["checkouts"][0];
    assert_eq!(shown["base"], "refs/remotes/origin/main", "{shown}");
    assert_eq!(shown["source"], shown["mirror"], "{shown}");
}

#[test]
fn new_after_a_kill_during_git_init_makes_the_mirror_of_an_origin_again() {
    use std::os::unix::fs::PermissionsExt as _;
    let setup = Setup::new();
    let url = origin_url(&setup);
    // This git kills mxv during `git init` and leaves the mirror as a killed
    // `git init` can: with a config and no `HEAD`.
    let shim = setup.root().join("shim/git");
    fs::create_dir(shim.parent().unwrap()).unwrap();
    write_text(
        &shim,
        &format!(
            "#!/bin/sh\nfor word in \"$@\"; do\n  if [ \"$word\" = init ]; then\n    cd \"$2\" && printf '[core]\\n\\tbare = true\\n' >config && pwd >\"$HOME.killed\"\n    kill -9 $PPID\n    exit 1\n  fi\ndone\nPATH={PATH}\nexec git \"$@\"\n"
        ),
    );
    fs::set_permissions(&shim, fs::Permissions::from_mode(0o755)).unwrap();
    let new = ["new", "reading-list", "--repo", url.as_str()];
    let killed = setup
        .command(&new)
        .env(
            "PATH",
            format!("{}:{PATH}", shim.parent().unwrap().display()),
        )
        .output()
        .unwrap();
    assert_eq!(killed.status.code(), None, "{killed:?}");
    let mirror = fs::read_to_string(setup.root().join("home.killed")).unwrap();
    let mirror = Path::new(mirror.trim());
    assert!(mirror.starts_with(setup.root().join("data/mxv/mirrors")));
    assert!(mirror.join("config").is_file());
    assert!(!mirror.join("HEAD").exists());
    let (_, listed) = setup.json(&["list"]);
    assert_eq!(listed["total"], 0, "{listed}");

    let (exit, document) = setup.json(&new);

    assert_eq!(exit, 0, "{document}");
    assert!(mirror.join("HEAD").is_file());
    let checkout = setup.workspace("reading-list").join("origin");
    assert_eq!(
        git(&checkout, &["rev-parse", "HEAD"]),
        git(&setup.root().join("origin.git"), &["rev-parse", "main"])
    );
    let (_, shown) = setup.json(&["show", "reading-list", "--full"]);
    assert_eq!(
        shown["data"][0]["checkouts"][0]["mirror"],
        mirror.display().to_string(),
        "{shown}"
    );
}

#[test]
fn new_of_an_origin_url_with_as_names_the_folder() {
    let setup = Setup::new();
    let url = origin_url(&setup);
    let (exit, document) =
        setup.json(&["new", "reading-list", "--repo", &url, "--as", "dispatcher"]);
    assert_eq!(exit, 0, "{document}");
    assert!(
        setup
            .workspace("reading-list")
            .join("dispatcher/.git")
            .is_dir()
    );
}

#[test]
fn new_of_a_short_form_with_no_mirror_fetches_it_over_ssh() {
    let setup = Setup::new();
    let ssh = fake_ssh(&setup.root(), &setup.root().join("origin.git"));
    let (exit, document) = Setup::run_json(
        setup
            .command(&["new", "reading-list", "--repo", "example.invalid/acme/app"])
            .env("GIT_SSH_COMMAND", ssh.command("accept")),
    );
    assert_eq!(exit, 0, "{document}\n{}", ssh.logged());
    let logged = ssh.logged();
    assert!(logged.contains("git@example.invalid"), "{logged}");
    assert!(logged.contains("'/acme/app'"), "{logged}");
    let checkout = setup.workspace("reading-list").join("app");
    assert_eq!(
        git(&checkout, &["remote", "get-url", "origin"]).trim(),
        "ssh://git@example.invalid/acme/app"
    );
    assert!(
        mirror_of(&setup, "example.invalid/acme/app.git")
            .join("HEAD")
            .is_file()
    );
}

/// Returns the checkout `app` of the workspace `name` and the origin URL
/// that it records.
fn checkout_origin(setup: &Setup, name: &str) -> String {
    let checkout = setup.workspace(name).join("app");
    git(&checkout, &["remote", "get-url", "origin"])
        .trim()
        .to_owned()
}

#[test]
fn a_second_use_of_a_short_form_still_fetches_as_the_ssh_user() {
    let setup = Setup::new();
    let ssh = fake_ssh(&setup.root(), &setup.root().join("origin.git"));
    for name in ["first", "second"] {
        let (exit, document) = Setup::run_json(
            setup
                .command(&["new", name, "--repo", "example.invalid/acme/app"])
                .env("GIT_SSH_COMMAND", ssh.command("accept")),
        );
        assert_eq!(exit, 0, "{document}\n{}", ssh.logged());
        assert_eq!(
            checkout_origin(&setup, name),
            "ssh://git@example.invalid/acme/app"
        );
    }
    let logged = ssh.logged();
    let runs: Vec<&str> = logged.split("args: ").skip(1).collect();
    assert!(runs.len() >= 2, "{logged}");
    for run in runs {
        assert!(run.contains("git@example.invalid"), "{logged}");
    }
}

#[test]
fn a_short_form_fetches_as_the_user_of_the_repository_that_first_fetched_its_mirror() {
    let setup = Setup::new();
    let ssh = fake_ssh(&setup.root(), &setup.root().join("origin.git"));
    git(
        &setup.clone,
        &[
            "remote",
            "set-url",
            "origin",
            "git@example.invalid:acme/app.git",
        ],
    );
    let (exit, document) = Setup::run_json(
        setup
            .command(&["new", "first", "--repo", "app"])
            .env("GIT_SSH_COMMAND", ssh.command("accept")),
    );
    assert_eq!(exit, 0, "{document}\n{}", ssh.logged());
    fs::remove_file(&ssh.log).unwrap();
    let (exit, document) = Setup::run_json(
        setup
            .command(&["new", "second", "--repo", "example.invalid/acme/app"])
            .env("GIT_SSH_COMMAND", ssh.command("accept")),
    );
    assert_eq!(exit, 0, "{document}\n{}", ssh.logged());
    let logged = ssh.logged();
    assert!(logged.contains("git@example.invalid"), "{logged}");
    assert_eq!(
        checkout_origin(&setup, "second"),
        "git@example.invalid:acme/app.git"
    );
}

#[test]
fn a_short_form_keeps_the_recorded_user_and_never_the_password() {
    let setup = Setup::new();
    let ssh = fake_ssh(&setup.root(), &setup.root().join("origin.git"));
    git(
        &setup.clone,
        &[
            "remote",
            "set-url",
            "origin",
            "ssh://deploy:hunter2@example.invalid/acme/app.git",
        ],
    );
    let (exit, document) = Setup::run_json(
        setup
            .command(&["new", "first", "--repo", "app"])
            .env("GIT_SSH_COMMAND", ssh.command("accept")),
    );
    assert_eq!(exit, 0, "{document}\n{}", ssh.logged());
    let (exit, document) = Setup::run_json(
        setup
            .command(&["new", "second", "--repo", "example.invalid/acme/app"])
            .env("GIT_SSH_COMMAND", ssh.command("accept")),
    );
    assert_eq!(exit, 0, "{document}\n{}", ssh.logged());
    assert!(!document.to_string().contains("hunter2"), "{document}");
    assert_eq!(
        checkout_origin(&setup, "second"),
        "ssh://deploy@example.invalid/acme/app.git"
    );
    let mirror = mirror_of(&setup, "example.invalid/acme/app.git");
    for file in ["config", "FETCH_HEAD"] {
        let text = fs::read_to_string(mirror.join(file)).unwrap();
        assert!(!text.contains("hunter2"), "{file}: {text}");
    }
}

#[test]
fn a_token_in_an_origin_url_appears_nowhere_in_the_output() {
    let setup = Setup::new();
    let url = "https://someone:s3cr3t-token@example.invalid/acme/app.git";
    created(&setup, "reading-list");
    for args in [
        vec!["add", "-w", "reading-list", "--repo", url],
        vec![
            "add",
            "-w",
            "reading-list",
            "--repo",
            url,
            "--as",
            "Bad Folder",
        ],
        vec!["new", "other", "--repo", "app", "--repo", url],
        vec![
            "new", "other", "--repo", url, "--as", "x", "--repo", url, "--as", "x",
        ],
        vec![
            "new",
            "other",
            "--repo",
            "https://someone:s3cr3t-token@example.invalid",
        ],
    ] {
        for json in [true, false] {
            let mut command = setup.command(&args);
            if json {
                command = command.arg("--json");
            }
            let output = command.output().unwrap();
            let printed = format!(
                "{}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            assert_ne!(output.status.code(), Some(0), "{args:?}: {printed}");
            assert!(!printed.contains("s3cr3t-token"), "{args:?}: {printed}");
            assert!(!printed.contains("someone:"), "{args:?}: {printed}");
        }
    }
}

#[test]
fn an_existing_directory_named_like_a_short_form_is_read_as_a_path() {
    let setup = Setup::new();
    let nested = setup.root().join("example.invalid/acme");
    fs::create_dir_all(&nested).unwrap();
    git(&nested, &["clone", "--quiet", "../../origin.git", "app"]);
    let (exit, document) =
        setup.json(&["new", "reading-list", "--repo", "example.invalid/acme/app"]);
    assert_eq!(exit, 0, "{document}");
    let (_, shown) = setup.json(&["show", "reading-list", "--full"]);
    assert_eq!(
        shown["data"][0]["checkouts"][0]["source"],
        nested.join("app").display().to_string()
    );
    assert!(!mirror_of(&setup, "example.invalid").exists());
}

#[test]
fn a_dry_run_of_an_origin_fetches_nothing() {
    let setup = Setup::new();
    let url = origin_url(&setup);
    let (exit, document) = setup.json(&["new", "reading-list", "--repo", &url, "--dry-run"]);
    assert_eq!(exit, 0, "{document}");
    assert!(!setup.root().join("data/mxv/mirrors").exists());
    assert!(!setup.workspace("reading-list").exists());
}

#[test]
fn new_of_an_origin_without_a_default_branch_fails_naming_the_origin_and_leaves_no_record() {
    let setup = Setup::new();
    empty_repository(&setup.root());
    let url = format!("file://{}", setup.root().join("empty.git").display());
    let (exit, document) = setup.json(&["new", "reading-list", "--repo", &url, "--no-sweep"]);
    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["code"], "mxv::origin::no_default_branch");
    assert_eq!(document["fields"]["origin"], url);
    assert_eq!(
        document["recovery"],
        serde_json::json!({
            "kind": "program",
            "program": "git",
            "args": ["ls-remote", "--symref", url, "HEAD"],
            "run": format!("git ls-remote --symref {url} HEAD"),
        }),
        "{document}"
    );
    assert_eq!(
        document["alternatives"],
        serde_json::json!([{
            "kind": "after",
            "repair": format!("push a commit to the default branch of \"{url}\""),
            "then": {"kind": "retry"},
        }]),
        "{document}"
    );
    assert!(!setup.workspace("reading-list").exists());
    assert_eq!(setup.json(&["list"]).1["total"], 0);
}

#[test]
fn archive_and_restore_of_a_checkout_made_from_an_origin_keep_its_commits() {
    let setup = Setup::new();
    let url = origin_url(&setup);
    let (exit, document) = setup.json(&["new", "reading-list", "--repo", &url]);
    assert_eq!(exit, 0, "{document}");
    let checkout = setup.workspace("reading-list").join("origin");
    git(
        &checkout,
        &["commit", "--quiet", "--allow-empty", "-m", "Local"],
    );
    let commit = git(&checkout, &["rev-parse", "HEAD"]);
    let (exit, archived) = setup.json(&["archive", "-w", "reading-list", "--yes"]);
    assert_eq!(exit, 0, "{archived}");
    assert!(!setup.workspace("reading-list").exists());
    let (exit, restored) = setup.json(&["restore", "reading-list", "--yes"]);
    assert_eq!(exit, 0, "{restored}");
    assert_eq!(git(&checkout, &["rev-parse", "HEAD"]), commit);
    assert_eq!(
        git(&checkout, &["branch", "--show-current"]).trim(),
        "reading-list"
    );
}

/// Returns the exit code and standard error of `mxv` with `args`, without
/// `--json`.
fn stderr_of(setup: &Setup, args: &[&str]) -> (i32, String) {
    let output = setup.command(args).output().unwrap();
    (
        output.status.code().unwrap(),
        String::from_utf8(output.stderr).unwrap(),
    )
}

#[test]
fn new_refuses_a_repo_url_that_can_carry_a_credential_before_any_mirror_and_prints_none_of_it() {
    let setup = Setup::new();
    for (url, says) in [
        (
            "https://someone:s3cret@example.invalid/acme/app",
            "error: the --repo value is a URL that holds a user name or a password, which mxv does not take on its command line",
        ),
        (
            "https://example.invalid/acme/app?token=s3cret",
            "error: the --repo value is a URL with a query or a fragment, which can carry a credential, and an origin holds neither",
        ),
        (
            "op://acme-vault/s3cret/field",
            "error: the --repo value is a URL whose scheme mxv does not fetch from; an origin uses ssh, git, http or https, or is a path on this machine",
        ),
        (
            "-s3cret:x",
            "error: the --repo value is a URL that starts with `-`",
        ),
        (
            "https://u:ab's3cret@example.invalid",
            "error: the --repo value is a URL that holds a user name or a password, which mxv does not take on its command line",
        ),
        (
            "https://u:ab s3cret@example.invalid:x/a",
            "error: the --repo value is a URL that holds a user name or a password, which mxv does not take on its command line",
        ),
        (
            "ssh://git:ab's3cret@example.invalid",
            "error: the --repo value is a URL that holds a user name or a password, which mxv does not take on its command line",
        ),
        (
            "ssh://git%3As3cret@example.invalid/acme/app",
            "error: the --repo value is a URL that holds a user name or a password, which mxv does not take on its command line",
        ),
        (
            "ssh://[-oProxyCommand=s3cret]/acme/app",
            "error: the --repo value is a URL that starts with `-`",
        ),
        (
            "ssh://%2DoProxyCommand=s3cret/a",
            "error: the --repo value is a URL that starts with `-`",
        ),
        (
            "ssh://git@example.invalid/acme/ledger/https://u%3As3cret%40x.example/y",
            "error: the --repo value is a URL that holds a user name or a password, which mxv does not take on its command line",
        ),
    ] {
        let argument = format!("--repo={url}");
        let (exit, document) = setup.json(&["new", "reading-list", &argument]);
        assert_eq!(exit, 1, "{url}: {document}");
        let (exit, dry) = setup.json(&["new", "--dry-run", "reading-list", &argument]);
        assert_eq!(exit, 1, "{url}: {dry}");
        assert_eq!(dry["code"], "mxv::origin::refused", "{dry}");
        assert!(!dry.to_string().contains("s3cret"), "{dry}");
        assert_eq!(document["code"], "mxv::origin::refused", "{document}");
        assert!(!document.to_string().contains("s3cret"), "{document}");
        let (exit, stderr) = stderr_of(&setup, &["new", "reading-list", &argument]);
        assert_eq!(exit, 1, "{stderr}");
        assert!(stderr.contains(says), "{url}: {stderr}");
        assert!(stderr.contains("code:  mxv::origin::refused"), "{stderr}");
        assert!(!stderr.contains("s3cret"), "{stderr}");
    }
    let (_, stderr) = stderr_of(
        &setup,
        &[
            "new",
            "reading-list",
            "--repo",
            "https://someone:s3cret@example.invalid/acme/app",
        ],
    );
    assert!(
        stderr.contains("help:  give the URL without the user name and password, such as https://github.com/acme/app, and set up git's credential helper to supply the password"),
        "{stderr}"
    );
    assert!(!setup.root().join("data/mxv/mirrors").exists());
    assert!(!setup.workspace("reading-list").exists());
}

#[test]
fn new_refuses_a_repo_url_with_a_character_that_no_origin_holds_in_words_that_print_none_of_it() {
    let setup = Setup::new();
    for url in [
        "https://example.invalid/ledgers/a`b",
        "ssh://git@example.invalid/ledgers/a`b.git",
    ] {
        let argument = format!("--repo={url}");
        let (exit, stderr) = stderr_of(&setup, &["new", "reading-list", &argument]);
        assert_eq!(exit, 1, "{url}: {stderr}");
        assert!(
            stderr.contains(
                "error: the --repo value is a URL that holds a character that a repository origin cannot hold"
            ),
            "{url}: {stderr}"
        );
        assert!(stderr.contains("code:  mxv::origin::refused"), "{stderr}");
        assert!(!stderr.contains("ledgers"), "{url}: {stderr}");
    }
    assert!(!setup.root().join("data/mxv/mirrors").exists());
    assert!(!setup.workspace("reading-list").exists());
}

#[test]
fn new_refuses_a_host_that_mxv_does_not_take_and_says_how_to_write_it() {
    let setup = Setup::new();
    let fault = "whose host mxv does not take: a host name must use ASCII letters, digits or `._+-`, and an IPv6 address must be in brackets and have no zone";
    for url in [
        "https://gitea.b\u{fc}cher.example/acme/app",
        "ssh://git@[fe80::1%25en0]/acme/app",
        "git@b\u{fc}cher.example:acme/app",
    ] {
        let argument = format!("--repo={url}");
        let (exit, document) = setup.json(&["new", "reading-list", &argument]);
        assert_eq!(exit, 1, "{url}: {document}");
        assert_eq!(document["code"], "mxv::origin::refused", "{document}");
        let json = document.to_string();
        assert!(json.contains(fault), "{url}: {json}");
        assert!(json.contains("xn--bcher-kva.example"), "{url}: {json}");
        let (exit, stderr) = stderr_of(&setup, &["new", "reading-list", &argument]);
        assert_eq!(exit, 1, "{stderr}");
        assert!(
            stderr.contains(&format!("error: the --repo value is a URL {fault}")),
            "{url}: {stderr}"
        );
        assert!(
            stderr.contains("help:  give the URL with its host in ASCII form, such as xn--bcher-kva.example, or use a host name in place of an IPv6 address with a zone"),
            "{url}: {stderr}"
        );
        for printed in [&json, &stderr] {
            assert!(!printed.contains('\u{fc}'), "{url}: {printed}");
            assert!(!printed.contains("fe80"), "{url}: {printed}");
            assert!(!printed.contains("names no host"), "{url}: {printed}");
        }
        git(&setup.clone, &["remote", "set-url", "origin", url]);
        let (exit, document) = setup.json(&["new", "reading-list", "--repo", "app"]);
        assert_eq!(exit, 1, "{url}: {document}");
        assert_eq!(
            document["code"], "mxv::repository::origin_refused",
            "{document}"
        );
        let json = document.to_string();
        assert!(json.contains(fault), "{url}: {json}");
        let (exit, stderr) = stderr_of(
            &setup,
            &["new", "reading-list", "--repo", "app", "--no-sweep"],
        );
        assert_eq!(exit, 1, "{stderr}");
        assert!(
            stderr.contains(&format!(
                "error: the origin of the repository at \"{}\" is a URL {fault}",
                setup.clone.display()
            )),
            "{url}: {stderr}"
        );
        assert!(
            stderr.contains(&format!(
                "help:  set the origin with its host in ASCII form, such as xn--bcher-kva.example, or use a host name in place of an IPv6 address with a zone, with `git -C {} remote set-url origin <url>`, then run the same command again",
                setup.clone.display()
            )),
            "{url}: {stderr}"
        );
        for printed in [&json, &stderr] {
            assert!(!printed.contains('\u{fc}'), "{url}: {printed}");
            assert!(!printed.contains("fe80"), "{url}: {printed}");
        }
    }
    assert!(!setup.root().join("data/mxv/mirrors").exists());
    assert!(!setup.workspace("reading-list").exists());
}

#[test]
fn new_takes_an_ssh_url_with_its_user_name_as_an_origin() {
    let setup = Setup::new();
    let (exit, document) = setup.json(&[
        "new",
        "reading-list",
        "--repo",
        "ssh://git@example.invalid/acme/app",
        "--dry-run",
    ]);
    assert_ne!(document["code"], "mxv::origin::refused", "{document}");
    assert_ne!(
        document["code"], "mxv::repository::not_found",
        "{exit} {document}"
    );
}

#[test]
fn new_refuses_a_repository_whose_origin_has_a_query_before_its_mirror_is_prepared() {
    let setup = Setup::new();
    let origin = setup.root().join("origin.git");
    git(
        &setup.clone,
        &[
            "remote",
            "set-url",
            "origin",
            &format!("file://{}?token=s3cret", origin.display()),
        ],
    );
    let (exit, document) = setup.json(&["new", "reading-list", "--repo", "app"]);
    assert_eq!(exit, 1, "{document}");
    assert_eq!(
        document["code"], "mxv::repository::origin_refused",
        "{document}"
    );
    assert!(!document.to_string().contains("s3cret"), "{document}");
    let (exit, stderr) = stderr_of(
        &setup,
        &["new", "reading-list", "--repo", "app", "--no-sweep"],
    );
    assert_eq!(exit, 1, "{stderr}");
    assert!(
        stderr.contains(&format!(
            "error: the origin of the repository at \"{}\" is a URL with a query or a fragment, which mxv does not fetch from",
            setup.clone.display()
        )),
        "{stderr}"
    );
    assert!(
        stderr.contains(&format!(
            "help:  set the origin without the query with `git -C {} remote set-url origin <url>`, then run the same command again",
            setup.clone.display()
        )),
        "{stderr}"
    );
    assert!(!stderr.contains("s3cret"), "{stderr}");
    assert!(!setup.root().join("data/mxv/mirrors").exists());
    assert!(!setup.workspace("reading-list").exists());
    git(
        &setup.clone,
        &["remote", "set-url", "origin", "../origin.git"],
    );
    created(&setup, "reading-list");
}

/// A made-up origin that holds a password, which no workspace clone's
/// config and no output may hold.
const PASSWORD_ORIGIN: &str = "https://someone:s3cret@example.invalid/acme/app";

/// Makes the mirror `key` that mxv keeps below its data directory, such as
/// `example.invalid/acme/app.git`, with a config that sends `url` to the
/// bare repository `origin` in the setup's directory. mxv fetches the
/// mirror from the origin's URL inside the mirror, so the fetch reaches no
/// network, while the person's repository and the clone hold `url` as it
/// is.
fn reaching(setup: &Setup, key: &str, url: &str, origin: &str) {
    let mirror = mirror_of(setup, key);
    fs::create_dir_all(&mirror).unwrap();
    git(&mirror, &["init", "--quiet", "--bare", "--template="]);
    let base = format!("file://{}", setup.root().join(origin).display());
    git(&mirror, &["config", &format!("url.{base}.insteadOf"), url]);
}

/// Makes the repository `lib` in the setup's directory, whose origin holds a
/// password, and its mirror, which reaches no network.
fn password_lib(setup: &Setup) {
    let root = setup.root();
    git(
        &root,
        &["clone", "--quiet", "--bare", "origin.git", "lib.git"],
    );
    git(&root, &["clone", "--quiet", "lib.git", "lib"]);
    let lib = root.join("lib");
    let url = "https://someone:s3cret@example.invalid/acme/lib";
    git(&lib, &["remote", "set-url", "origin", url]);
    reaching(setup, "example.invalid/acme/lib.git", url, "lib.git");
}

/// Runs `command` and returns the exit code, standard output and standard
/// error.
fn outputs(command: Command) -> (i32, String, String) {
    let output = command.output().unwrap();
    (
        output.status.code().unwrap(),
        String::from_utf8(output.stdout).unwrap(),
        String::from_utf8(output.stderr).unwrap(),
    )
}

/// Runs `mxv` with `args` at a terminal of 80 columns, and returns the exit
/// code and the text that the terminal showed on both streams. A line that
/// was wrapped is joined again, because the text holds no line ends.
fn at_80_columns(setup: &Setup, args: &[&str]) -> (i32, String) {
    let words: Vec<String> = [
        "sh",
        "-c",
        "stty cols 80 && exec \"$0\" \"$@\"",
        env!("CARGO_BIN_EXE_mxv"),
    ]
    .iter()
    .chain(args)
    .map(|word| (*word).to_owned())
    .collect();
    let command = setup
        .with_environment(terminal::script(&words))
        .env("MXV_ROOT", setup.root().join("workspaces"));
    let (exit, stdout, stderr) = outputs(command);
    let shown = format!("{stdout}{stderr}").replace(['\r', '\n'], "");
    (exit, shown)
}

/// Asserts that `stderr` holds the note of the checkout `name` once, as a
/// line of its own.
fn assert_noted_on_one_line(stderr: &str, name: &str) {
    let note = mxv::password_note(name);
    assert_eq!(
        stderr.lines().filter(|line| *line == note).count(),
        1,
        "{stderr}"
    );
}

#[test]
fn new_and_add_show_the_whole_password_note_at_a_terminal_of_80_columns() {
    let setup = Setup::new();
    git(
        &setup.clone,
        &["remote", "set-url", "origin", PASSWORD_ORIGIN],
    );
    reaching(
        &setup,
        "example.invalid/acme/app.git",
        PASSWORD_ORIGIN,
        "origin.git",
    );
    // These columns are wider than the terminal and may be cut, unlike the path.
    let fields = "--fields=name,root,id,repositories";
    let (exit, shown) = at_80_columns(&setup, &["new", "reading-list", "--repo", "app", fields]);
    assert_eq!(exit, 0, "{shown}");
    assert!(shown.contains('…'), "the table is not cut: {shown}");
    assert_eq!(
        shown.matches(&mxv::password_note("app")).count(),
        1,
        "{shown}"
    );
    password_lib(&setup);
    let (exit, shown) = at_80_columns(
        &setup,
        &["add", "-w", "reading-list", "--repo", "lib", fields],
    );
    assert_eq!(exit, 0, "{shown}");
    assert_eq!(
        shown.matches(&mxv::password_note("lib")).count(),
        1,
        "{shown}"
    );
}

#[test]
fn a_workspace_clone_of_an_origin_with_a_password_holds_no_password_in_its_config() {
    let setup = Setup::new();
    git(
        &setup.clone,
        &["remote", "set-url", "origin", PASSWORD_ORIGIN],
    );
    reaching(
        &setup,
        "example.invalid/acme/app.git",
        PASSWORD_ORIGIN,
        "origin.git",
    );
    let command = setup.command(&["new", "reading-list", "--repo", "app"]);
    let (exit, stdout, stderr) = outputs(command);
    assert_eq!(exit, 0, "{stdout}{stderr}");
    let checkout = setup.workspace("reading-list").join("app");
    let config = fs::read_to_string(checkout.join(".git/config")).unwrap();
    assert!(!config.contains("s3cret"), "{config}");
    assert_eq!(
        git(&checkout, &["remote", "get-url", "origin"]).trim(),
        "https://example.invalid/acme/app"
    );
    assert_noted_on_one_line(&stderr, "app");
    assert!(!stdout.contains("sign-in details"), "{stdout}");
    assert!(
        !stdout.contains("s3cret") && !stderr.contains("s3cret"),
        "{stdout}{stderr}"
    );
}

#[test]
fn a_workspace_clone_of_an_origin_with_only_a_user_name_or_a_token_holds_neither_and_is_noted() {
    for detail in ["someone", "t0ken"] {
        let setup = Setup::new();
        let url = format!("https://{detail}@example.invalid/acme/app");
        git(&setup.clone, &["remote", "set-url", "origin", &url]);
        reaching(&setup, "example.invalid/acme/app.git", &url, "origin.git");
        let command = setup.command(&["new", "reading-list", "--repo", "app"]);
        let (exit, stdout, stderr) = outputs(command);
        assert_eq!(exit, 0, "{stdout}{stderr}");
        let checkout = setup.workspace("reading-list").join("app");
        let config = fs::read_to_string(checkout.join(".git/config")).unwrap();
        assert!(!config.contains(detail), "{config}");
        assert_eq!(
            git(&checkout, &["remote", "get-url", "origin"]).trim(),
            "https://example.invalid/acme/app"
        );
        assert_noted_on_one_line(&stderr, "app");
        assert!(
            !stdout.contains(detail) && !stderr.contains(detail),
            "{stdout}{stderr}"
        );
    }
}

#[test]
fn the_password_note_prints_a_direction_reversing_character_in_a_checkouts_name_as_its_code() {
    let setup = Setup::new();
    let name = "re\u{202e}verse";
    let repository = setup.root().join(name);
    fs::rename(&setup.clone, &repository).unwrap();
    git(
        &repository,
        &["remote", "set-url", "origin", PASSWORD_ORIGIN],
    );
    reaching(
        &setup,
        "example.invalid/acme/app.git",
        PASSWORD_ORIGIN,
        "origin.git",
    );
    let command = setup.command(&["new", "reading-list", "--repo", name]);
    let (exit, stdout, stderr) = outputs(command);
    assert_eq!(exit, 0, "{stdout}{stderr}");
    assert!(setup.workspace("reading-list").join(name).is_dir());
    assert_eq!(
        stderr
            .lines()
            .filter(|line| line.starts_with("note: \"re\\u{202e}verse\"'s origin address contains"))
            .count(),
        1,
        "{stderr:?}"
    );
    assert!(!stderr.contains('\u{202e}'), "{stderr:?}");
}

#[test]
fn new_json_carries_the_password_note_and_no_password() {
    let setup = Setup::new();
    git(
        &setup.clone,
        &["remote", "set-url", "origin", PASSWORD_ORIGIN],
    );
    reaching(
        &setup,
        "example.invalid/acme/app.git",
        PASSWORD_ORIGIN,
        "origin.git",
    );
    let command = setup.command(&["new", "reading-list", "--repo", "app"]);
    let (exit, stdout, stderr) = outputs(command.arg("--json"));
    assert_eq!(exit, 0, "{stdout}{stderr}");
    let document: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(
        document["data"]["notes"],
        mxv::password_note("app"),
        "{document}"
    );
    assert_noted_on_one_line(&stderr, "app");
    assert!(
        !stdout.contains("s3cret") && !stderr.contains("s3cret"),
        "{stdout}{stderr}"
    );
}

#[test]
fn a_workspace_clone_of_an_ssh_origin_keeps_its_user_name_and_prints_no_password_note() {
    let setup = Setup::new();
    let url = "ssh://git@example.invalid/acme/app";
    git(&setup.clone, &["remote", "set-url", "origin", url]);
    reaching(&setup, "example.invalid/acme/app.git", url, "origin.git");
    let command = setup.command(&["new", "reading-list", "--repo", "app"]);
    let (exit, stdout, stderr) = outputs(command);
    assert_eq!(exit, 0, "{stdout}{stderr}");
    let checkout = setup.workspace("reading-list").join("app");
    assert_eq!(git(&checkout, &["remote", "get-url", "origin"]).trim(), url);
    assert!(
        !stdout.contains("sign-in details") && !stderr.contains("sign-in details"),
        "{stdout}{stderr}"
    );
}

#[test]
fn a_workspace_clone_of_an_origin_without_a_password_keeps_the_origin_unchanged() {
    let setup = Setup::new();
    let url = "https://example.invalid/acme/app";
    git(&setup.clone, &["remote", "set-url", "origin", url]);
    reaching(&setup, "example.invalid/acme/app.git", url, "origin.git");
    let command = setup.command(&["new", "reading-list", "--repo", "app"]);
    let (exit, document) = Setup::run_json(command);
    assert_eq!(exit, 0, "{document}");
    let checkout = setup.workspace("reading-list").join("app");
    assert_eq!(git(&checkout, &["remote", "get-url", "origin"]).trim(), url);
    assert!(document["data"]["notes"].is_null(), "{document}");
}

#[test]
fn add_leaves_the_password_of_the_added_checkouts_origin_out_of_its_clone_and_notes_it() {
    let setup = Setup::new();
    created(&setup, "reading-list");
    password_lib(&setup);
    let command = setup.command(&["add", "-w", "reading-list", "--repo", "lib"]);
    let (exit, stdout, stderr) = outputs(command);
    assert_eq!(exit, 0, "{stdout}{stderr}");
    let checkout = setup.workspace("reading-list").join("lib");
    let config = fs::read_to_string(checkout.join(".git/config")).unwrap();
    assert!(!config.contains("s3cret"), "{config}");
    assert_eq!(
        git(&checkout, &["remote", "get-url", "origin"]).trim(),
        "https://example.invalid/acme/lib"
    );
    assert_noted_on_one_line(&stderr, "lib");
    assert!(!stderr.contains("app's origin"), "{stderr}");
    assert!(!stdout.contains("sign-in details"), "{stdout}");
    assert!(
        !stdout.contains("s3cret") && !stderr.contains("s3cret"),
        "{stdout}{stderr}"
    );
}

#[test]
fn new_and_add_print_no_part_of_an_origins_password_when_the_fetch_fails() {
    let setup = Setup::new();
    created(&setup, "reading-list");
    password_lib(&setup);
    let lib = setup.root().join("lib");
    let ssh = fake_ssh(&setup.root(), &setup.root().join("origin.git"));
    let mut origins = secret_origins();
    origins.extend(unreadable_origins());
    for origin in origins {
        for repository in [&setup.clone, &lib] {
            git(repository, &["remote", "set-url", "origin", &origin.url]);
        }
        for args in [
            &["new", "triage", "--repo", "app", "--no-sweep"][..],
            &["add", "-w", "reading-list", "--repo", "lib"],
        ] {
            for format in [&[][..], &["--json"]] {
                let command = setup
                    .command(&[args, format].concat())
                    .env("GIT_SSH_COMMAND", ssh.command("told"));
                let (exit, stdout, stderr) = outputs(command);
                assert_eq!(exit, 1, "{args:?}: {stdout}{stderr}");
                origin.assert_explained(&format!("{stdout}{stderr}"));
            }
        }
    }
}

#[test]
fn new_and_add_refuse_an_origin_without_a_scheme_that_holds_sign_in_details() {
    for origin in origins_without_a_scheme() {
        let setup = Setup::new();
        created(&setup, "reading-list");
        password_lib(&setup);
        let lib = setup.root().join("lib");
        for repository in [&setup.clone, &lib] {
            git(repository, &["remote", "set-url", "origin", &origin.url]);
        }
        for args in [
            &["new", "triage", "--repo", "app", "--no-sweep"][..],
            &["add", "-w", "reading-list", "--repo", "lib"],
            &["new", "inbox", "--repo", &origin.url, "--no-sweep"],
            &["add", "-w", "reading-list", "--repo", &origin.url],
        ] {
            for format in [&[][..], &["--json"]] {
                let (exit, stdout, stderr) = outputs(setup.command(&[args, format].concat()));
                assert_eq!(exit, 1, "{args:?}: {stdout}{stderr}");
                assert!(
                    stdout.contains("user name or a password")
                        || stderr.contains("user name or a password"),
                    "{args:?}: {stdout}{stderr}"
                );
                origin.assert_hidden(&format!("{stdout}{stderr}"));
            }
        }
        origin.assert_no_name_below(&setup.root());
    }
}

#[test]
fn a_workspace_clone_keeps_an_encoded_ssh_user_name_and_loses_the_password_beside_it() {
    let kept = "ssh://first.last%40corp.invalid@example.invalid/acme/app";
    for (url, origin, noted) in [
        (kept, kept, false),
        (
            "ssh://first.last%40corp.invalid:s3cret@example.invalid/acme/app",
            kept,
            true,
        ),
        (
            "ssh://first.last%3As3cret@example.invalid/acme/app",
            "ssh://example.invalid/acme/app",
            true,
        ),
    ] {
        let setup = Setup::new();
        git(&setup.clone, &["remote", "set-url", "origin", url]);
        reaching(&setup, "example.invalid/acme/app.git", url, "origin.git");
        let command = setup.command(&["new", "reading-list", "--repo", "app"]);
        let (exit, stdout, stderr) = outputs(command);
        assert_eq!(exit, 0, "{stdout}{stderr}");
        let checkout = setup.workspace("reading-list").join("app");
        assert_eq!(
            git(&checkout, &["remote", "get-url", "origin"]).trim(),
            origin
        );
        assert_eq!(stderr.contains("sign-in details"), noted, "{url}: {stderr}");
        assert!(
            !stdout.contains("s3cret") && !stderr.contains("s3cret"),
            "{stdout}{stderr}"
        );
    }
}

#[test]
fn restore_makes_a_clone_again_whose_origin_has_an_encoded_ssh_user_name() {
    let setup = Setup::new();
    let url = "ssh://first.last%40corp.invalid@example.invalid/acme/app";
    git(&setup.clone, &["remote", "set-url", "origin", url]);
    reaching(&setup, "example.invalid/acme/app.git", url, "origin.git");
    for args in [
        &["new", "reading-list", "--repo", "app"][..],
        &["archive", "-w", "reading-list", "--yes"],
        &["restore", "reading-list", "--yes"],
    ] {
        let (exit, stdout, stderr) = outputs(setup.command(args));
        assert_eq!(exit, 0, "{args:?}: {stdout}{stderr}");
    }
    let checkout = setup.workspace("reading-list").join("app");
    assert_eq!(git(&checkout, &["remote", "get-url", "origin"]).trim(), url);
}

#[test]
fn a_dry_run_of_new_and_of_add_prints_no_password_note() {
    let setup = Setup::new();
    created(&setup, "reading-list");
    password_lib(&setup);
    for args in [
        &["new", "triage", "--repo", "lib"][..],
        &["add", "-w", "reading-list", "--repo", "lib"],
    ] {
        let command = setup.command(&[args, &["--dry-run", "--json"]].concat());
        let (exit, stdout, stderr) = outputs(command);
        assert_eq!(exit, 0, "{args:?}: {stdout}{stderr}");
        assert!(!stderr.contains("sign-in details"), "{args:?}: {stderr}");
        let document: Value = serde_json::from_str(&stdout).unwrap();
        let data = document["data"].as_object().unwrap();
        assert_eq!(
            data.get("notes"),
            Some(&Value::Null),
            "{args:?}: {document}"
        );
    }
}
