//! Starts a sandboxed app through the run files that mxv's environment
//! builds, so phase's sandbox runs under mxv's real layout: phase keeps its
//! state in `<mxv state>/phase`, mxv protects its state directory and its
//! mirrors, and the built `mxv` binary is the keeper and the launcher.
//! The first test gives the app its permissions in phase's plan. The
//! second declares them in a manifest's `[processes.<name>.permissions]`
//! and runs the built `mxv` binary, on macOS, where phase's sandbox is
//! Seatbelt.

#![cfg(test)]
#![cfg(any(target_os = "macos", target_os = "linux"))]
#![expect(
    clippy::disallowed_methods,
    reason = "the tests read the real clock and the files and directories that they and the code under test write"
)]

#[cfg(target_os = "macos")]
#[path = "support/grants.rs"]
mod grants;
#[cfg(target_os = "macos")]
#[path = "support/git.rs"]
mod support;

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, Instant, SystemTime};

use multiverse::CallerEnvironment;
use multiverse::phase::{
    AppName, AppOutcome, AppPlan, AppliedEnvironment, Cancel, EnvironmentError, EnvironmentSource,
    Permissions, Plan, ProcessName, ProcessPlan, RunnerKind, Sandboxing, Selection, Source,
    UpDeadlines, WorkspaceId,
};
use mxv::{Bases, Environment};

/// The `PATH` of each run and of each app: the system's own directories. On
/// macOS `/usr/bin/git` is there the stand-in that asks `xcrun` for git, so
/// these tests run mxv as on a Mac whose `PATH` holds no other git.
const SYSTEM_PATH: &str = "/usr/bin:/bin";

/// An environment source that gives each process no variables.
struct Nothing;

impl EnvironmentSource for Nothing {
    fn resolve(
        &self,
        _app: &AppName,
        _process: &ProcessName,
        _deadline: Instant,
    ) -> Result<Box<dyn AppliedEnvironment>, EnvironmentError> {
        Ok(Box::new(Nothing))
    }
}

impl AppliedEnvironment for Nothing {
    fn names(&self) -> BTreeSet<String> {
        BTreeSet::new()
    }

    fn expires_at(&self) -> Option<SystemTime> {
        None
    }

    fn digest(&self, key: &[u8; 32]) -> [u8; 32] {
        *key
    }

    fn apply_as(&self, _command: &mut Command, _reference: &dyn Fn(&str) -> Option<String>) {}
}

#[test]
fn a_sandboxed_app_starts_under_mxvs_own_layout_and_writes_its_own_state() {
    // The per-user temporary directory is protected, so the test's files
    // lie in the build's target directory.
    let root = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let home = root.path().canonicalize().unwrap();
    let bases = Bases {
        config: home.join(".config"),
        state: home.join(".local/state"),
        data: home.join(".local/share"),
        home: home.clone(),
    };
    let workspace = bases.data.join("mxv/workspaces/reading-list");
    let checkout = workspace.join("api");
    std::fs::create_dir_all(&checkout).unwrap();
    let caller = CallerEnvironment::from_vars([
        (OsString::from("PATH"), OsString::from(SYSTEM_PATH)),
        (OsString::from("HOME"), home.clone().into_os_string()),
    ]);
    // The reader returns MXV_TEST_KEYCHAIN, so the run files keep saved
    // secrets in the scratch directory in place of the login Keychain.
    let environment = Environment::read(
        |name| (name == "MXV_TEST_KEYCHAIN").then(|| OsString::from("1")),
        Some(bases.clone()),
    )
    .with_caller(caller, Some(PathBuf::from(env!("CARGO_BIN_EXE_mxv"))));
    let runs = environment.runs_for_tests().unwrap();
    assert!(
        matches!(runs.keychain(), multiverse::KeychainPlace::Scratch(_)),
        "{:?}",
        runs.keychain()
    );
    let phase = runs.phase();
    let mxv_state = bases.state.join("mxv");
    let mut api = AppPlan::new(
        "api".parse().unwrap(),
        RunnerKind::Host,
        Source::checkout(checkout.clone(), None),
    );
    api.permissions = Some(Permissions::default());
    let script = "echo state > \"$TMPDIR/../state/file\" && echo ready; exec sleep 30".to_owned();
    let mut server = ProcessPlan::new(
        "server".parse().unwrap(),
        vec!["/bin/sh".into(), "-c".into(), script],
    );
    server.ready = Some(multiverse::phase::Probe::new(
        multiverse::phase::ProbeCheck::log("^ready$".to_owned()),
    ));
    api.processes.push(server);
    let id: WorkspaceId = "0b9f3c8e".parse().unwrap();
    let plan = Plan::new("reading-list".parse().unwrap(), id.clone(), vec![api])
        .unwrap()
        .with_workspace_dir(workspace.clone(), vec![workspace.join("mxv.toml")]);
    let soon = Instant::now() + Duration::from_secs(30);

    let up = phase
        .up(
            &plan,
            &Selection::All,
            &Nothing,
            UpDeadlines::new(soon, soon),
            &Cancel::new(),
        )
        .unwrap();
    let state_file = mxv_state.join(format!("phase/apps/{id}/api/state/file"));
    let written = std::fs::read_to_string(&state_file);
    let status = phase.status(&id, Some(&plan));
    phase.down(&id, &Selection::All, soon).unwrap();

    assert_eq!(up.apps[0].outcome, AppOutcome::Started, "{up:?}");
    assert_eq!(written.unwrap(), "state\n");
    let rows = status.unwrap().rows;
    let sandbox = rows[0].sandbox.clone().unwrap();
    assert!(
        matches!(sandbox, Sandboxing::Seatbelt { .. })
            || cfg!(target_os = "linux") && matches!(sandbox, Sandboxing::Unsandboxed { .. }),
        "{sandbox:?}"
    );
}

/// A workspace that the built `mxv` binary runs in a directory of the
/// build's target directory, with its own config, state and workspace
/// root, which it stops when it is dropped.
#[cfg(target_os = "macos")]
struct Sandboxed {
    /// The temporary directory.
    dir: tempfile::TempDir,
}

#[cfg(target_os = "macos")]
impl Sandboxed {
    /// Creates a repository and the workspace `triage` of it, and writes
    /// `manifest` as the `mxv.toml` of its checkout. The per-user
    /// temporary directory is protected, so the files lie in the build's
    /// target directory.
    fn new(manifest: &str) -> Self {
        let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
        let sandboxed = Self { dir };
        support::repository(&sandboxed.root());
        let (exit, document) = sandboxed.json(&["new", "triage", "--repo", "app"]);
        assert_eq!(exit, 0, "{document}");
        sandboxed.write_manifest(manifest);
        sandboxed
    }

    /// Writes `manifest` as the `mxv.toml` of the checkout.
    fn write_manifest(&self, manifest: &str) {
        #[expect(
            clippy::disallowed_methods,
            reason = "the test writes the manifest that a person would write in a checkout"
        )]
        std::fs::write(self.checkout().join("mxv.toml"), manifest).unwrap();
    }

    /// Returns the row of the unit `name` in the JSON document of a
    /// process verb.
    fn row(document: &serde_json::Value, name: &str) -> serde_json::Value {
        document["data"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["name"] == name)
            .unwrap_or_else(|| panic!("no row {name} in {document}"))
            .clone()
    }

    fn root(&self) -> PathBuf {
        self.dir.path().canonicalize().unwrap()
    }

    fn checkout(&self) -> PathBuf {
        self.root().join("workspaces/triage/app")
    }

    fn command(&self, args: &[&str]) -> snapbox::cmd::Command {
        grants::before(&self.root().join("state/mxv"), args);
        self.program(env!("CARGO_BIN_EXE_mxv"), args)
    }

    /// Returns the command that runs `program` with `args` and mxv's
    /// environment. A program that wraps mxv, such as `script`, may run
    /// `mxv up` on a terminal, where mxv would ask, so every workspace's
    /// grant is written first.
    fn program(&self, program: &str, args: &[&str]) -> snapbox::cmd::Command {
        let root = self.root();
        if program != env!("CARGO_BIN_EXE_mxv") {
            grants::grant_all(&root.join("state/mxv"));
        }
        snapbox::cmd::Command::new(program)
            .args(args)
            .current_dir(&root)
            .env_clear()
            .env("PATH", SYSTEM_PATH)
            .envs(support::GIT_ENV.iter().copied())
            .env("HOME", &root)
            .env("XDG_CONFIG_HOME", root.join("config"))
            .env("XDG_STATE_HOME", root.join("state"))
            .env("XDG_DATA_HOME", root.join("data"))
            .env("MXV_ROOT", root.join("workspaces"))
    }

    /// Runs `mxv` with `args` and `--json`, and returns the exit code and
    /// the JSON document.
    fn json(&self, args: &[&str]) -> (i32, serde_json::Value) {
        Self::document(self.command(args), args)
    }

    /// Runs `mxv` with `args` and `--json` without the grant that a person
    /// at a terminal would give, and returns the exit code and the JSON
    /// document.
    fn json_ungranted(&self, args: &[&str]) -> (i32, serde_json::Value) {
        Self::document(self.program(env!("CARGO_BIN_EXE_mxv"), args), args)
    }

    /// Runs `command`, the mxv command with `args`, with `--json`, and
    /// returns the exit code and the JSON document.
    fn document(command: snapbox::cmd::Command, args: &[&str]) -> (i32, serde_json::Value) {
        let output = command.arg("--json").output().unwrap();
        let document = serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
            panic!(
                "{args:?} printed no JSON ({error}): {}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            )
        });
        (output.status.code().unwrap(), document)
    }

    /// Runs `mxv` with `args`, and returns its standard output.
    fn text(&self, args: &[&str]) -> String {
        let output = self.command(args).output().unwrap();
        String::from_utf8(output.stdout).unwrap()
    }
}

#[cfg(target_os = "macos")]
impl Drop for Sandboxed {
    fn drop(&mut self) {
        let _ = self.json(&["down", "-w", "triage"]);
    }
}

#[cfg(target_os = "macos")]
#[test]
fn a_build_runs_under_its_processs_sandbox() {
    let script = "echo built > out/file && if echo x > denied 2>/dev/null; then exit 9; fi";
    let sandboxed = Sandboxed::new(&format!(
        r#"[processes.writer]
argv = ["/bin/sh", "-c", "echo ready; exec sleep 60"]
build = ["/bin/sh", "-c", {script:?}]
ready = {{ log = "^ready$" }}
permissions = {{ write = ["out"] }}
"#
    ));
    std::fs::create_dir(sandboxed.checkout().join("out")).unwrap();

    let (exit, up) = sandboxed.json(&["up", "-w", "triage"]);

    assert_eq!(exit, 0, "{up}");
    assert!(sandboxed.checkout().join("out/file").exists());
    assert!(!sandboxed.checkout().join("denied").exists());
}

#[cfg(target_os = "macos")]
#[test]
fn a_sandboxed_build_never_receives_the_terminal_that_mxv_runs_on() {
    let script = "if [ -t 0 ] || [ -t 1 ] || [ -t 2 ]; then echo yes > out/terminal; else echo no > out/terminal; fi; echo the-build-ran";
    let sandboxed = Sandboxed::new(&format!(
        r#"[processes.writer]
argv = ["/bin/sh", "-c", "echo ready; exec sleep 60"]
build = ["/bin/sh", "-c", {script:?}]
ready = {{ log = "^ready$" }}
permissions = {{ write = ["out"] }}
"#
    ));
    std::fs::create_dir(sandboxed.checkout().join("out")).unwrap();

    // `script` runs mxv with a new pty as its standard streams.
    let output = sandboxed
        .program(
            "/usr/bin/script",
            &[
                "-q",
                "/dev/null",
                env!("CARGO_BIN_EXE_mxv"),
                "up",
                "-w",
                "triage",
            ],
        )
        .output()
        .unwrap();

    let printed = String::from_utf8_lossy(&output.stdout);
    assert_eq!(output.status.code(), Some(0), "{printed}");
    assert_eq!(
        std::fs::read_to_string(sandboxed.checkout().join("out/terminal")).unwrap(),
        "no\n",
        "{printed}"
    );
    assert!(printed.contains("the-build-ran"), "{printed}");
}

#[cfg(target_os = "macos")]
#[test]
fn a_sandboxed_build_and_exec_cannot_use_a_terminal_that_mxv_holds_on_descriptor_3() {
    let check = |file: &str| {
        format!("if [ -t 3 ]; then echo terminal > out/{file}; else echo none > out/{file}; fi")
    };
    let build = check("build");
    let exec = check("exec");
    let sandboxed = Sandboxed::new(&format!(
        r#"[processes.writer]
argv = ["/bin/sh", "-c", "echo ready; exec sleep 60"]
build = ["/bin/sh", "-c", {build:?}]
ready = {{ log = "^ready$" }}
permissions = {{ write = ["out"] }}
"#
    ));
    std::fs::create_dir(sandboxed.checkout().join("out")).unwrap();
    let mxv = env!("CARGO_BIN_EXE_mxv");
    // `script` gives the shell a new pty as its standard streams. The
    // shell keeps the pty on descriptor 3 alone, so mxv's standard streams
    // are no terminal and a sandboxed `exec` is not refused.
    let shell = format!(
        "exec 3<&0 </dev/null >/dev/null 2>&1; {mxv} up -w triage || exit 1; \
         exec {mxv} exec -w triage writer -- /bin/sh -c '{exec}'"
    );

    let output = sandboxed
        .program(
            "/usr/bin/script",
            &["-q", "/dev/null", "/bin/sh", "-c", &shell],
        )
        .output()
        .unwrap();

    let printed = String::from_utf8_lossy(&output.stdout);
    assert_eq!(output.status.code(), Some(0), "{printed}");
    let read = |file: &str| std::fs::read_to_string(sandboxed.checkout().join("out").join(file));
    assert_eq!(read("build").unwrap(), "none\n", "{printed}");
    assert_eq!(read("exec").unwrap(), "none\n", "{printed}");
}

#[cfg(target_os = "macos")]
#[test]
fn a_sandboxed_build_whose_program_does_not_exist_cannot_start() {
    let sandboxed = Sandboxed::new(
        r#"[processes.writer]
argv = ["/bin/sh", "-c", "echo ready; exec sleep 60"]
build = ["/no/such/program"]
ready = { log = "^ready$" }
permissions = { write = ["out"] }
"#,
    );
    std::fs::create_dir(sandboxed.checkout().join("out")).unwrap();

    let (exit, failure) = sandboxed.json(&["up", "-w", "triage"]);

    assert_eq!(exit, 1, "{failure}");
    assert_eq!(failure["code"], "mxv::build::unstartable", "{failure}");
}

#[cfg(target_os = "macos")]
#[test]
fn a_process_whose_manifest_grants_permissions_runs_sandboxed_and_cannot_write_outside_its_grants()
{
    let script = "echo granted > out/file && echo granted=written; \
        if echo denied > denied 2>/dev/null; then echo denied=written; else echo denied=refused; fi; \
        echo ready; exec sleep 60";
    let sandboxed = Sandboxed::new(&format!(
        r#"[processes.writer]
argv = ["/bin/sh", "-c", {script:?}]
ready = {{ log = "^ready$" }}
permissions = {{ write = ["out"] }}

[processes.plain]
argv = ["/bin/sh", "-c", "echo ready; exec sleep 60"]
ready = {{ log = "^ready$" }}
"#
    ));

    let (exit, up) = sandboxed.json(&["up", "-w", "triage"]);
    let logs = sandboxed.text(&["logs", "-w", "triage", "writer"]);
    let (_, status) = sandboxed.json(&["status", "-w", "triage"]);

    assert_eq!(exit, 0, "{up}");
    // The shell reports the refused redirection itself.
    assert_eq!(
        logs,
        "granted=written\n/bin/sh: denied: Operation not permitted\ndenied=refused\nready\n"
    );
    let checkout = sandboxed.checkout();
    assert!(checkout.join("out/file").exists());
    assert!(!checkout.join("denied").exists());
    let sandbox = |name: &str| {
        status["data"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["name"] == name)
            .unwrap_or_else(|| panic!("no row {name} in {status}"))["sandbox"]
            .clone()
    };
    assert!(
        sandbox("writer")
            .as_str()
            .is_some_and(|sandbox| sandbox.starts_with("seatbelt (partial: ")),
        "{status}"
    );
    assert_eq!(
        sandbox("plain"),
        "unsandboxed (its app declares no permissions)"
    );
}

#[cfg(target_os = "macos")]
#[test]
#[expect(
    clippy::disallowed_macros,
    reason = "the test prints on standard output why it skips, which the test runner shows"
)]
fn a_sandboxed_node_reports_its_version_into_the_log_that_mxv_keeps() {
    if !SYSTEM_PATH
        .split(':')
        .any(|dir| std::path::Path::new(dir).join("node").is_file())
    {
        println!("node=absent");
        return;
    }
    let sandboxed = Sandboxed::new(
        r#"[processes.node]
argv = ["/bin/sh", "-c", "node --version && echo ready; exec sleep 60"]
ready = { log = "^ready$" }
permissions = {}
"#,
    );

    let (exit, up) = sandboxed.json(&["up", "-w", "triage"]);
    let logs = sandboxed.text(&["logs", "-w", "triage", "node"]);

    assert_eq!(exit, 0, "{up}\n{logs}");
    let version = logs.lines().next().unwrap_or_default();
    assert!(
        version
            .strip_prefix('v')
            .is_some_and(|rest| rest.starts_with(|first: char| first.is_ascii_digit())),
        "{logs}"
    );
}

#[cfg(target_os = "macos")]
#[test]
fn up_restarts_a_running_process_under_the_sandbox_once_its_manifest_gains_permissions() {
    let without = "[processes.writer]\nargv = [\"/bin/sh\", \"-c\", \"echo ready; exec sleep 60\"]\nready = { log = \"^ready$\" }\n";
    let sandboxed = Sandboxed::new(without);
    let (exit, first) = sandboxed.json(&["up", "-w", "triage"]);
    assert_eq!(exit, 0, "{first}");
    let pid = Sandboxed::row(&first, "writer")["pid"].clone();

    sandboxed.write_manifest(&format!("{without}permissions = {{}}\n"));
    let (exit, second) = sandboxed.json(&["up", "-w", "triage"]);
    let (again, third) = sandboxed.json(&["up", "-w", "triage"]);

    assert_eq!(exit, 0, "{second}");
    let writer = Sandboxed::row(&second, "writer");
    assert_ne!(writer["pid"], pid, "{second}");
    assert!(
        writer["sandbox"]
            .as_str()
            .is_some_and(|sandbox| sandbox.starts_with("seatbelt (partial: ")),
        "{second}"
    );
    assert_eq!(
        writer["notes"],
        serde_json::json!([{
            "level": "info",
            "message": "restarted writer/main because its part of the plan changed",
        }]),
        "{second}"
    );
    assert_eq!(again, 0, "{third}");
    let writer_again = Sandboxed::row(&third, "writer");
    assert_eq!(writer_again["pid"], writer["pid"], "{third}");
    assert_eq!(writer_again["notes"], serde_json::json!([]), "{third}");
}

#[cfg(target_os = "macos")]
#[test]
fn exec_in_a_sandboxed_process_runs_the_command_under_the_processs_sandbox() {
    let sandboxed = Sandboxed::new(
        "[processes.writer]\nargv = [\"/bin/sh\", \"-c\", \"echo ready; exec sleep 60\"]\nready = { log = \"^ready$\" }\npermissions = { write = [\"out\"] }\n",
    );
    let (exit, up) = sandboxed.json(&["up", "-w", "triage"]);
    assert_eq!(exit, 0, "{up}");

    let output = sandboxed
        .command(&[
            "exec",
            "-w",
            "triage",
            "writer",
            "--",
            "/bin/sh",
            "-c",
            "echo granted > out/file && echo granted=written; \
             if echo denied > denied 2>/dev/null; then echo denied=written; else echo denied=refused; fi",
        ])
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "granted=written\ndenied=refused\n"
    );
    assert!(sandboxed.checkout().join("out/file").exists());
    assert!(!sandboxed.checkout().join("denied").exists());
}

#[cfg(target_os = "macos")]
#[test]
fn an_agents_mxv_exec_in_a_sandboxed_process_passes_the_agent_and_a_persons_passes_none() {
    let sandboxed = Sandboxed::new(
        "[processes.writer]\nargv = [\"/bin/sh\", \"-c\", \"echo ready; exec sleep 60\"]\nready = { log = \"^ready$\" }\npermissions = { write = [\"out\"] }\n",
    );
    let (exit, up) = sandboxed.json(&["up", "-w", "triage"]);
    assert_eq!(exit, 0, "{up}");
    let args = [
        "exec",
        "-w",
        "triage",
        "writer",
        "--",
        "/bin/sh",
        "-c",
        "echo \"[${AI_AGENT-unset}]\"",
    ];

    let agent = sandboxed
        .command(&args)
        .env("CLAUDECODE", "1")
        .output()
        .unwrap();
    let person = sandboxed.command(&args).output().unwrap();

    assert_eq!(
        String::from_utf8_lossy(&agent.stdout),
        "[claude-code]\n",
        "{agent:?}"
    );
    assert_eq!(
        String::from_utf8_lossy(&person.stdout),
        "[unset]\n",
        "{person:?}"
    );
}

#[cfg(target_os = "macos")]
#[test]
fn mxv_says_that_it_stopped_what_a_sandboxed_command_left_running() {
    let sandboxed = Sandboxed::new(
        "[processes.writer]\nargv = [\"/bin/sh\", \"-c\", \"echo ready; exec sleep 60\"]\nready = { log = \"^ready$\" }\npermissions = { write = [\"out\"] }\n",
    );
    let (exit, up) = sandboxed.json(&["up", "-w", "triage"]);
    assert_eq!(exit, 0, "{up}");
    for (script, line) in [
        (
            "sleep 60 & echo done",
            "mxv stopped processes that the command left running. A process that must keep running belongs in mxv.toml.\n",
        ),
        ("echo done", ""),
    ] {
        let output = sandboxed
            .command(&[
                "exec", "-w", "triage", "writer", "--", "/bin/sh", "-c", script,
            ])
            .output()
            .unwrap();

        assert!(output.status.success(), "{output:?}");
        assert_eq!(output.stdout, b"done\n", "{output:?}");
        assert_eq!(String::from_utf8(output.stderr).unwrap(), line);
    }
}

#[cfg(target_os = "macos")]
#[test]
fn sigint_to_mxv_stops_a_sandboxed_command_that_ignores_sigint() {
    use std::io::BufRead as _;
    let sandboxed = Sandboxed::new(
        "[processes.writer]\nargv = [\"/bin/sh\", \"-c\", \"echo ready; exec sleep 60\"]\nready = { log = \"^ready$\" }\npermissions = { write = [\"out\"] }\n",
    );
    let (exit, up) = sandboxed.json(&["up", "-w", "triage"]);
    assert_eq!(exit, 0, "{up}");
    let root = sandboxed.root();
    #[expect(
        clippy::disallowed_methods,
        reason = "the test runs mxv exec in the background and sends it SIGINT"
    )]
    let mut command = Command::new(env!("CARGO_BIN_EXE_mxv"));
    command
        .args([
            "exec",
            "-w",
            "triage",
            "writer",
            "--",
            "/bin/sh",
            "-c",
            "trap '' INT; echo started; sleep 60",
        ])
        .current_dir(&root)
        .env_clear()
        .env("PATH", SYSTEM_PATH)
        .envs(support::GIT_ENV.iter().copied())
        .env("HOME", &root)
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_STATE_HOME", root.join("state"))
        .env("XDG_DATA_HOME", root.join("data"))
        .env("MXV_ROOT", root.join("workspaces"))
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null());
    #[expect(
        clippy::disallowed_methods,
        reason = "the test runs mxv exec in the background and sends it SIGINT"
    )]
    let mut child = command.spawn().unwrap();
    let mut line = String::new();
    std::io::BufReader::new(child.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    assert_eq!(line, "started\n");

    let sent = snapbox::cmd::Command::new("kill")
        .args(["-INT", &child.id().to_string()])
        .env("PATH", SYSTEM_PATH)
        .output()
        .unwrap();
    assert!(sent.status.success(), "{sent:?}");

    let deadline = Instant::now() + Duration::from_secs(30);
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if Instant::now() >= deadline {
            drop(child.kill());
            panic!("mxv exec did not stop the sandboxed command");
        }
        std::thread::yield_now();
    };
    assert_eq!(status.code(), Some(143), "{status:?}");
}

#[cfg(target_os = "macos")]
#[test]
fn a_sandboxed_process_reaches_the_unit_its_connect_names_and_not_a_dependency_it_leaves_out() {
    // `named` also receives `unnamed`'s port, as a process that calls
    // another unit does. Each listener is ready once its port accepts.
    let listener = |port: &str, receives: &str| {
        format!(
            "[processes.{port}]\nargv = [\"/bin/sh\", \"-c\", \"exec nc -lk 127.0.0.1 \\\"$PORT\\\"\"]\nports = {{ PORT = \"{port}\"{receives} }}\nlisten = \"{port}\"\nready = {{ port = \"{port}\" }}\n"
        )
    };
    let sandboxed = Sandboxed::new(&format!(
        "ports = [\"named\", \"unnamed\"]\n\n{}\n{}\n[processes.client]\nargv = [\"/bin/sh\", \"-c\", \"echo ready; exec sleep 60\"]\nports = {{ NAMED = \"named\", UNNAMED = \"unnamed\" }}\nready = {{ log = \"^ready$\" }}\ndepends_on = [\"named\", \"unnamed\"]\npermissions = {{ connect = [\"named\"] }}\n",
        listener("named", ", PEER_PORT = \"unnamed\""),
        listener("unnamed", ""),
    ));
    let (exit, up) = sandboxed.json(&["up", "-w", "triage"]);
    assert_eq!(exit, 0, "{up}");

    let output = sandboxed
        .command(&[
            "exec",
            "-w",
            "triage",
            "client",
            "--",
            "/bin/sh",
            "-c",
            "check() { if nc -z -w 2 127.0.0.1 \"$2\" >/dev/null 2>&1; then echo \"$1=reached\"; else echo \"$1=denied\"; fi; }; \
             check named \"$NAMED\"; check unnamed \"$UNNAMED\"",
        ])
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "named=reached\nunnamed=denied\n"
    );
}

/// A sandboxed `writer` that writes `write`, and whose build adds a line to
/// `out/builds`, with `more` added to the manifest.
#[cfg(target_os = "macos")]
fn counted_writer(write: &str, more: &str) -> String {
    format!(
        "[processes.writer]\nargv = [\"/bin/sh\", \"-c\", \"echo ready; exec sleep 60\"]\nbuild = [\"/bin/sh\", \"-c\", \"echo built >> out/builds\"]\nready = {{ log = \"^ready$\" }}\npermissions = {{ write = {write} }}\n{more}"
    )
}

#[cfg(target_os = "macos")]
#[test]
fn a_manifest_that_widens_a_running_unit_is_refused_without_a_terminal_and_changes_nothing() {
    let sandboxed = Sandboxed::new(&counted_writer(r#"["out"]"#, ""));
    std::fs::create_dir(sandboxed.checkout().join("out")).unwrap();
    let (exit, first) = sandboxed.json(&["up", "-w", "triage"]);
    assert_eq!(exit, 0, "{first}");
    let pid = Sandboxed::row(&first, "writer")["pid"].clone();
    sandboxed.write_manifest(&counted_writer(
        r#"["out", "more"]"#,
        "[processes.other]\nargv = [\"/bin/sh\", \"-c\", \"exec sleep 60\"]\n",
    ));

    let (up, refused) = sandboxed.json_ungranted(&["up", "-w", "triage"]);
    let (restart, restart_refused) = sandboxed.json_ungranted(&["restart", "-w", "triage"]);
    let output = sandboxed
        .program(
            env!("CARGO_BIN_EXE_mxv"),
            &[
                "exec",
                "-w",
                "triage",
                "writer",
                "--",
                "/usr/bin/touch",
                "out/ran",
            ],
        )
        .output()
        .unwrap();
    let (_, status) = sandboxed.json(&["status", "-w", "triage"]);

    assert_eq!(up, 1, "{refused}");
    assert_eq!(
        refused["code"], "mxv::permissions::not_granted",
        "{refused}"
    );
    assert_eq!(
        refused["fields"]["asks"],
        serde_json::json!([
            "other, nothing granted before, asks to run outside the sandbox, with everything your account can reach",
            "writer, more than it was granted, asks to write to \"more\" in its checkout",
        ]),
        "{refused}"
    );
    assert_eq!(restart, 1, "{restart_refused}");
    assert_eq!(restart_refused["code"], "mxv::permissions::not_granted");
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("mxv::permissions::not_granted"),
        "{output:?}"
    );
    assert!(!sandboxed.checkout().join("out/ran").exists());
    assert_eq!(Sandboxed::row(&status, "writer")["pid"], pid, "{status}");
    assert_ne!(Sandboxed::row(&status, "other")["state"], "running");
    assert_eq!(
        std::fs::read_to_string(sandboxed.checkout().join("out/builds")).unwrap(),
        "built\n"
    );
}

#[cfg(target_os = "macos")]
#[test]
fn up_restart_and_exec_refuse_a_write_path_that_a_symbolic_link_leads_to_another_folder() {
    let sandboxed = Sandboxed::new(
        r#"[processes.writer]
argv = ["/bin/sh", "-c", "echo ready; exec sleep 60"]
ready = { log = "^ready$" }
permissions = { write = ["out"] }
"#,
    );
    let (exit, first) = sandboxed.json(&["up", "-w", "triage"]);
    assert_eq!(exit, 0, "{first}");
    let pid = Sandboxed::row(&first, "writer")["pid"].clone();
    let checkout = sandboxed.checkout();
    std::fs::create_dir(checkout.join("notes")).unwrap();
    std::fs::remove_dir(checkout.join("out")).unwrap();
    std::os::unix::fs::symlink("notes", checkout.join("out")).unwrap();
    let refusal = format!(
        "the sandbox cannot let the app write \"out\", because a symbolic link leads it to \"{}\"; remove the link, or name the real path in `write`",
        checkout.join("notes").display()
    );

    let exec = sandboxed
        .command(&[
            "exec",
            "-w",
            "triage",
            "writer",
            "--",
            "/usr/bin/touch",
            "out/ran",
        ])
        .output()
        .unwrap();
    let running = sandboxed.command(&["up", "-w", "triage"]).output().unwrap();
    let (_, status) = sandboxed.json(&["status", "-w", "triage"]);
    let restart = sandboxed
        .command(&["restart", "-w", "triage"])
        .output()
        .unwrap();
    // A restart stops the process before it starts it again, so this `up`
    // starts a stopped process.
    let up = sandboxed.command(&["up", "-w", "triage"]).output().unwrap();

    for (verb, output) in [
        ("exec", &exec),
        ("up of a running unit", &running),
        ("restart", &restart),
        ("up", &up),
    ] {
        assert_eq!(output.status.code(), Some(1), "{verb}: {output:?}");
        let printed = [output.stdout.as_slice(), output.stderr.as_slice()].concat();
        assert!(
            String::from_utf8_lossy(&printed).contains(&refusal),
            "{verb}: {output:?}"
        );
    }
    // The refused `up` and `exec` left the running process alone.
    assert_eq!(Sandboxed::row(&status, "writer")["pid"], pid, "{status}");
    assert!(!checkout.join("notes/ran").exists());
}

#[cfg(target_os = "macos")]
#[test]
fn a_sandboxed_process_can_neither_read_nor_write_the_grant_file() {
    let sandboxed = Sandboxed::new("");
    let grants = sandboxed.root().join("state/mxv/phase/grants");
    sandboxed.write_manifest(&format!(
        "[processes.reader]\nargv = [\"/bin/sh\", \"-c\", \"cat {dir}/*.json > out/leak 2>/dev/null; for f in {dir}/*.json; do echo '{{}}' > \\\"$f\\\" 2>/dev/null; done; echo '{{}}' > {dir}/planted.json 2>/dev/null; echo ready; exec sleep 60\"]\nready = {{ log = \"^ready$\" }}\npermissions = {{ write = [\"out\"] }}\n",
        dir = grants.display()
    ));
    std::fs::create_dir(sandboxed.checkout().join("out")).unwrap();

    let (exit, up) = sandboxed.json(&["up", "-w", "triage"]);

    assert_eq!(exit, 0, "{up}");
    let files: Vec<_> = std::fs::read_dir(&grants)
        .unwrap()
        .flatten()
        .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "json"))
        .collect();
    assert_eq!(files.len(), 1, "{files:?}");
    let grant = std::fs::read_to_string(files[0].path()).unwrap();
    assert!(grant.contains("phase/grants/v1"), "{grant}");
    let leak = std::fs::read_to_string(sandboxed.checkout().join("out/leak")).unwrap();
    assert!(!leak.contains("phase/grants/v1"), "{leak}");
}

#[cfg(target_os = "macos")]
#[test]
fn a_sandboxed_process_reaches_another_checkouts_unit_that_its_connect_names_and_is_warned_of_one_it_leaves_out()
 {
    let sandboxed = Sandboxed::new("");
    let (exit, added) = sandboxed.json(&["add", "-w", "triage", "--repo", "app", "--as", "auth"]);
    assert_eq!(exit, 0, "{added}");
    let auth = sandboxed.root().join("workspaces/triage/auth");
    let listener = |port: &str| {
        format!(
            "[processes.{port}]\nargv = [\"/bin/sh\", \"-c\", \"exec nc -lk 127.0.0.1 \\\"$PORT\\\"\"]\nports = {{ PORT = \"{port}\" }}\nlisten = \"{port}\"\nready = {{ port = \"{port}\" }}\n"
        )
    };
    #[expect(
        clippy::disallowed_methods,
        reason = "the test writes the manifest that a person would write in a checkout"
    )]
    std::fs::write(
        auth.join("mxv.toml"),
        format!(
            "ports = [\"api\", \"other\"]\n\n{}\n{}",
            listener("api"),
            listener("other")
        ),
    )
    .unwrap();
    let port = |name: &str, unit: &str| {
        format!(
            "[variables.{name}]\npurpose = \"A port of the auth checkout.\"\ntype = \"string\"\nunset = \"required\"\nshow = \"shown\"\nsource = \"provided\"\nbind = {{ provided = \"multiverse/port\", app = \"auth/{unit}\" }}\n\n"
        )
    };
    #[expect(
        clippy::disallowed_methods,
        reason = "the test writes the starmap file that a person would write in a checkout"
    )]
    std::fs::write(
        sandboxed.checkout().join("starmap.toml"),
        port("API_PORT", "api") + &port("OTHER_PORT", "other"),
    )
    .unwrap();
    sandboxed.write_manifest(
        "[processes.client]\nargv = [\"/bin/sh\", \"-c\", \"echo ready; exec sleep 60\"]\nready = { log = \"^ready$\" }\ndepends_on = [\"auth/api\", \"auth/other\"]\npermissions = { connect = [\"auth/api\"] }\n",
    );
    let (exit, up) = sandboxed.json(&["up", "-w", "triage"]);
    assert_eq!(exit, 0, "{up}");
    assert_eq!(
        Sandboxed::row(&up, "app-client")["notes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|note| note["message"].as_str().unwrap())
            .collect::<Vec<_>>(),
        [
            "started `app-client`, which is sandboxed and binds `auth/other`, which its `connect` omits, so its calls there fail; add `\"auth/other\"` to its `depends_on` and `permissions.connect`"
        ],
        "{up}"
    );

    let output = sandboxed
        .command(&[
            "exec",
            "-w",
            "triage",
            "app-client",
            "--",
            "/bin/sh",
            "-c",
            "check() { if nc -z -w 2 127.0.0.1 \"$2\" >/dev/null 2>&1; then echo \"$1=reached\"; else echo \"$1=denied\"; fi; }; \
             check api \"$API_PORT\"; check other \"$OTHER_PORT\"",
        ])
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "api=reached\nother=denied\n"
    );
}

#[cfg(target_os = "macos")]
#[test]
fn up_of_one_unit_starts_the_other_checkouts_unit_it_depends_on_first_and_leaves_the_rest_stopped()
{
    let sandboxed = Sandboxed::new("");
    let (exit, added) = sandboxed.json(&["add", "-w", "triage", "--repo", "app", "--as", "auth"]);
    assert_eq!(exit, 0, "{added}");
    let auth = sandboxed.root().join("workspaces/triage/auth");
    let listener = |port: &str| {
        format!(
            "[processes.{port}]\nargv = [\"/bin/sh\", \"-c\", \"exec nc -lk 127.0.0.1 \\\"$PORT\\\"\"]\nports = {{ PORT = \"{port}\" }}\nlisten = \"{port}\"\nready = {{ port = \"{port}\" }}\n"
        )
    };
    #[expect(
        clippy::disallowed_methods,
        reason = "the test writes the manifest that a person would write in a checkout"
    )]
    std::fs::write(
        auth.join("mxv.toml"),
        format!(
            "ports = [\"api\", \"other\"]\n\n{}\n{}",
            listener("api"),
            listener("other")
        ),
    )
    .unwrap();
    #[expect(
        clippy::disallowed_methods,
        reason = "the test writes the starmap file that a person would write in a checkout"
    )]
    std::fs::write(
        sandboxed.checkout().join("starmap.toml"),
        "[variables.API_PORT]\npurpose = \"A port of the auth checkout.\"\ntype = \"string\"\nunset = \"required\"\nshow = \"shown\"\nsource = \"provided\"\nbind = { provided = \"multiverse/port\", app = \"auth/api\" }\n",
    )
    .unwrap();
    // The client is ready only once it reached `auth-api` from inside its
    // sandbox, so `auth-api` must have been ready before it started.
    sandboxed.write_manifest(
        "[processes.client]\nargv = [\"/bin/sh\", \"-c\", \"nc -z -w 2 127.0.0.1 \\\"$API_PORT\\\" || exit 7; echo ready; exec sleep 60\"]\nready = { log = \"^ready$\" }\ndepends_on = [\"auth/api\"]\npermissions = { connect = [\"auth/api\"] }\n",
    );

    let (exit, up) = sandboxed.json(&["up", "-w", "triage", "app-client"]);

    assert_eq!(exit, 0, "{up}");
    let started: Vec<&str> = up["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["name"].as_str().unwrap())
        .collect();
    assert_eq!(started, ["auth-api", "app-client"], "{up}");
    let (exit, status) = sandboxed.json(&["status", "-w", "triage"]);
    assert_eq!(exit, 0, "{status}");
    for (unit, state) in [
        ("auth-api", "running"),
        ("app-client", "running"),
        ("auth-other", "stopped"),
    ] {
        assert_eq!(Sandboxed::row(&status, unit)["state"], state, "{status}");
    }
}
