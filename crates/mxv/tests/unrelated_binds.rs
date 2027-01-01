//! End-to-end tests of a workspace in which mxv refuses a host process's
//! starmap file, or a bind in it: a task of `mxv run` and a command of
//! `mxv exec` with no unit start no process, so they run and name each such
//! process, and every command that starts or enters a process still refuses.
//!
//! The workspace holds one checkout, `app`. Its process `server` requires a
//! variable whose bind names a need of a repository that the workspace has no
//! checkout of.

#![cfg(test)]
#![expect(
    clippy::disallowed_methods,
    reason = "the tests write the files that a person would and start mxv"
)]

#[path = "support/build_dir.rs"]
mod build_dir;
#[path = "support/fake_rustack.rs"]
mod fake_rustack;
#[path = "support/grants.rs"]
mod grants;
#[path = "support/git.rs"]
mod support;
#[path = "support/ports.rs"]
mod test_ports;

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

use serde_json::{Value, json};
use tempfile::TempDir;

use crate::support::{GIT_ENV, PATH, repository};
use crate::test_ports::PortBlock;

/// The workspace of each test.
const NAME: &str = "triage";

/// A manifest whose process `server` reads `server.toml`, with the need that
/// a bind of that file names, a port, and the task `check`.
const APP: &str = r#"ports = ["http"]

[needs.tenancy]
repo = "github.com/acme/tenancy"
from = "http"

[processes.server]
argv = ["sh", "-c", "echo ready; exec sleep 60"]
ports = { PORT = "http" }
listen = "http"
ready = { log = "^ready$" }
starmap = "server.toml"

[tasks.check]
argv = ["sh", "-c", "echo checked"]
gate = false
"#;

/// A process without a starmap file.
const IDLE: &str = "\n[processes.idle]\nargv = [\"sh\", \"-c\", \"echo ready; exec sleep 60\"]\nready = { log = \"^ready$\" }\nstarmap = \"idle.toml\"\n";

/// A dynamodb service, which mxv serves itself, and the task `probe`, which
/// needs it and fails when its table is not there.
const PROBE: &str = r#"
[service.store]
kind = "dynamodb"
tables.mxv-test-items = { hash = "pk:S" }
env = { STORE_TABLE = "{table.mxv-test-items}" }

[tasks.probe]
argv = ["sh", "probe.sh"]
gate = false
needs = ["store"]
"#;

/// The script of the task `probe`.
const ASK_STORE: &str = r#"curl -sSf -o /dev/null -X POST "$AWS_ENDPOINT_URL_DYNAMODB" -H 'X-Amz-Date: 20260101T000000Z' -H 'Authorization: AWS4-HMAC-SHA256 Credential=test/20260101/us-east-1/dynamodb/aws4_request, SignedHeaders=host, Signature=0' -H 'X-Amz-Target: DynamoDB_20120810.DescribeTable' -H 'Content-Type: application/x-amz-json-1.0' -d "{\"TableName\":\"$STORE_TABLE\"}" && echo reached
"#;

/// The starmap file whose one required variable names the need `tenancy`.
const BOUND: &str = "[variables.TENANCY_URL]\npurpose = \"The URL of tenancy.\"\ntype = \"string\"\nunset = \"required\"\nshow = \"shown\"\nsource = \"provided\"\nbind = { provided = \"multiverse/url\", need = \"tenancy\" }\n";

/// A starmap file that declares no variable.
const EMPTY: &str = "variables = {}\n";

/// The value that a file which does not parse holds where no value belongs.
const VALUE: &str = "made-up-value-of-the-file";

/// The line about the process `server`.
const SERVER_LEFT_OUT: &str = "info: server: left out of this command, because its variables cannot be resolved; `mxv up server` says why\n";

/// A temporary directory with a repository, a workspace root, the XDG
/// directories and one workspace, which it stops when it drops.
struct Setup {
    /// The temporary directory.
    dir: TempDir,
    /// The block of host ports that the state directory allocates from, which
    /// the test holds until it ends.
    _ports: PortBlock,
}

impl Setup {
    /// Creates the workspace [`NAME`] with `manifest` as its checkout's
    /// `mxv.toml` and `server` as the starmap file of `server`.
    fn new(manifest: &str, server: &str) -> Self {
        // The sandbox denies the per-user temporary directory, so the
        // test's files lie in the build's target directory.
        let dir = build_dir::test_dir();
        let root = dir.path().canonicalize().unwrap();
        repository(&root);
        fs::create_dir_all(root.join("config/mxv")).unwrap();
        fake_rustack::install(&root.join("bin"));
        let ports = PortBlock::claim();
        fs::write(root.join("config/mxv/config.toml"), ports.config_line()).unwrap();
        let setup = Self { dir, _ports: ports };
        setup.json(&["new", NAME, "--repo", "app"]);
        setup.write("mxv.toml", manifest);
        setup.write("server.toml", server);
        setup.write("idle.toml", EMPTY);
        setup.write("probe.sh", ASK_STORE);
        setup
    }

    fn root(&self) -> PathBuf {
        self.dir.path().canonicalize().unwrap()
    }

    /// Writes `text` to the file `path` of the checkout.
    fn write(&self, path: &str, text: &str) {
        let checkout = self.root().join("workspaces").join(NAME).join("app");
        fs::write(checkout.join(path), text).unwrap();
    }

    /// Runs `mxv <args>`.
    fn mxv(&self, args: &[&str]) -> Output {
        let root = self.root();
        grants::before(&root.join("state/mxv"), args);
        Command::new(env!("CARGO_BIN_EXE_mxv"))
            .args(args)
            .current_dir(&root)
            .env_clear()
            .env("PATH", format!("{}:{PATH}", root.join("bin").display()))
            .envs(GIT_ENV.iter().copied())
            .env("HOME", &root)
            .env("XDG_CONFIG_HOME", root.join("config"))
            .env("XDG_STATE_HOME", root.join("state"))
            .env("XDG_DATA_HOME", root.join("data"))
            .env("MXV_ROOT", root.join("workspaces"))
            .stdin(Stdio::null())
            .output()
            .unwrap()
    }

    /// Runs `echo ran` through `mxv exec` with no unit.
    fn exec(&self) -> Output {
        self.mxv(&["exec", "-w", NAME, "--no-gate", "--", "echo", "ran"])
    }

    /// Runs the task `name`.
    fn run(&self, name: &str) -> Output {
        self.mxv(&["run", "-w", NAME, name])
    }

    /// Runs `mxv <args> --json`, asserts that it succeeded, and returns the
    /// document.
    fn json(&self, args: &[&str]) -> Value {
        let output = self.mxv(&[args, &["--json"]].concat());
        assert_eq!(output.status.code(), Some(0), "{args:?}: {output:?}");
        serde_json::from_slice(&output.stdout).unwrap()
    }

    /// Runs `mxv <args> --json`, asserts that it failed, and returns the
    /// failure.
    fn refused(&self, args: &[&str]) -> Value {
        let output = self.mxv(&[args, &["--json"]].concat());
        assert_eq!(output.status.code(), Some(1), "{args:?}: {output:?}");
        serde_json::from_slice(&output.stdout).unwrap()
    }

    /// Returns the ports that the workspace holds.
    fn ports(&self) -> Value {
        self.json(&["show", NAME])["data"][0]["ports"].clone()
    }

    /// Returns the name, the state and the process id of each unit that
    /// `mxv status` lists.
    fn units(&self) -> Vec<(String, String, Option<u64>)> {
        let status = self.json(&["status", "-w", NAME]);
        let rows = status["data"].as_array().unwrap().iter();
        rows.map(|row| {
            let text = |key: &str| row[key].as_str().unwrap().to_owned();
            (text("name"), text("state"), row["pid"].as_u64())
        })
        .collect()
    }
}

impl Drop for Setup {
    fn drop(&mut self) {
        let _ = self.mxv(&["down", "-w", NAME]);
    }
}

/// Asserts that `output` is of a command that exited with 0 and wrote `out`
/// to standard output and `err` to standard error.
#[track_caller]
fn assert_ran(output: &Output, out: &str, err: &str) {
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(String::from_utf8_lossy(&output.stdout), out);
    assert_eq!(String::from_utf8_lossy(&output.stderr), err);
}

/// Asserts that `output` is of a command that mxv refused with `code` before
/// it ran.
#[track_caller]
fn assert_refused(output: &Output, code: &str) {
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert_eq!(String::from_utf8_lossy(&output.stdout), "");
    let shown = String::from_utf8_lossy(&output.stderr);
    assert!(shown.contains(&format!("code:  {code}\n")), "{shown}");
    assert!(!shown.contains("left out of this command"), "{shown}");
}

#[test]
fn a_command_runs_and_names_the_process_whose_bind_is_refused() {
    let setup = Setup::new(APP, BOUND);
    assert_ran(&setup.exec(), "ran\n", SERVER_LEFT_OUT);
}

#[test]
fn a_task_without_needs_runs_and_names_the_process_whose_bind_is_refused() {
    let setup = Setup::new(APP, BOUND);
    assert_ran(&setup.run("check"), "checked\n", SERVER_LEFT_OUT);
}

#[test]
fn a_task_starts_the_service_that_it_needs_and_not_the_process_whose_bind_is_refused() {
    let setup = Setup::new(&format!("{APP}{PROBE}"), BOUND);

    let first = setup.run("probe");

    let starts = "mxv: starting mxv-aws and mxv-provision for the task \"probe\"; the services run until `mxv down --workspace triage`.\n";
    assert_ran(&first, "reached\n", &format!("{starts}{SERVER_LEFT_OUT}"));
    let units = setup.units();
    let running = |name: &str| {
        units
            .iter()
            .any(|(unit, state, _)| unit == name && state == "running")
    };
    assert!(running("mxv-aws") && !running("server"), "{units:?}");
    // The services run, so the next run starts and restarts none.
    assert_ran(&setup.run("probe"), "reached\n", SERVER_LEFT_OUT);
    assert_eq!(setup.units(), units);
}

#[test]
fn up_and_restart_still_refuse_the_bind_and_start_nothing() {
    let setup = Setup::new(&format!("{APP}{IDLE}"), BOUND);
    let checkout = setup.root().join("workspaces/triage/app");
    let file = checkout.join("mxv.toml").display().to_string();
    let reason = format!(
        "the workspace has no checkout of \"github.com/acme/tenancy\", which the need `tenancy` of \"{file}\" names"
    );
    let expected = json!({
        "schema": "mxv/failure/v1",
        "code": "mxv::manifest::provided_unknown",
        "message": format!(
            "the starmap file \"{}\" of `server` binds TENANCY_URL to the need \"tenancy\", and {reason}",
            checkout.join("server.toml").display()
        ),
        "fields": {
            "unit": "server",
            "variable": "TENANCY_URL",
            "app": "",
            "port": "listen",
            "binds": [{
                "unit": "server",
                "variable": "TENANCY_URL",
                "app": "",
                "port": "listen",
                "checkout": null,
                "need": "tenancy",
                "repo": "github.com/acme/tenancy",
                "file": file,
                "reason": reason,
            }],
        },
        "recovery": {
            "kind": "run",
            "call": "mxv add --workspace triage --repo github.com/acme/tenancy",
        },
    });
    for args in [
        &["up", "-w", NAME][..],
        &["up", "-w", NAME, "server"],
        &["restart", "-w", NAME, "server"],
    ] {
        assert_eq!(setup.refused(args), expected, "{args:?}");
    }
    let units = setup.units();
    assert!(
        units.iter().all(|(_, state, _)| state != "running"),
        "{units:?}"
    );
}

#[test]
fn a_command_in_the_context_of_a_unit_is_still_refused() {
    let setup = Setup::new(&format!("{APP}{IDLE}"), EMPTY);
    setup.json(&["up", "-w", NAME]);
    setup.write("server.toml", BOUND);
    for unit in ["server", "idle"] {
        let output = setup.mxv(&["exec", "-w", NAME, unit, "--", "echo", "ran"]);
        assert_refused(&output, "mxv::manifest::provided_unknown");
    }
}

#[test]
fn a_process_that_runs_keeps_running_and_the_workspace_keeps_its_ports() {
    let setup = Setup::new(&format!("{APP}{IDLE}{PROBE}"), EMPTY);
    setup.json(&["up", "-w", NAME]);
    let (units, ports) = (setup.units(), setup.ports());
    let server = units.iter().find(|(name, _, _)| name == "server").unwrap();
    assert!(server.1 == "running" && server.2.is_some(), "{units:?}");
    assert!(ports["http"].is_u64(), "{ports}");
    setup.write("server.toml", BOUND);

    assert_ran(&setup.exec(), "ran\n", SERVER_LEFT_OUT);
    assert_ran(&setup.run("check"), "checked\n", SERVER_LEFT_OUT);
    assert_ran(&setup.run("probe"), "reached\n", SERVER_LEFT_OUT);

    assert_eq!(setup.units(), units);
    assert_eq!(setup.ports(), ports);
}

#[test]
fn a_command_receives_the_port_of_the_process_that_is_left_out() {
    let setup = Setup::new(APP, BOUND);
    let output = setup.mxv(&[
        "exec",
        "-w",
        NAME,
        "--no-gate",
        "--",
        "sh",
        "-c",
        "echo $MXV_PORT_HTTP",
    ]);
    let port = setup.ports()["http"].as_u64().unwrap();
    assert_ran(&output, &format!("{port}\n"), SERVER_LEFT_OUT);
}

#[test]
fn each_refused_process_has_a_line_in_order_that_holds_no_value_of_its_file() {
    let setup = Setup::new(&format!("{APP}{IDLE}"), BOUND);
    setup.write(
        "idle.toml",
        &format!("[variables.TOKEN]\npurpose = 3\nbind = {{ one-password = \"{VALUE}\" }}\n"),
    );

    let output = setup.exec();

    let idle = SERVER_LEFT_OUT.replace("server", "idle");
    assert_ran(&output, "ran\n", &format!("{idle}{SERVER_LEFT_OUT}"));
    assert!(!String::from_utf8_lossy(&output.stderr).contains(VALUE));
}

#[test]
fn a_process_that_depends_on_the_one_left_out_refuses_nothing_and_has_no_line() {
    let worker = "\n[processes.worker]\nargv = [\"sleep\", \"60\"]\ndepends_on = [\"server\"]\npermissions = { connect = [\"server\"] }\n";
    let setup = Setup::new(&format!("{APP}{worker}"), BOUND);
    assert_ran(&setup.exec(), "ran\n", SERVER_LEFT_OUT);
    assert_ran(&setup.run("check"), "checked\n", SERVER_LEFT_OUT);
}

#[test]
fn a_task_that_lists_a_secret_of_a_file_that_does_not_parse_is_refused() {
    let report = "\n[tasks.report]\nargv = [\"echo\", \"ran\"]\ngate = false\nstarmap = \"server.toml\"\nsecrets = [\"TOKEN\"]\n";
    let setup = Setup::new(
        &format!("{APP}{report}"),
        &format!("[variables.TOKEN]\npurpose = 3\nbind = {{ one-password = \"{VALUE}\" }}\n"),
    );

    let output = setup.run("report");

    assert_refused(&output, "mxv::manifest::starmap_invalid");
    assert!(!String::from_utf8_lossy(&output.stderr).contains(VALUE));
    // A task that lists none runs, because it receives nothing of the file.
    assert_ran(&setup.run("check"), "checked\n", SERVER_LEFT_OUT);
}

#[test]
fn another_fault_of_the_manifest_still_refuses_a_command_and_a_task() {
    let faulty = IDLE.replace("starmap = \"idle.toml\"", "env = { PATH = \"/bin\" }");
    let after = format!("{faulty}depends_on = [\"server\"]\n");
    for fault in [faulty, after] {
        let setup = Setup::new(&format!("{APP}{fault}"), BOUND);
        assert_refused(&setup.exec(), "mxv::manifest::unrunnable");
        assert_refused(&setup.run("check"), "mxv::manifest::unrunnable");
    }
}
