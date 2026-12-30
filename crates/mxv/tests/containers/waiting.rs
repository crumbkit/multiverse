//! End-to-end tests of an `up` that waits for two containers at once. A
//! container of [`held`] answers only once the test lets it, so each test
//! fixes what has happened before it goes on.

#![expect(
    clippy::disallowed_types,
    reason = "a test holds the child mxv that it ends"
)]

use std::fs;
use std::os::unix::process::{CommandExt as _, ExitStatusExt as _};
use std::path::PathBuf;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use rustix::process::{Pid, Signal, kill_process_group};
use serde_json::Value;

use super::{
    GIT_ENV, IMAGE, MOST_WAIT, PATH, Setup, docker, docker_config, docker_runs, grants, row, web,
    write,
};

/// Returns a manifest with one container for each of `names`, which
/// answers on its port once it has the file `/go`.
fn held(names: &[&str]) -> String {
    let mut manifest = format!("ports = {names:?}\n");
    for name in names {
        manifest.push_str(&format!(
            "\n[containers.{name}]\nimage = \"{IMAGE}\"\ncommand = [\"sh\", \"-c\", \"trap 'exit 0' TERM; until [ -e /go ]; do sleep 0.1; done; httpd -f -p 80 & wait\"]\nports = {{ 80 = \"{name}\" }}\n"
        ));
    }
    manifest
}

impl Setup {
    /// Starts `mxv up` in a process group of its own, as a terminal does.
    fn begin_up(&self) -> Child {
        let root = self.root();
        let args = ["up", "-w", &self.name];
        grants::before(&root.join("state/mxv"), &args);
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
            .env("DOCKER_CONFIG", docker_config())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .process_group(0)
            .spawn()
            .unwrap()
    }

    /// Returns the ids of the containers that phase's run record names as
    /// running.
    fn recorded_ids(&self) -> Vec<String> {
        let Some(id) = self.workspace_id() else {
            return Vec::new();
        };
        let path: PathBuf = self.root().join(format!("state/mxv/phase/runs/{id}.json"));
        let Ok(text) = fs::read_to_string(path) else {
            return Vec::new();
        };
        let record: Value = serde_json::from_str(&text).unwrap();
        record["containers"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|entry| entry["state"] == "running")
            .filter_map(|entry| entry["id"].as_str().map(str::to_owned))
            .collect()
    }

    /// Waits until the record names two running containers and none of
    /// `before`, and returns their ids.
    fn two_waiting(&self, before: &[String]) -> Vec<String> {
        let deadline = Instant::now() + MOST_WAIT;
        while Instant::now() < deadline {
            let ids = self.recorded_ids();
            if ids.len() == 2 && !ids.iter().any(|id| before.contains(id)) {
                return ids;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!("up never waited for two containers at once");
    }
}

/// Sends `signal` to the group of `up`, and returns how it ended.
fn end(mut up: Child, signal: Signal) -> ExitStatus {
    let group = Pid::from_raw(i32::try_from(up.id()).unwrap()).unwrap();
    kill_process_group(group, signal).unwrap();
    up.wait().unwrap()
}

#[test]
fn two_containers_that_a_killed_up_waited_for_are_removed_by_down() {
    if !docker_runs("two_containers_that_a_killed_up_waited_for_are_removed_by_down") {
        return;
    }
    let setup = Setup::new("mxvtest-kill-two", &held(&["db", "cache"]));
    let up = setup.begin_up();
    setup.two_waiting(&[]);
    assert_eq!(end(up, Signal::KILL).signal(), Some(9));
    assert_eq!(setup.containers().len(), 2);

    let (exit, document) = setup.json(&["down", "-w", "mxvtest-kill-two"]);

    assert_eq!(exit, 0, "{document}");
    assert!(setup.containers().is_empty());
}

// The containers answer only after both of them run, so the second `up`
// also proves that neither wait holds up the launch of the other.
#[test]
fn the_next_up_replaces_two_containers_that_a_killed_up_waited_for() {
    if !docker_runs("the_next_up_replaces_two_containers_that_a_killed_up_waited_for") {
        return;
    }
    let setup = Setup::new("mxvtest-again-two", &held(&["db", "cache"]));
    let up = setup.begin_up();
    let killed = setup.two_waiting(&[]);
    end(up, Signal::KILL);

    let mut up = setup.begin_up();
    for id in setup.two_waiting(&killed) {
        let (touched, _) = docker(&["exec", &id, "touch", "/go"]);
        assert!(touched);
    }
    let status = up.wait().unwrap();

    assert!(status.success(), "{status:?}");
    let (_, document) = setup.json(&["status", "-w", "mxvtest-again-two"]);
    for name in ["db", "cache"] {
        assert_eq!(row(&document, name)["state"], "running", "{document}");
    }
    assert_eq!(setup.containers().len(), 2);
}

#[test]
fn a_ctrl_c_while_up_waits_for_two_containers_removes_both() {
    if !docker_runs("a_ctrl_c_while_up_waits_for_two_containers_removes_both") {
        return;
    }
    let setup = Setup::new("mxvtest-int-two", &held(&["db", "cache"]));
    let up = setup.begin_up();
    setup.two_waiting(&[]);

    let status = end(up, Signal::INT);

    assert_eq!(status.code(), Some(130), "{status:?}");
    assert!(setup.containers().is_empty());
}

#[test]
fn a_container_that_exits_while_another_waits_fails_up_with_its_code_and_both_are_removed() {
    if !docker_runs("a_container_that_exits_while_another_waits") {
        return;
    }
    let mut manifest = held(&["db"]);
    manifest.push_str(&format!(
        "\n[containers.job]\nimage = \"{IMAGE}\"\ncommand = [\"sh\", \"-c\", \"echo cannot serve; exit 3\"]\n"
    ));
    let setup = Setup::new("mxvtest-exit-two", &manifest);

    let (exit, document) = setup.json(&["up", "-w", "mxvtest-exit-two"]);

    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["code"], "mxv::process::exited");
    assert_eq!(document["fields"]["process"], "job");
    assert_eq!(document["fields"]["code"], 3);
    assert!(setup.containers().is_empty());
}

#[test]
fn an_up_of_two_containers_asks_docker_for_its_versions_once() {
    if !docker_runs("an_up_of_two_containers_asks_docker_for_its_versions_once") {
        return;
    }
    let second = web().replace("ports = [\"web\"]", "").replace("web", "api");
    let manifest = web().replace("ports = [\"web\"]", "ports = [\"web\", \"api\"]") + &second;
    let setup = Setup::new("mxvtest-versions", &manifest);
    let bin = setup.root().join("counting-bin");
    let calls = setup.root().join("calls");
    let found = Command::new("sh")
        .args(["-c", "command -v docker"])
        .env("PATH", PATH)
        .output()
        .unwrap();
    let real = String::from_utf8(found.stdout).unwrap();
    fs::create_dir_all(&bin).unwrap();
    let wrapper = bin.join("docker");
    write(
        &wrapper,
        &format!(
            "#!/bin/sh\necho \"$1 $2\" >> '{}'\nexec '{}' \"$@\"\n",
            calls.display(),
            real.trim()
        ),
    );
    let made = Command::new("chmod")
        .args(["+x", &wrapper.display().to_string()])
        .env("PATH", PATH)
        .status()
        .unwrap();
    assert!(made.success());

    let args = ["up", "-w", "mxvtest-versions"];
    let path = format!("{}:{PATH}", bin.display());
    let (exit, document) = setup.json_with(setup.command(&path, &args), &args);

    assert_eq!(exit, 0, "{document}");
    let calls = fs::read_to_string(calls).unwrap();
    let count = |call: &str| calls.lines().filter(|line| *line == call).count();
    assert_eq!(count("version --format"), 1, "{calls}");
    assert_eq!(count("compose version"), 1, "{calls}");
    assert_eq!(count("compose --project-name"), 2, "{calls}");
}
