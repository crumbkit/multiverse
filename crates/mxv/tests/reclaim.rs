//! End-to-end tests of `mxv reclaim`, `mxv pin` and `mxv unpin`. Each test
//! builds a repository and workspaces of it in a temporary directory,
//! writes an `mxv.toml` whose process sleeps, starts it with `mxv up`, and
//! runs the built `mxv` binary there.

#![cfg(test)]
#![expect(
    clippy::disallowed_methods,
    reason = "the tests read the real clock and the files and directories that they and the code under test write"
)]

#[path = "support/grants.rs"]
mod grants;
#[path = "support/held_lock.rs"]
mod held_lock;
#[path = "support/git.rs"]
mod support;
#[path = "support/ports.rs"]
mod test_ports;

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::Value;
use snapbox::cmd::Command;
use tempfile::TempDir;

use crate::support::{GIT_ENV, PATH, repository};
use crate::test_ports::PortBlock;

/// The longest that a test waits for a child mxv to reach a step.
const MOST_WAIT: Duration = Duration::from_secs(30);

/// The manifest of each workspace: one process that sleeps.
const SLEEPER: &str = "[processes.sleeper]\nargv = [\"sh\", \"-c\", \"exec sleep 600\"]\n";

/// Writes `text` to the file at `path`, and creates its directory.
fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    #[expect(
        clippy::disallowed_methods,
        reason = "the test writes a file that a person would write in a checkout"
    )]
    fs::write(path, text).unwrap();
}

/// Waits for `wait`, so that a workspace that nothing touches meanwhile
/// becomes idle for an idle age shorter than `wait`.
fn wait(wait: Duration) {
    #[expect(
        clippy::disallowed_methods,
        reason = "the test lets real time pass, because the idle rule reads real file and touch times"
    )]
    std::thread::sleep(wait);
}

/// A temporary directory with a repository, a workspace root and a state
/// directory, whose config file makes `mxv up` allocate from a block of
/// ports that no other running test uses.
struct Setup {
    /// The temporary directory.
    dir: TempDir,
    /// The block of ports that the config file names.
    _ports: PortBlock,
    /// The processes outside phase that a test started.
    children: Vec<u32>,
}

impl Setup {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let clone = repository(&dir.path().canonicalize().unwrap());
        write(&clone.join(".git/info/exclude"), "target/\nmxv.toml\n");
        let ports = PortBlock::claim();
        let setup = Self {
            dir,
            _ports: ports,
            children: Vec::new(),
        };
        write(
            &setup.root().join("config/mxv/config.toml"),
            &setup._ports.config_line(),
        );
        setup
    }

    /// Writes the config file with `age` as both idle ages, which may be
    /// shorter than the shortest age that `--idle` accepts.
    fn idle_age(&self, age: &str) {
        write(
            &self.root().join("config/mxv/config.toml"),
            &format!(
                "{}stop_idle = \"{age}\"\nclean_idle = \"{age}\"\n",
                self._ports.config_line()
            ),
        );
    }

    fn root(&self) -> PathBuf {
        self.dir.path().canonicalize().unwrap()
    }

    fn checkout(&self, name: &str) -> PathBuf {
        self.root().join("workspaces").join(name).join("app")
    }

    /// Creates the workspace `name` with the sleeper's manifest.
    fn workspace(&self, name: &str) -> PathBuf {
        let (exit, document) = self.json(&["new", name, "--repo", "app"]);
        assert_eq!(exit, 0, "{document}");
        let checkout = self.checkout(name);
        write(&checkout.join("mxv.toml"), SLEEPER);
        checkout
    }

    /// Creates the workspace `name` and starts its sleeper.
    fn running(&self, name: &str) -> PathBuf {
        let checkout = self.workspace(name);
        let (exit, document) = self.json(&["up", "-w", name]);
        assert_eq!(exit, 0, "{document}");
        checkout
    }

    fn command(&self, args: &[&str]) -> Command {
        Command::from_std(self.std_command(args))
    }

    /// Returns the command that runs `mxv` with `args` in the temporary
    /// directory, which a test can also start as a child and kill.
    #[expect(
        clippy::disallowed_methods,
        reason = "the test runs the built mxv binary, which it may start as a child so that it can kill it"
    )]
    fn std_command(&self, args: &[&str]) -> std::process::Command {
        let root = self.root();
        grants::before(&root.join("state/mxv"), args);
        let mut command = std::process::Command::new(env!("CARGO_BIN_EXE_mxv"));
        command
            .args(args)
            .current_dir(&root)
            .env_clear()
            .env("PATH", PATH)
            .envs(GIT_ENV.iter().copied())
            .env("HOME", &root)
            .env("XDG_CONFIG_HOME", root.join("config"))
            .env("XDG_STATE_HOME", root.join("state"))
            .env("MXV_ROOT", root.join("workspaces"));
        command
    }

    /// Runs `mxv` with `args` and `--json`, and returns the exit code and
    /// the JSON document.
    fn json(&self, args: &[&str]) -> (i32, Value) {
        let output = self.command(args).arg("--json").output().unwrap();
        let document = serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
            panic!(
                "{args:?} printed no JSON ({error}): {}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            )
        });
        (output.status.code().unwrap(), document)
    }

    /// Returns the state of the sleeper of the workspace `name`.
    fn state(&self, name: &str) -> String {
        let (_, document) = self.json(&["status", "-w", name]);
        document["data"][0]["state"].as_str().unwrap().to_owned()
    }

    /// Starts `sleep` with its working directory `dir`, as an agent's shell
    /// that works in a workspace would be.
    fn shell_in(&mut self, dir: &Path) -> u32 {
        // A shell starts `sleep` in the background and exits, so the test
        // holds no child to wait for, and prints the pid of `sleep`.
        let output = Command::new("sh")
            .args(["-c", "sleep 600 >/dev/null 2>&1 & echo $!"])
            .current_dir(dir)
            .env("PATH", PATH)
            .output()
            .unwrap();
        let pid: u32 = String::from_utf8(output.stdout)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        self.children.push(pid);
        pid
    }
}

impl Drop for Setup {
    /// Stops the workspaces' processes and the processes outside phase that
    /// the test started.
    fn drop(&mut self) {
        let (_, listed) = self.json(&["list"]);
        for row in listed["data"].as_array().cloned().unwrap_or_default() {
            let _ = self.json(&["down", "-w", row["name"].as_str().unwrap_or_default()]);
        }
        for pid in &self.children {
            let _ = Command::new("kill")
                .args(["-KILL", &pid.to_string()])
                .env("PATH", PATH)
                .output();
        }
    }
}

/// Returns the row of the workspace `name` in `document`.
fn row<'a>(document: &'a Value, name: &str) -> &'a Value {
    document["data"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["name"] == name)
        .unwrap_or_else(|| panic!("no row {name} in {document}"))
}

/// Starts the workspaces `active` and `idle`, lets more than two seconds
/// pass, and then names `active` in an mxv command, so with an idle age of
/// two seconds only `idle` is idle.
fn active_and_idle() -> Setup {
    let setup = Setup::new();
    setup.idle_age("2s");
    setup.running("active");
    setup.running("idle");
    wait(Duration::from_secs(3));
    assert_eq!(setup.state("active"), "running");
    setup
}

#[test]
fn a_dry_run_names_only_the_idle_workspace_and_stops_nothing() {
    let setup = active_and_idle();
    let (exit, document) = setup.json(&["reclaim", "--need", "memory=1K", "--dry-run"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(document["schema"], "mxv/reclaim/v1");
    let idle = row(&document, "idle");
    assert_eq!(idle["state"], "would_stop", "{document}");
    assert!(idle["freed"].as_u64().unwrap() > 0, "{document}");
    let why = idle["reason"].as_str().unwrap();
    assert!(why.contains("no process outside phase"), "{why}");
    let active = row(&document, "active");
    assert_eq!(active["state"], "kept", "{document}");
    assert_eq!(active["freed"], 0, "{document}");
    let reason = active["reason"].as_str().unwrap();
    assert!(reason.contains("an mxv command named it"), "{reason}");
    assert_eq!(setup.state("idle"), "running");
    assert_eq!(setup.state("active"), "running");
}

#[test]
fn reclaim_stops_the_idle_workspace_and_marks_it_and_up_starts_it_again() {
    let setup = active_and_idle();
    let (exit, document) = setup.json(&["reclaim", "--need", "memory=1K"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(row(&document, "idle")["state"], "stopped", "{document}");
    assert_eq!(row(&document, "active")["state"], "kept", "{document}");
    let (_, status) = setup.json(&["status", "-w", "idle"]);
    assert_eq!(status["data"][0]["state"], "stopped", "{status}");
    assert_eq!(
        status["summary"]["reclaimed"]["processes"][0], "sleeper",
        "{status}"
    );
    let status_of_idle = status;
    assert_eq!(setup.state("active"), "running");
    let (_, status) = setup.json(&["status", "-w", "active"]);
    assert_eq!(status["summary"]["reclaimed"], Value::Null, "{status}");
    assert_eq!(status["next"], Value::Null, "{status}");
    let step = &status_of_idle["next"][0];
    let text = step["text"].as_str().unwrap();
    assert!(
        text.contains("a container that the command stops or starts loses"),
        "{step}"
    );
    let line = step["commands"][0]["call"].as_str().unwrap();
    assert_eq!(line, "mxv up --workspace idle");
    let words: Vec<&str> = line.split(' ').skip(1).collect();
    let (exit, document) = setup.json(&words);
    assert_eq!(exit, 0, "{document}");
    let (_, status) = setup.json(&["status", "-w", "idle"]);
    assert_eq!(status["data"][0]["state"], "running", "{status}");
    assert_eq!(status["summary"]["reclaimed"], Value::Null, "{status}");
    assert_eq!(status["next"], Value::Null, "{status}");
}

#[test]
fn reclaim_skips_a_workspace_while_a_restart_runs_its_build() {
    let setup = Setup::new();
    setup.idle_age("0s");
    let checkout = setup.running("building");
    write(
        &checkout.join("mxv.toml"),
        &format!(
            "{SLEEPER}build = [\"sh\", \"-c\", \"touch started; while [ ! -e release ]; do sleep 0.05; done\"]\n"
        ),
    );
    std::thread::scope(|scope| {
        let restart = scope.spawn(|| setup.json(&["restart", "-w", "building"]));
        let begun = Instant::now();
        while !checkout.join("started").exists()
            && !restart.is_finished()
            && begun.elapsed() < MOST_WAIT
        {
            wait(Duration::from_millis(10));
        }
        if !checkout.join("started").exists() {
            if restart.is_finished() {
                let (exit, document) = restart.join().unwrap();
                panic!("the restart exited {exit} without running its build: {document}");
            }
            // The release lets a build that starts late end, so the scope
            // can join the restart and report the failure.
            write(&checkout.join("release"), "");
            panic!("the restart ran no build within {MOST_WAIT:?}");
        }

        let (exit, document) = setup.json(&["reclaim", "--need", "memory=1K"]);

        write(&checkout.join("release"), "");
        assert_eq!(exit, 0, "{document}");
        let building = row(&document, "building");
        assert_eq!(building["state"], "kept", "{document}");
        let (exit, restarted) = restart.join().unwrap();
        assert_eq!(exit, 0, "{restarted}");
    });
}

#[test]
fn a_process_outside_phase_that_works_in_a_workspace_keeps_it_running() {
    let mut setup = Setup::new();
    setup.idle_age("0s");
    let checkout = setup.running("busy");
    let pid = setup.shell_in(&checkout);
    let (exit, document) = setup.json(&["reclaim", "--need", "memory=1K"]);
    assert_eq!(exit, 0, "{document}");
    let busy = row(&document, "busy");
    assert_eq!(busy["state"], "kept", "{document}");
    let reason = busy["reason"].as_str().unwrap();
    assert!(reason.contains(&pid.to_string()), "{reason}");
    assert_eq!(setup.state("busy"), "running");
}

#[test]
fn a_pinned_workspace_is_never_chosen_until_it_is_unpinned() {
    let setup = Setup::new();
    setup.idle_age("0s");
    setup.running("kept");
    let (exit, document) = setup.json(&["pin", "-w", "kept"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(document["data"]["pinned"], true, "{document}");
    let (_, document) = setup.json(&["reclaim", "--need", "memory=1K"]);
    let kept = row(&document, "kept");
    assert_eq!(kept["state"], "kept", "{document}");
    assert!(
        kept["reason"].as_str().unwrap().contains("pinned"),
        "{document}"
    );
    assert_eq!(setup.state("kept"), "running");
    let (exit, document) = setup.json(&["unpin", "-w", "kept"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(document["data"]["pinned"], false, "{document}");
    let (_, document) = setup.json(&["reclaim", "--need", "memory=1K"]);
    assert_eq!(row(&document, "kept")["state"], "stopped", "{document}");
    assert_eq!(setup.state("kept"), "stopped");
}

#[test]
fn a_reclaim_that_waited_for_the_lock_keeps_a_workspace_whose_record_was_deleted() {
    let setup = Setup::new();
    setup.idle_age("0s");
    setup.running("triage");
    let state = setup.root().join("state/mxv");
    let record = state.join("workspaces/triage.json");
    let saved = fs::read_to_string(&record).unwrap();
    let (exit, document) = held_lock::delete_record_while_locked(&state, "triage", || {
        setup.json(&["reclaim", "--need", "memory=1K"])
    });
    let gone = !record.exists();
    // The record goes back, so the setup's drop stops the sleeper, which
    // the command that deleted the record would have stopped.
    write(&record, &saved);
    assert_eq!(exit, 0, "{document}");
    let triage = row(&document, "triage");
    assert_eq!(triage["state"], "kept", "{document}");
    assert_eq!(
        triage["reason"], "the workspace's record was deleted while mxv waited for its lock",
        "{document}"
    );
    assert!(gone, "{document}");
    assert_eq!(setup.state("triage"), "running");
}

#[test]
fn a_disk_need_cleans_the_build_output_of_idle_workspaces_and_reports_what_it_freed() {
    let setup = Setup::new();
    setup.idle_age("0s");
    let checkout = setup.workspace("built");
    write(&checkout.join("target/debug/app"), &"x".repeat(64 * 1024));
    let (exit, document) = setup.json(&["reclaim", "--need", "disk=1K"]);
    assert_eq!(exit, 0, "{document}");
    let built = row(&document, "built");
    assert_eq!(built["state"], "cleaned", "{document}");
    assert!(built["freed"].as_u64().unwrap() >= 64 * 1024, "{document}");
    assert!(!checkout.join("target").exists());
    assert!(checkout.join("mxv.toml").exists());
}

#[test]
fn a_disk_need_keeps_the_build_output_of_a_workspace_that_a_process_works_in() {
    let mut setup = Setup::new();
    setup.idle_age("0s");
    let checkout = setup.workspace("building");
    write(&checkout.join("target/debug/app"), &"x".repeat(64 * 1024));
    let pid = setup.shell_in(&checkout);
    let (exit, document) = setup.json(&["reclaim", "--need", "disk=1K"]);
    assert_eq!(exit, 0, "{document}");
    let building = row(&document, "building");
    assert_eq!(building["state"], "kept", "{document}");
    let reason = building["reason"].as_str().unwrap();
    assert!(reason.contains(&pid.to_string()), "{reason}");
    assert!(checkout.join("target/debug/app").exists());
}

#[test]
fn a_disk_need_keeps_a_manifest_only_path_and_names_the_clean_that_asks_about_it() {
    let setup = Setup::new();
    setup.idle_age("0s");
    let checkout = setup.workspace("built");
    write(
        &checkout.join("mxv.toml"),
        &format!("disposable = [\"data/\"]\n{SLEEPER}"),
    );
    write(
        &checkout.join(".git/info/exclude"),
        ".env\ntarget/\nnode_modules/\ndata/\nmxv.toml\n",
    );
    write(&checkout.join("data/pg.db"), "rows");
    let (exit, document) = setup.json(&["reclaim", "--need", "disk=1K"]);
    assert_eq!(exit, 0, "{document}");
    assert!(checkout.join("data/pg.db").exists());
    let reason = row(&document, "built")["reason"].as_str().unwrap();
    assert!(
        reason.contains("`mxv clean built --dry-run --long` names")
            && reason.contains("let a person run `mxv clean built`, because"),
        "{reason}"
    );
}

#[test]
fn a_disk_need_with_disposable_deletes_a_manifest_only_path() {
    let setup = Setup::new();
    setup.idle_age("0s");
    let checkout = setup.workspace("built");
    write(
        &checkout.join("mxv.toml"),
        &format!("disposable = [\"data/\"]\n{SLEEPER}"),
    );
    write(
        &checkout.join(".git/info/exclude"),
        ".env\ntarget/\nnode_modules/\ndata/\nmxv.toml\n",
    );
    write(&checkout.join("data/pg.db"), "rows");
    let (exit, document) = setup.json(&["reclaim", "--need", "disk=1K", "--disposable"]);
    assert_eq!(exit, 0, "{document}");
    let built = row(&document, "built");
    assert_eq!(built["state"], "cleaned", "{document}");
    assert!(!checkout.join("data").exists());
    assert!(checkout.join("mxv.toml").exists());
}

#[test]
fn a_need_without_a_resource_or_a_size_is_refused() {
    let setup = Setup::new();
    let output = setup
        .command(&["reclaim", "--need", "cpu=1K"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    let output = setup
        .command(&["reclaim", "--need", "memory=lots"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
}

#[test]
fn an_idle_age_under_ten_minutes_on_the_command_line_is_refused() {
    let setup = Setup::new();
    let output = setup
        .command(&["reclaim", "--need", "memory=1K", "--idle", "5m"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("shorter than 10m"), "{stderr}");
}

#[test]
fn a_reclaim_keeps_a_running_workspace_whose_record_says_mxv_new_did_not_finish() {
    let setup = Setup::new();
    setup.idle_age("0s");
    setup.running("triage");
    let record = setup.root().join("state/mxv/workspaces/triage.json");
    let saved = fs::read_to_string(&record).unwrap();
    let mut changed: Value = serde_json::from_str(&saved).unwrap();
    changed["state"] = Value::from("creating");
    write(&record, &serde_json::to_string_pretty(&changed).unwrap());
    let (exit, document) = setup.json(&["reclaim", "--need", "memory=1K"]);
    // The record goes back, so the setup's drop stops the sleeper.
    write(&record, &saved);
    assert_eq!(exit, 0, "{document}");
    let triage = row(&document, "triage");
    assert_eq!(triage["state"], "kept", "{document}");
    let reason = triage["reason"].as_str().unwrap();
    assert_eq!(
        reason,
        "mxv new did not finish the workspace; `mxv remove triage` removes it"
    );
    assert_eq!(setup.state("triage"), "running");
}

/// Takes phase's lifecycle lock of the only workspace that has run, which
/// `mxv down`, and the stop of `mxv reclaim`, wait for up to five seconds,
/// and returns the file that holds it. The lock is released when the file
/// drops.
fn hold_phase_lock(setup: &Setup) -> fs::File {
    let runs = setup.root().join("state/mxv/phase/runs");
    let records: Vec<PathBuf> = fs::read_dir(&runs)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension == "json")
        })
        .collect();
    let [record] = records.as_slice() else {
        panic!("{runs:?} holds {records:?}, not one run record");
    };
    #[expect(
        clippy::disallowed_methods,
        reason = "the test fixture opens the lock file that phase takes for the workspace"
    )]
    let file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(record.with_extension("lock"))
        .unwrap();
    #[expect(
        clippy::disallowed_methods,
        reason = "the test fixture holds phase's lock as another stop would"
    )]
    file.lock().unwrap();
    file
}

/// Returns the reclaim mark of the workspace `name` as its record holds
/// it, or `Value::Null`.
fn mark(setup: &Setup, name: &str) -> Value {
    let record = setup
        .root()
        .join(format!("state/mxv/workspaces/{name}.json"));
    let record: Value = serde_json::from_str(&fs::read_to_string(record).unwrap()).unwrap();
    record["reclaimed"].clone()
}

#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test starts mxv as a child so that it can kill it"
)]
fn a_reclaim_that_dies_after_its_mark_leaves_the_units_running_and_marked_and_up_starts_the_marked_set()
 {
    let setup = Setup::new();
    setup.idle_age("0s");
    setup.running("triage");
    let held = hold_phase_lock(&setup);
    let mut reclaim = setup
        .std_command(&["reclaim", "--need", "memory=1K", "--json"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    // The stop waits for phase's lock, so a mark on disk means that reclaim
    // wrote it before it stopped anything.
    let started = Instant::now();
    while mark(&setup, "triage").is_null() {
        assert!(
            reclaim.try_wait().unwrap().is_none(),
            "reclaim ended without writing its mark"
        );
        assert!(started.elapsed() < MOST_WAIT, "reclaim wrote no mark");
        std::thread::yield_now();
    }
    reclaim.kill().unwrap();
    reclaim.wait().unwrap();
    drop(held);

    assert_eq!(
        mark(&setup, "triage"),
        serde_json::json!({ "processes": ["sleeper"] })
    );
    let (_, status) = setup.json(&["status", "-w", "triage"]);
    assert_eq!(status["data"][0]["state"], "running", "{status}");
    assert_eq!(
        status["summary"]["reclaimed"]["processes"],
        serde_json::json!(["sleeper"]),
        "{status}"
    );

    // A second reclaim finishes the stop and keeps the same mark.
    let (exit, document) = setup.json(&["reclaim", "--need", "memory=1K"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(row(&document, "triage")["state"], "stopped", "{document}");
    assert_eq!(setup.state("triage"), "stopped");
    assert_eq!(
        mark(&setup, "triage"),
        serde_json::json!({ "processes": ["sleeper"] })
    );

    let (exit, document) = setup.json(&["up", "-w", "triage"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(setup.state("triage"), "running");
    assert_eq!(mark(&setup, "triage"), Value::Null);
}

#[test]
fn a_reclaim_whose_stop_fails_after_its_mark_keeps_the_mark_and_the_running_unit() {
    let setup = Setup::new();
    setup.idle_age("0s");
    setup.running("triage");
    let held = hold_phase_lock(&setup);
    // The stop waits five seconds for phase's lock, then fails as busy.
    let (exit, document) = setup.json(&["reclaim", "--need", "memory=1K"]);
    drop(held);
    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["failures"][0]["key"], "triage", "{document}");
    assert_eq!(
        document["failures"][0]["code"], "mxv::workspace::busy",
        "{document}"
    );

    let (_, status) = setup.json(&["status", "-w", "triage"]);
    assert_eq!(status["data"][0]["state"], "running", "{status}");
    assert_eq!(
        status["summary"]["reclaimed"]["processes"],
        serde_json::json!(["sleeper"]),
        "{status}"
    );

    // `up` without names starts the marked set, which still runs, and
    // removes the mark.
    let (exit, document) = setup.json(&["up", "-w", "triage"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(setup.state("triage"), "running");
    assert_eq!(mark(&setup, "triage"), Value::Null);
}
