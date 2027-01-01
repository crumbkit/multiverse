//! End-to-end tests of `mxv run`. Each test builds a repository in a
//! temporary directory and runs the built `mxv` binary with its own state
//! directory and workspace root there.
//!
//! Most tests put a small script named `mise` on `PATH`, so they run on a
//! machine without mise. The tests whose names say `real_mise` use the
//! installed program, and skip with a line that says so when it is missing.

#![cfg(test)]
#![expect(
    clippy::disallowed_methods,
    reason = "the tests read the files and directories that they and the code under test write"
)]
#![expect(
    clippy::disallowed_macros,
    reason = "the tests print on standard output why they skip, which the test runner shows"
)]

#[path = "support/fake_rustack.rs"]
mod fake_rustack;
#[path = "support/grants.rs"]
mod grants;
#[path = "support/git.rs"]
mod support;

use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::Value;
use snapbox::cmd::Command;
use tempfile::TempDir;

use crate::support::{GIT_ENV, PATH, repository};

/// The longest that a test lets one `mxv` command run.
const MOST_WAIT: Duration = Duration::from_secs(60);

/// A `PATH` that holds no mise on the machines that the tests run on.
const PATH_WITHOUT_MISE: &str = "/usr/bin:/bin";

/// A deadband socket that no daemon listens on, so a test never waits for
/// a place on the machine.
const MISSING_SOCKET: &str = "/nonexistent/deadband.sock";

/// Writes a fixture file.
#[expect(
    clippy::disallowed_methods,
    reason = "the tests write a checkout's files, which the library's store does not hold"
)]
fn write_file(path: impl AsRef<Path>, text: impl AsRef<[u8]>) -> std::io::Result<()> {
    fs::write(path, text)
}

/// A temporary directory with a repository `app`, a workspace root and a
/// state directory, and the `PATH` that each run receives.
struct Setup {
    /// The temporary directory.
    dir: TempDir,
    /// The `PATH` of each run.
    path: String,
}

impl Setup {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        repository(&dir.path().canonicalize().unwrap());
        Self {
            dir,
            path: PATH.to_owned(),
        }
    }

    fn root(&self) -> PathBuf {
        self.dir.path().canonicalize().unwrap()
    }

    /// Puts a fake `rustack` 0.12.2 first on `PATH` for tests that declare
    /// a DynamoDB service.
    fn fake_rustack(&mut self) {
        let bin = self.root().join("bin");
        fake_rustack::install(&bin);
        self.path = format!("{}:{PATH}", bin.display());
    }

    /// Puts a script named `mise` that runs `body` first on `PATH`.
    fn fake_mise(&mut self, body: &str) {
        let bin = self.root().join("bin");
        fs::create_dir_all(&bin).unwrap();
        let script = bin.join("mise");
        write_file(&script, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
        self.path = format!("{}:{PATH}", bin.display());
    }

    fn command(&self, args: &[&str]) -> Command {
        let root = self.root();
        grants::before(&root.join("state/mxv"), args);
        Command::new(env!("CARGO_BIN_EXE_mxv"))
            .args(args)
            .current_dir(&root)
            .env_clear()
            .env("PATH", &self.path)
            .envs(GIT_ENV.iter().copied())
            .env("HOME", &root)
            .env("XDG_CONFIG_HOME", root.join("config"))
            .env("XDG_STATE_HOME", root.join("state"))
            .env("MXV_ROOT", root.join("workspaces"))
            .timeout(MOST_WAIT)
    }

    /// Runs `mxv` and returns its exit code, standard output and error.
    fn run(&self, args: &[&str]) -> (i32, String, String) {
        let output = self.command(args).output().unwrap();
        (
            output.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&output.stdout).into_owned(),
            String::from_utf8_lossy(&output.stderr).into_owned(),
        )
    }

    /// Runs `mxv` as [`Setup::run`] does, in a session of its own, so it has
    /// no controlling terminal whatever terminal the test runs under.
    fn run_in_session(&self, args: &[&str]) -> (i32, String, String) {
        let root = self.root();
        grants::before(&root.join("state/mxv"), args);
        let output = Command::new(SETSID_PROGRAM)
            .args(SETSID_WORDS)
            .args(args)
            .current_dir(&root)
            .env_clear()
            .env("PATH", &self.path)
            .envs(GIT_ENV.iter().copied())
            .env("HOME", &root)
            .env("XDG_CONFIG_HOME", root.join("config"))
            .env("XDG_STATE_HOME", root.join("state"))
            .env("MXV_ROOT", root.join("workspaces"))
            .timeout(MOST_WAIT)
            .output()
            .unwrap();
        (
            output.status.code().unwrap_or(-1),
            String::from_utf8(output.stdout).unwrap(),
            String::from_utf8(output.stderr).unwrap(),
        )
    }

    /// Runs `mxv` with `--json` and returns its exit code and document.
    fn json(&self, args: &[&str]) -> (i32, Value) {
        // `--json` goes first, because each word after a task is the task's.
        let args: Vec<&str> = std::iter::once("--json")
            .chain(args.iter().copied())
            .collect();
        let (exit, stdout, stderr) = self.run(&args);
        let document = serde_json::from_str(&stdout)
            .unwrap_or_else(|error| panic!("{error}: {stdout} {stderr}"));
        (exit, document)
    }

    /// Creates the workspace `name` of the repository `app`, writes
    /// `manifest` as its checkout's `mxv.toml` unless it is `None`, and
    /// returns the checkout's path.
    fn workspace(&self, name: &str, manifest: Option<&str>) -> PathBuf {
        let (exit, document) = self.json(&["new", name, "--repo", "app"]);
        assert_eq!(exit, 0, "{document}");
        let checkout = self.root().join("workspaces").join(name).join("app");
        if let Some(manifest) = manifest {
            write_file(checkout.join("mxv.toml"), manifest).unwrap();
        }
        checkout
    }

    /// Creates the workspace `name` with two checkouts of `app`, `app` and
    /// `second`, and returns their paths.
    fn two_checkouts(&self, name: &str) -> (PathBuf, PathBuf) {
        let (exit, document) = self.json(&[
            "new", name, "--repo", "app", "--repo", "app", "--as", "second",
        ]);
        assert_eq!(exit, 0, "{document}");
        let workspace = self.root().join("workspaces").join(name);
        (workspace.join("app"), workspace.join("second"))
    }
}

/// Stops the units of the workspace `triage` when it drops, for a test whose
/// task starts a service, which outlives the task.
struct Stops<'a>(&'a Setup);

impl Drop for Stops<'_> {
    fn drop(&mut self) {
        let _ = self.0.command(&["down", "-w", "triage"]).output();
    }
}

/// How long a test waits to see that a signal had no further effect. A
/// wrong outcome shows at once, so a short wait is enough.
const SIGNAL_SETTLES: Duration = Duration::from_millis(1000);

/// Returns the text of `path` without its trailing line break.
fn read(path: &Path) -> String {
    fs::read_to_string(path)
        .unwrap_or_else(|error| panic!("{}: {error}", path.display()))
        .trim_end()
        .to_owned()
}

/// Returns a task section named `name` whose `sh -c` runs `script`.
fn task(name: &str, script: &str) -> String {
    format!("[tasks.{name}]\nargv = [\"sh\", \"-c\", {script:?}, \"task\"]\n")
}

/// A fake mise that lists the tasks `test` and `lint:fix`, with fields that
/// mxv does not read, and records each run in the file `ran`.
const LISTS_TWO: &str = r#"
if [ "$1" = tasks ]; then
  printf '[{"name":"lint:fix","run":[1],"aliases":{}},{"name":"test","depends":null}]'
  exit 0
fi
printf '%s\n' "$* JOBS=$MISE_JOBS PORT=$MXV_PORT_WEB" > ran
"#;

#[test]
fn run_passes_a_declared_tasks_exit_code_through() {
    let setup = Setup::new();
    setup.workspace("triage", Some(&task("check", "exit 7")));
    let (exit, _, _) = setup.run(&["run", "-w", "triage", "check"]);
    assert_eq!(exit, 7);
}

#[test]
fn a_task_that_a_signal_ends_exits_with_128_plus_the_signal() {
    let setup = Setup::new();
    setup.workspace("triage", Some(&task("check", "kill -9 $$")));
    let (exit, _, _) = setup.run(&["run", "-w", "triage", "check"]);
    assert_eq!(exit, 137);
}

#[test]
fn run_adds_the_words_after_the_name_to_the_tasks_argv_and_keeps_their_flags() {
    let setup = Setup::new();
    let checkout = setup.workspace("triage", Some(&task("check", "echo \"$@\" > seen")));
    let (exit, _, stderr) = setup.run(&["run", "-w", "triage", "check", "--one", "two"]);
    assert_eq!(exit, 0, "{stderr}");
    assert_eq!(read(&checkout.join("seen")), "--one two");
}

#[test]
fn a_declared_task_runs_in_its_dir_with_the_workspaces_port_variables() {
    let setup = Setup::new();
    let manifest = format!(
        "ports = [\"web-ui\"]\n\n{}dir = \"sub\"\n",
        task("check", "echo $MXV_PORT_WEB_UI > seen")
    );
    let checkout = setup.workspace("triage", Some(&manifest));
    fs::create_dir(checkout.join("sub")).unwrap();
    let (exit, _, stderr) = setup.run(&["run", "-w", "triage", "check"]);
    assert_eq!(exit, 0, "{stderr}");
    let port: u16 = read(&checkout.join("sub/seen")).parse().unwrap();
    assert!(port > 0);
}

#[test]
fn a_declared_task_receives_the_variables_of_the_services_it_needs() {
    let mut setup = Setup::new();
    setup.fake_rustack();
    let manifest = format!(
        "[service.queues]\nkind = \"dynamodb\"\ntables.jobs = {{ hash = \"pk:S\" }}\nenv = {{ JOBS_QUEUE = \"set\" }}\n\n{}needs = [\"queues\"]\n\n{}",
        task("needs-it", "echo $JOBS_QUEUE > seen"),
        task("needs-nothing", "echo \"[$JOBS_QUEUE]\" > none"),
    );
    let checkout = setup.workspace("triage", Some(&manifest));
    let _stops = Stops(&setup);
    let (exit, _, stderr) = setup.run(&["run", "-w", "triage", "needs-it"]);
    assert_eq!(exit, 0, "{stderr}");
    assert_eq!(read(&checkout.join("seen")), "set");
    let (exit, _, stderr) = setup.run(&["run", "-w", "triage", "needs-nothing"]);
    assert_eq!(exit, 0, "{stderr}");
    assert_eq!(read(&checkout.join("none")), "[]");
}

#[test]
fn run_of_a_program_that_does_not_exist_fails_as_unstartable() {
    let setup = Setup::new();
    let manifest = "[tasks.check]\nargv = [\"no-such-program-here\"]\n";
    setup.workspace("triage", Some(manifest));
    let (exit, document) = setup.json(&["run", "-w", "triage", "check"]);
    assert_ne!(exit, 0);
    assert_eq!(
        document["code"], "mxv::cli::usage",
        "--json is refused first"
    );
    let (exit, stdout, stderr) = setup.run(&["run", "-w", "triage", "check"]);
    assert_ne!(exit, 0);
    assert!(
        format!("{stdout}{stderr}").contains("mxv::exec::unstartable"),
        "{stdout}{stderr}"
    );
}

#[test]
fn up_never_starts_a_task() {
    let setup = Setup::new();
    let manifest = format!(
        "[processes.api]\nargv = [\"sleep\", \"60\"]\n\n{}",
        task("only-a-task", "touch ran")
    );
    let checkout = setup.workspace("triage", Some(&manifest));
    let (exit, document) = setup.json(&["up", "-w", "triage"]);
    assert_eq!(exit, 0, "{document}");
    let (_, status) = setup.json(&["status", "-w", "triage"]);
    assert!(!status.to_string().contains("mxv-task"), "{status}");
    assert!(!status.to_string().contains("only-a-task"), "{status}");
    assert!(!checkout.join("ran").exists());
    let (exit, _) = setup.json(&["down", "-w", "triage"]);
    assert_eq!(exit, 0);
}

#[test]
fn run_with_no_name_lists_declared_and_mise_tasks() {
    let mut setup = Setup::new();
    setup.fake_mise(LISTS_TWO);
    setup.workspace("triage", Some(&task("build", "true")));
    let (exit, document) = setup.json(&["run", "-w", "triage"]);
    assert_eq!(exit, 0, "{document}");
    let text = document.to_string();
    for name in [
        "\"build\"",
        "\"lint:fix\"",
        "\"test\"",
        "\"mise\"",
        "mxv.toml",
    ] {
        assert!(text.contains(name), "{name} is missing from {text}");
    }
}

#[test]
fn an_unknown_task_fails_with_task_unknown_and_lists_the_names() {
    let mut setup = Setup::new();
    setup.fake_mise(LISTS_TWO);
    setup.workspace("triage", Some(&task("build", "true")));
    let (exit, document) = setup.json(&["run", "-w", "triage", "nothing"]);
    assert_ne!(exit, 0);
    assert_eq!(document["code"], "mxv::task::unknown");
    let text = document.to_string();
    assert!(
        text.contains("build") && text.contains("lint:fix"),
        "{text}"
    );
}

#[test]
fn a_mise_task_runs_with_no_manifest_and_gets_one_job_and_its_arguments() {
    let mut setup = Setup::new();
    setup.fake_mise(LISTS_TWO);
    let checkout = setup.workspace("triage", None);
    let (exit, _, stderr) = setup.run(&["run", "-w", "triage", "lint:fix", "--all"]);
    assert_eq!(exit, 0, "{stderr}");
    assert_eq!(
        read(&checkout.join("ran")),
        "run lint:fix --all JOBS=1 PORT="
    );
}

#[test]
fn a_declared_task_wins_a_clash_with_a_mise_task_and_says_so() {
    let mut setup = Setup::new();
    setup.fake_mise(LISTS_TWO);
    let checkout = setup.workspace("triage", Some(&task("test", "touch declared")));
    let (exit, _, stderr) = setup.run(&["run", "-w", "triage", "test"]);
    assert_eq!(exit, 0, "{stderr}");
    assert!(checkout.join("declared").exists());
    assert!(!checkout.join("ran").exists());
    assert!(
        stderr.contains("mxv.toml") && stderr.contains("mise"),
        "{stderr}"
    );
}

#[test]
fn when_mise_refuses_a_declared_task_still_runs_and_a_mise_name_is_unknown() {
    let mut setup = Setup::new();
    setup.fake_mise("echo 'config is not trusted, says mise' >&2\nexit 3");
    let checkout = setup.workspace("triage", Some(&task("build", "touch built")));
    let (exit, _, stderr) = setup.run(&["run", "-w", "triage", "build"]);
    assert_eq!(exit, 0, "{stderr}");
    assert!(checkout.join("built").exists());
    assert!(
        stderr.contains("config is not trusted, says mise"),
        "{stderr}"
    );

    let (exit, stdout, stderr) = setup.run(&["run", "-w", "triage", "lint"]);
    assert_ne!(exit, 0);
    assert!(
        format!("{stdout}{stderr}").contains("mxv::task::unknown"),
        "{stdout}{stderr}"
    );
    assert!(
        stderr.contains("config is not trusted, says mise"),
        "{stderr}"
    );
}

#[test]
fn a_machine_without_mise_still_runs_declared_tasks_and_says_nothing_about_mise() {
    let mut setup = Setup::new();
    setup.path = PATH_WITHOUT_MISE.to_owned();
    let (exit, document) = setup.json(&["new", "triage", "--repo", "app"]);
    assert_eq!(exit, 0, "{document}");
    let checkout = setup.root().join("workspaces/triage/app");
    write_file(checkout.join("mxv.toml"), task("build", "touch built")).unwrap();
    let (exit, _, stderr) = setup.run(&["run", "-w", "triage", "build"]);
    assert_eq!(exit, 0, "{stderr}");
    assert!(checkout.join("built").exists());
    assert!(!stderr.contains("mise"), "{stderr}");
}

#[test]
fn a_name_in_several_checkouts_is_refused_and_repo_chooses() {
    let setup = Setup::new();
    let (first, second) = setup.two_checkouts("multi");
    write_file(first.join("mxv.toml"), task("check", "touch first")).unwrap();
    write_file(second.join("mxv.toml"), task("check", "touch second")).unwrap();

    let (exit, document) = setup.json(&["run", "-w", "multi", "check"]);
    assert_ne!(exit, 0);
    assert_eq!(document["code"], "mxv::task::ambiguous");
    let text = document.to_string();
    assert!(text.contains("app") && text.contains("second"), "{text}");
    assert_eq!(
        document["recovery"]["call"], "mxv run --workspace multi --repo app check",
        "{document}"
    );
    let call = document["alternatives"][0]["call"].as_str().unwrap();
    assert_eq!(call, "mxv run --workspace multi --repo second check");
    assert!(!first.join("first").exists());

    let words: Vec<&str> = call.split(' ').skip(1).collect();
    let (exit, _, stderr) = setup.run(&words);
    assert_eq!(exit, 0, "{stderr}");
    assert!(second.join("second").exists());
    assert!(!first.join("first").exists());
}

#[test]
fn repo_that_names_no_checkout_fails_with_checkout_not_found() {
    let setup = Setup::new();
    setup.two_checkouts("multi");
    let (exit, document) = setup.json(&["run", "-w", "multi", "--repo", "other", "check"]);
    assert_ne!(exit, 0);
    assert_eq!(document["code"], "mxv::checkout::not_found");
}

#[test]
fn json_is_refused_for_a_task_because_the_task_owns_the_output() {
    let setup = Setup::new();
    let checkout = setup.workspace("triage", Some(&task("check", "touch ran")));
    let (exit, document) = setup.json(&["run", "-w", "triage"]);
    assert_eq!(exit, 0, "{document}");
    let (exit, stdout, _) = setup.run(&["--json", "run", "-w", "triage", "check"]);
    assert_ne!(exit, 0, "{stdout}");
    assert!(stdout.contains("--json is not available"), "{stdout}");
    assert!(!checkout.join("ran").exists());
}

#[test]
fn sigint_to_mxv_alone_stops_a_task_without_a_terminal_and_mxv_ends_with_its_status() {
    // mxv runs in a session of its own with no terminal, so the task runs in
    // a process group of its own, which no signal to mxv's group reaches,
    // and mxv cancels it on SIGINT. A task with a terminal shares mxv's
    // group, the terminal signals it, and mxv leaves the cancel flag alone,
    // which the signals module's tests cover.
    let setup = Setup::new();
    let checkout = setup.workspace("triage", Some(&task("check", &waits_for_finish(""))));
    let mut started = Started::in_session(&setup, checkout, &["run", "-w", "triage", "check"]);

    started.signal("-INT");
    let status = started.ended();

    assert_eq!(status.code(), Some(128 + SIGTERM), "{status:?}");
    assert!(!started.script_runs(), "the task outlived mxv");
}

/// How long phase waits after it sends a cancelled task `TERM` before it
/// sends `KILL`, which is phase's default kill wait.
const KILL_WAIT: Duration = Duration::from_secs(5);

/// The number of `SIGTERM`.
const SIGTERM: i32 = 15;

/// The program that starts mxv in a session of its own. Perl's `setsid`
/// is on every machine that the tests run on, and macOS has no `setsid`
/// program.
const SETSID_PROGRAM: &str = "/usr/bin/perl";

/// The words after [`SETSID_PROGRAM`] that start mxv with the words that
/// follow.
const SETSID_WORDS: &[&str] = &[
    "-MPOSIX",
    "-e",
    "POSIX::setsid() or die qq(setsid: $!); exec { $ARGV[0] } @ARGV or die qq(exec: $!)",
    env!("CARGO_BIN_EXE_mxv"),
];

/// Returns the manifest of [`task`] whose task asks deadband nothing, so mxv
/// writes no line about the missing daemon.
fn ungated(name: &str, script: &str) -> String {
    format!("{}gate = false\n", task(name, script))
}

/// The number of `SIGKILL`.
const SIGKILL: i32 = 9;

/// A command of mxv that a test started as a child, so that it can signal
/// it, with the checkout that its task or command runs in.
struct Started {
    /// mxv's process.
    #[expect(
        clippy::disallowed_types,
        reason = "the test holds mxv as a child so that it can signal it"
    )]
    child: std::process::Child,
    /// The checkout, where the script writes `pid` and `started` and waits
    /// for `finish`.
    checkout: PathBuf,
    /// When the test started mxv.
    begun: Instant,
}

impl Started {
    /// Starts `mxv` with `args` in `setup`'s directory, with no terminal,
    /// and waits until the script in `checkout` has written `started`.
    fn new(setup: &Setup, checkout: PathBuf, args: &[&str]) -> Self {
        let started = Self::spawn(setup, checkout, args, Path::new(MISSING_SOCKET));
        started.wait_for("the script never started", || {
            started.checkout.join("started").exists()
        });
        started
    }

    /// Starts `mxv` as [`Started::new`] does, in a session of its own, so
    /// it leads its own process group and has no controlling terminal
    /// whatever terminal the test runs under, and waits until the script
    /// has written `started`.
    fn in_session(setup: &Setup, checkout: PathBuf, args: &[&str]) -> Self {
        let mut words = SETSID_WORDS.to_vec();
        words.extend_from_slice(args);
        let started = Self::spawn_program(
            setup,
            checkout,
            Path::new(SETSID_PROGRAM),
            &words,
            args,
            Path::new(MISSING_SOCKET),
        );
        started.wait_for("the script never started", || {
            started.checkout.join("started").exists()
        });
        started
    }

    /// Starts `mxv` as [`Started::new`] does, with the deadband daemon at
    /// `socket`, and does not wait for the script.
    fn spawn(setup: &Setup, checkout: PathBuf, args: &[&str], socket: &Path) -> Self {
        let mxv = Path::new(env!("CARGO_BIN_EXE_mxv"));
        Self::spawn_program(setup, checkout, mxv, args, args, socket)
    }

    /// Starts `program` with `words`, which runs mxv with `args`, as
    /// [`Started::spawn`] does.
    #[expect(
        clippy::disallowed_methods,
        reason = "the test starts mxv as a child so that it can signal it"
    )]
    fn spawn_program(
        setup: &Setup,
        checkout: PathBuf,
        program: &Path,
        words: &[&str],
        args: &[&str],
        socket: &Path,
    ) -> Self {
        let root = setup.root();
        grants::before(&root.join("state/mxv"), args);
        let child = std::process::Command::new(program)
            .args(words)
            .current_dir(&root)
            .env_clear()
            .env("PATH", PATH)
            .envs(GIT_ENV.iter().copied())
            .env("HOME", &root)
            .env("XDG_CONFIG_HOME", root.join("config"))
            .env("XDG_STATE_HOME", root.join("state"))
            .env("MXV_ROOT", root.join("workspaces"))
            .env("DEADBAND_SOCKET", socket)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        Self {
            child,
            checkout,
            begun: Instant::now(),
        }
    }

    /// Waits until `ready` holds, and fails with `what` after [`MOST_WAIT`].
    fn wait_for(&self, what: &str, ready: impl Fn() -> bool) {
        while !ready() {
            assert!(self.begun.elapsed() < MOST_WAIT, "{what}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Sends `signal`, such as `-INT`, to every process of mxv's process
    /// group, which mxv leads when [`Started::in_session`] started it.
    #[expect(
        clippy::disallowed_methods,
        reason = "the test runs kill to signal mxv's process group"
    )]
    fn signal_group(&self, signal: &str) {
        let group = format!("-{}", self.child.id());
        let killed = std::process::Command::new("kill")
            .args([signal, "--", &group])
            .status()
            .unwrap();
        assert!(killed.success());
    }

    /// Sends `signal`, such as `-TERM`, to mxv alone.
    #[expect(
        clippy::disallowed_methods,
        reason = "the test runs kill to signal mxv"
    )]
    fn signal(&self, signal: &str) {
        let killed = std::process::Command::new("kill")
            .args([signal, &self.child.id().to_string()])
            .status()
            .unwrap();
        assert!(killed.success());
    }

    /// Waits for mxv to end and returns how it ended.
    fn ended(&mut self) -> std::process::ExitStatus {
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                return status;
            }
            assert!(self.begun.elapsed() < MOST_WAIT, "mxv never ended");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Reports whether the script's process still runs.
    #[expect(
        clippy::disallowed_methods,
        reason = "the test runs kill -0 to see whether the script still runs"
    )]
    fn script_runs(&self) -> bool {
        let pid = read(&self.checkout.join("pid"));
        std::process::Command::new("kill")
            .args(["-0", &pid])
            .stderr(std::process::Stdio::null())
            .status()
            .unwrap()
            .success()
    }
}

impl Drop for Started {
    /// Lets a script that still runs end, and ends mxv, so a failed test
    /// leaves nothing running.
    fn drop(&mut self) {
        drop(write_file(self.checkout.join("finish"), ""));
        drop(self.child.kill());
        drop(self.child.wait());
    }
}

/// A script that writes its process id to `pid` and `started`, then waits
/// for `finish`. `trap` goes before `started`, so the trap is in place once
/// the test sees the file.
fn waits_for_finish(trap: &str) -> String {
    format!(
        "echo $$ > pid; {trap} touch started; \
         while [ ! -e finish ]; do sleep 0.05; done; exit 3"
    )
}

/// Returns the usage log's lines whose command starts with `command`.
fn usage_lines(setup: &Setup, command: &str) -> Vec<Value> {
    let log = fs::read_to_string(setup.root().join("state/mxv/usage.jsonl")).unwrap_or_default();
    log.lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .filter(|line| {
            line["command"]
                .as_str()
                .is_some_and(|text| text.starts_with(command))
        })
        .collect()
}

#[test]
fn sigterm_to_mxv_alone_ends_the_task_before_mxv_ends() {
    use std::os::unix::process::ExitStatusExt as _;

    let setup = Setup::new();
    let checkout = setup.workspace(
        "triage",
        Some(&task(
            "check",
            &waits_for_finish("trap 'touch terminated; exit 0' TERM;"),
        )),
    );
    let mut started = Started::new(&setup, checkout.clone(), &["run", "-w", "triage", "check"]);

    started.signal("-TERM");
    let status = started.ended();

    assert!(
        checkout.join("terminated").exists(),
        "the task never received SIGTERM"
    );
    assert!(!started.script_runs(), "the task outlived mxv");
    assert_eq!(status.signal(), Some(SIGTERM), "{status:?}");
}

#[test]
fn a_task_that_ignores_sigterm_is_killed_after_the_kill_wait() {
    use std::os::unix::process::ExitStatusExt as _;

    let setup = Setup::new();
    let checkout = setup.workspace(
        "triage",
        Some(&task("check", &waits_for_finish("trap '' TERM;"))),
    );
    let mut started = Started::new(&setup, checkout, &["run", "-w", "triage", "check"]);

    let sent = Instant::now();
    started.signal("-TERM");
    let status = started.ended();
    let waited = sent.elapsed();

    assert!(!started.script_runs(), "the task outlived mxv");
    assert_eq!(status.signal(), Some(SIGTERM), "{status:?}");
    // phase sends KILL only once the kill wait has passed since its TERM.
    assert!(
        waited >= KILL_WAIT.saturating_sub(Duration::from_secs(1)),
        "mxv ended after {waited:?}, before the kill wait"
    );
    assert!(
        waited < KILL_WAIT * 4,
        "mxv ended after {waited:?}, long after the kill wait"
    );
}

/// Takes phase's lifecycle lock of the workspace `name`, which has not run,
/// as an `mxv up` would, and returns the file that holds it. The lock is
/// released when the file drops.
fn hold_phase_lock(setup: &Setup, name: &str) -> fs::File {
    let state = setup.root().join("state/mxv");
    let record: Value =
        serde_json::from_str(&read(&state.join(format!("workspaces/{name}.json")))).unwrap();
    let id = record["id"].as_str().unwrap();
    let runs = state.join("phase/runs");
    fs::create_dir_all(&runs).unwrap();
    #[expect(
        clippy::disallowed_methods,
        reason = "the test fixture opens the lock file that phase takes for the workspace"
    )]
    let file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(runs.join(format!("{id}.lock")))
        .unwrap();
    #[expect(
        clippy::disallowed_methods,
        reason = "the test fixture holds phase's lock as an mxv up would"
    )]
    file.lock().unwrap();
    file
}

/// Grants the first job that asks at `socket`, in a thread. The receiver
/// gets one message once the place is granted, and the thread returns what
/// mxv reported when the place ended, or `None` when mxv closed the
/// connection without a report.
fn daemon_that_grants_one_place(
    socket: &Path,
) -> (
    std::sync::mpsc::Receiver<()>,
    std::thread::JoinHandle<Option<deadband::protocol::Request>>,
) {
    use deadband::protocol::{Reply, Request, read_line, write_line};
    let listener = std::os::unix::net::UnixListener::bind(socket).unwrap();
    let (granted, grants) = std::sync::mpsc::channel();
    let daemon = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut reader = std::io::BufReader::new(stream.try_clone().unwrap());
        let asked: Request = read_line(&mut reader).unwrap().unwrap();
        assert!(matches!(asked, Request::Ask(_)), "{asked:?}");
        let threads = deadband::admit::Threads::new(2);
        write_line(&mut stream, &Reply::Granted { threads }).unwrap();
        granted.send(()).unwrap();
        read_line(&mut reader).unwrap()
    });
    (grants, daemon)
}

#[test]
fn sigterm_while_a_task_waits_for_phases_lock_ends_mxv_and_starts_no_task() {
    use std::os::unix::process::ExitStatusExt as _;

    let setup = Setup::new();
    let checkout = setup.workspace("triage", Some(&task("check", "touch started")));
    let socket = setup.root().join("d.sock");
    let (grants, daemon) = daemon_that_grants_one_place(&socket);
    let held = hold_phase_lock(&setup, "triage");
    let args = ["run", "-w", "triage", "check"];
    let mut started = Started::spawn(&setup, checkout.clone(), &args, &socket);
    grants.recv_timeout(MOST_WAIT).unwrap();
    // mxv reaches phase's lock within milliseconds of the grant.
    std::thread::sleep(SIGNAL_SETTLES);

    started.signal("-TERM");
    let status = started.ended();

    drop(held);
    assert_eq!(status.signal(), Some(SIGTERM), "{status:?}");
    assert!(!checkout.join("started").exists(), "the task started");
    // A report shows that mxv ended the place itself, so the signal came
    // after the grant.
    assert_eq!(
        daemon.join().unwrap(),
        Some(deadband::protocol::Request::Done {
            exit_code: None,
            signal: None,
            usage: None,
        })
    );
}

#[test]
fn sigkill_of_mxv_leaves_the_task_running() {
    use std::os::unix::process::ExitStatusExt as _;

    let setup = Setup::new();
    let checkout = setup.workspace("triage", Some(&task("check", &waits_for_finish(""))));
    let mut started = Started::new(&setup, checkout.clone(), &["run", "-w", "triage", "check"]);

    started.signal("-KILL");
    let status = started.ended();
    std::thread::sleep(SIGNAL_SETTLES);

    assert_eq!(status.signal(), Some(SIGKILL), "{status:?}");
    assert!(started.script_runs(), "the task ended with mxv");
    write_file(checkout.join("finish"), "").unwrap();
    started.wait_for("the task never ended", || !started.script_runs());
}

#[test]
fn sigterm_to_mxv_exec_with_no_unit_ends_the_command_then_mxv_and_writes_an_interrupted_usage_line()
{
    use std::os::unix::process::ExitStatusExt as _;

    let setup = Setup::new();
    let checkout = setup.workspace("triage", None);
    let script = waits_for_finish("");
    let mut started = Started::new(
        &setup,
        checkout,
        &["exec", "-w", "triage", "--", "sh", "-c", &script],
    );

    started.signal("-TERM");
    let status = started.ended();

    assert_eq!(status.signal(), Some(SIGTERM), "{status:?}");
    assert!(
        !started.script_runs(),
        "the command of mxv exec outlived mxv"
    );
    let lines = usage_lines(&setup, "exec");
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(lines[0]["interrupted"], true, "{lines:?}");
}

#[test]
fn sigterm_to_mxv_ends_the_task_and_every_process_it_started() {
    use std::os::unix::process::ExitStatusExt as _;

    // mxv runs in a session of its own, so it has no controlling terminal
    // even under a person's shell, as in CI.
    let setup = Setup::new();
    let script = format!("sleep 60 & echo $! > child; {}", waits_for_finish(""));
    let checkout = setup.workspace("triage", Some(&task("check", &script)));
    let mut started =
        Started::in_session(&setup, checkout.clone(), &["run", "-w", "triage", "check"]);
    let child = read(&checkout.join("child"));

    started.signal("-TERM");
    let status = started.ended();

    assert_eq!(status.signal(), Some(SIGTERM), "{status:?}");
    assert!(!started.script_runs(), "the task outlived mxv");
    // A process that just died can stay a zombie until launchd reaps it,
    // and `kill -0` still finds a zombie.
    let gone = Instant::now() + Duration::from_secs(5);
    while process_runs(&child) && Instant::now() < gone {
        std::thread::sleep(Duration::from_millis(20));
    }
    let outlived = process_runs(&child);
    if outlived {
        kill_process(&child);
    }
    assert!(!outlived, "the task's background process outlived mxv");
}

#[test]
fn mxv_says_on_standard_error_that_it_stopped_what_a_command_or_a_task_left_running() {
    let setup = Setup::new();
    let script = "sleep 60 & echo $!; exit 3";
    setup.workspace("triage", Some(&ungated("check", script)));
    for (what, args) in [
        (
            "command",
            &[
                "exec",
                "--no-gate",
                "-w",
                "triage",
                "--",
                "sh",
                "-c",
                script,
            ][..],
        ),
        ("task", &["run", "-w", "triage", "check"]),
    ] {
        let (exit, stdout, stderr) = setup.run_in_session(args);

        assert_eq!(exit, 3, "{what}: {stderr}");
        assert!(
            stdout.trim_end().parse::<u32>().is_ok(),
            "{what}: standard output holds more than the script's: {stdout}"
        );
        assert_eq!(
            stderr,
            format!(
                "mxv stopped processes that the {what} left running. A process that must keep running belongs in mxv.toml.\n"
            )
        );
    }
}

#[test]
fn a_command_or_a_task_that_leaves_nothing_running_gets_no_line_of_mxv() {
    let setup = Setup::new();
    let script = "sleep 0 & wait; echo done";
    setup.workspace("triage", Some(&ungated("check", script)));
    for args in [
        &[
            "exec",
            "--no-gate",
            "-w",
            "triage",
            "--",
            "sh",
            "-c",
            script,
        ][..],
        &["run", "-w", "triage", "check"],
    ] {
        assert_eq!(
            setup.run_in_session(args),
            (0, "done\n".to_owned(), String::new()),
            "{args:?}"
        );
    }
}

#[test]
fn sigint_to_the_process_group_of_mxv_without_a_terminal_ends_the_task_and_mxv() {
    let setup = Setup::new();
    let checkout = setup.workspace("triage", Some(&task("check", &waits_for_finish(""))));
    let mut started = Started::in_session(&setup, checkout, &["run", "-w", "triage", "check"]);

    started.signal_group("-INT");
    let status = started.ended();

    assert!(!started.script_runs(), "the task outlived mxv");
    assert!(
        started.begun.elapsed() < Duration::from_secs(30),
        "mxv took {:?} to end, {status:?}",
        started.begun.elapsed()
    );
}

/// Sends `SIGKILL` to the process `pid`, so a failed test leaves nothing
/// running.
#[expect(
    clippy::disallowed_methods,
    reason = "the test runs kill to end a process that a failed test left"
)]
fn kill_process(pid: &str) {
    drop(
        std::process::Command::new("kill")
            .args(["-KILL", pid])
            .status(),
    );
}

/// Reports whether the process `pid` runs.
#[expect(
    clippy::disallowed_methods,
    reason = "the test runs kill -0 to see whether a process still runs"
)]
fn process_runs(pid: &str) -> bool {
    std::process::Command::new("kill")
        .args(["-0", pid])
        .stderr(std::process::Stdio::null())
        .status()
        .unwrap()
        .success()
}

#[test]
fn mxv_exec_ends_with_the_commands_code_or_128_plus_its_signal() {
    let setup = Setup::new();
    setup.workspace("triage", None);

    let (code, _, code_err) = setup.run(&["exec", "-w", "triage", "--", "sh", "-c", "exit 7"]);
    let (signal, _, signal_err) =
        setup.run(&["exec", "-w", "triage", "--", "sh", "-c", "kill -TERM $$"]);

    assert_eq!(code, 7, "{code_err}");
    assert_eq!(signal, 128 + SIGTERM, "{signal_err}");
}

#[test]
fn a_run_that_finishes_writes_one_usage_line_without_interrupted() {
    let setup = Setup::new();
    setup.workspace("triage", Some(&task("check", "exit 0")));

    let (exit, _, stderr) = setup.run(&["run", "-w", "triage", "check"]);

    assert_eq!(exit, 0, "{stderr}");
    let lines = usage_lines(&setup, "run");
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(lines[0].get("interrupted"), None, "{lines:?}");
    assert_eq!(lines[0]["exit"], 0, "{lines:?}");
}

/// One Ctrl-C typed at a terminal. `script` gives the shell a new pty and
/// copies this test's bytes to it, so the terminal itself turns the byte
/// 0x03 into `SIGINT` for the foreground process group, which holds mxv and
/// the task.
///
/// This misses Linux, whose `script` takes other arguments. A pty opened
/// by the test would replace `script`, and would run on both systems.
#[cfg(target_os = "macos")]
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test starts `script` as a child so that it can type Ctrl-C into its pty"
)]
fn one_ctrl_c_at_a_terminal_reaches_the_task_once_and_nothing_follows_it() {
    use std::io::Write as _;

    let setup = Setup::new();
    let checkout = setup.workspace(
        "triage",
        Some(&task(
            "check",
            "trap 'echo INT >> signals' INT; trap 'echo TERM >> signals' TERM; \
             touch started; while [ ! -e finish ]; do sleep 0.05; done; \
             echo done >> signals; exit 7",
        )),
    );
    let root = setup.root();
    let exit_file = root.join("exit");
    // The shell survives the Ctrl-C through its own trap, so it can record
    // mxv's exit code. A trapped signal resets to its default in mxv.
    let shell = format!(
        "trap : INT; {} run -w triage check; echo $? > {}",
        env!("CARGO_BIN_EXE_mxv"),
        exit_file.display()
    );
    let mut script = std::process::Command::new("/usr/bin/script")
        .args(["-q", "/dev/null", "/bin/sh", "-c", &shell])
        .current_dir(&root)
        .env_clear()
        .env("PATH", PATH)
        .envs(GIT_ENV.iter().copied())
        .env("HOME", &root)
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_STATE_HOME", root.join("state"))
        .env("MXV_ROOT", root.join("workspaces"))
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let begun = Instant::now();
    let wait_for = |what: &str, ready: &dyn Fn() -> bool| {
        while !ready() {
            assert!(begun.elapsed() < MOST_WAIT, "{what}");
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    let signals = checkout.join("signals");
    wait_for("the task never started", &|| {
        checkout.join("started").exists()
    });
    let mut typed = script.stdin.take().unwrap();
    typed.write_all(&[0x03]).unwrap();
    typed.flush().unwrap();
    wait_for("the task never saw the Ctrl-C", &|| signals.exists());

    // A cancel makes phase send TERM at once, and KILL after its stop wait,
    // so TERM is the first thing that this wait would show.
    std::thread::sleep(SIGNAL_SETTLES);
    assert_eq!(read(&signals), "INT");
    write_file(checkout.join("finish"), "").unwrap();
    wait_for("mxv never ended", &|| {
        fs::read_to_string(&exit_file).is_ok_and(|text| text.ends_with('\n'))
    });
    drop(typed);
    let _ = script.wait();

    assert_eq!(read(&signals), "INT\ndone");
    assert_eq!(read(&exit_file), "7");
}

/// A task of the checkout `app` and a task of the workspace manifest, in a
/// workspace whose checkouts `app` and `second` declare the ports `web` and
/// `api`.
fn ports_of_two_checkouts(setup: &Setup) -> (PathBuf, PathBuf) {
    let (first, second) = setup.two_checkouts("multi");
    write_file(
        first.join("mxv.toml"),
        format!(
            "ports = [\"web\"]\n\n{}",
            task("own", "echo \"$MXV_PORT_WEB $MXV_PORT_SECOND_API\" > seen")
        ),
    )
    .unwrap();
    write_file(second.join("mxv.toml"), "ports = [\"api\"]\n").unwrap();
    (first, second)
}

#[test]
fn a_task_receives_its_own_checkouts_ports_unprefixed_and_the_others_with_their_prefix() {
    let setup = Setup::new();
    let (first, _) = ports_of_two_checkouts(&setup);

    let (exit, _, stderr) = setup.run(&["run", "-w", "multi", "own"]);
    assert_eq!(exit, 0, "{stderr}");

    let seen = read(&first.join("seen"));
    let numbers: Vec<u16> = seen
        .split_whitespace()
        .map(|word| word.parse().unwrap())
        .collect();
    assert_eq!(numbers.len(), 2, "{seen}");
}

#[test]
fn a_task_of_the_workspace_manifest_receives_each_checkouts_ports_with_its_prefix() {
    let setup = Setup::new();
    ports_of_two_checkouts(&setup);
    let workspace = setup.root().join("workspaces/multi");
    write_file(
        workspace.join("mxv.toml"),
        task(
            "all",
            "echo \"${MXV_PORT_WEB:-none} $MXV_PORT_APP_WEB $MXV_PORT_SECOND_API\" > seen",
        ),
    )
    .unwrap();

    let (exit, _, stderr) = setup.run(&["run", "-w", "multi", "all"]);
    assert_eq!(exit, 0, "{stderr}");

    let seen = read(&workspace.join("seen"));
    let words: Vec<&str> = seen.split_whitespace().collect();
    assert_eq!(words.len(), 3, "{seen}");
    assert_eq!(words[0], "none", "{seen}");
    assert!(words[1].parse::<u16>().is_ok(), "{seen}");
    assert!(words[2].parse::<u16>().is_ok(), "{seen}");
}

#[test]
fn a_task_of_the_workspace_manifest_that_hides_a_checkouts_task_prints_a_note() {
    let setup = Setup::new();
    let (first, _) = setup.two_checkouts("multi");
    write_file(first.join("mxv.toml"), task("check", "touch checkout")).unwrap();
    let workspace = setup.root().join("workspaces/multi");
    write_file(workspace.join("mxv.toml"), task("check", "touch shared")).unwrap();

    let (exit, _, stderr) = setup.run(&["run", "-w", "multi", "check"]);

    assert_eq!(exit, 0, "{stderr}");
    assert!(workspace.join("shared").exists());
    assert!(!first.join("checkout").exists());
    assert!(stderr.contains("workspace manifest"), "{stderr}");
    assert!(stderr.contains("--repo"), "{stderr}");
}

#[test]
fn an_unknown_task_says_so_when_mise_could_not_be_asked() {
    let mut setup = Setup::new();
    setup.path = PATH_WITHOUT_MISE.to_owned();
    let (exit, document) = setup.json(&["new", "triage", "--repo", "app"]);
    assert_eq!(exit, 0, "{document}");

    let (exit, document) = setup.json(&["run", "-w", "triage", "lint"]);

    assert_ne!(exit, 0);
    assert_eq!(document["code"], "mxv::task::unknown");
    assert!(document.to_string().contains("mise"), "{document}");
}

#[test]
fn repo_asks_mise_about_the_chosen_checkout_alone() {
    let mut setup = Setup::new();
    let asked = setup.root().join("asked");
    setup.fake_mise(&format!(
        "pwd >> {}\necho '[{{\"name\":\"test\"}}]'",
        asked.display()
    ));
    let (_, second) = setup.two_checkouts("multi");

    let (exit, document) = setup.json(&["run", "-w", "multi", "--repo", "second"]);
    assert_eq!(exit, 0, "{document}");

    assert_eq!(read(&asked), second.display().to_string());
}

/// Reports whether mise is installed, and says that the test skips when it
/// is not.
fn real_mise_installed(test: &str) -> bool {
    #[expect(
        clippy::disallowed_methods,
        reason = "the test asks whether the mise program can start"
    )]
    let installed = std::process::Command::new("mise")
        .arg("--version")
        .env("PATH", PATH)
        .output()
        .is_ok_and(|output| output.status.success());
    if !installed {
        println!("skipping {test}: mise is not installed");
    }
    installed
}

#[test]
fn a_real_mise_task_runs_with_no_manifest_and_gets_the_workspaces_variables() {
    if !real_mise_installed("a_real_mise_task_runs_with_no_manifest") {
        return;
    }
    let setup = Setup::new();
    let checkout = setup.workspace("triage", None);
    write_file(
        checkout.join("mise.toml"),
        "[tasks.\"lint:all\"]\nrun = 'printf \"jobs=%s arg=%s\\n\" \"$MISE_JOBS\"'\n",
    )
    .unwrap();
    let (exit, stdout, stderr) = setup.run(&["run", "-w", "triage", "lint:all", "word"]);
    assert_eq!(exit, 0, "{stderr}");
    assert!(stdout.contains("jobs=1 arg=word"), "{stdout}{stderr}");
}

#[test]
fn a_real_mise_task_gets_the_port_variables_of_a_manifest_that_lists_ports() {
    if !real_mise_installed("a_real_mise_task_gets_the_port_variables") {
        return;
    }
    let setup = Setup::new();
    let checkout = setup.workspace("triage", Some("ports = [\"web\"]\n"));
    write_file(
        checkout.join("mise.toml"),
        "[tasks.show]\nrun = 'echo $MXV_PORT_WEB > seen'\n",
    )
    .unwrap();
    let (exit, _, stderr) = setup.run(&["run", "-w", "triage", "show"]);
    assert_eq!(exit, 0, "{stderr}");
    let port: u16 = read(&checkout.join("seen")).parse().unwrap();
    assert!(port > 0);
}

#[test]
fn a_declared_task_wins_a_clash_with_a_real_mise_task_and_says_so() {
    if !real_mise_installed("a_declared_task_wins_a_clash_with_a_real_mise_task") {
        return;
    }
    let setup = Setup::new();
    let checkout = setup.workspace("triage", Some(&task("test", "touch declared")));
    write_file(
        checkout.join("mise.toml"),
        "[tasks.test]\nrun = 'touch mise'\n",
    )
    .unwrap();
    let (exit, _, stderr) = setup.run(&["run", "-w", "triage", "test"]);
    assert_eq!(exit, 0, "{stderr}");
    assert!(checkout.join("declared").exists());
    assert!(!checkout.join("mise").exists());
    assert!(stderr.contains("mxv.toml"), "{stderr}");
}

#[test]
fn a_real_mise_refusal_of_an_untrusted_config_is_shown_and_the_task_stays_unknown() {
    if !real_mise_installed("a_real_mise_refusal_of_an_untrusted_config") {
        return;
    }
    let setup = Setup::new();
    let checkout = setup.workspace("triage", None);
    write_file(
        checkout.join("mise.toml"),
        "[env]\nA = \"1\"\n\n[tasks.show]\nrun = 'touch ran'\n",
    )
    .unwrap();
    let (exit, stdout, stderr) = setup.run(&["run", "-w", "triage", "show"]);
    assert_ne!(exit, 0, "{stdout}");
    assert!(stderr.contains("trust"), "{stderr}");
    assert!(!checkout.join("ran").exists());
}

impl Setup {
    /// Runs `mxv` with `args`, and with `agent` as the variables that a
    /// coding agent sets, and returns the lines of its standard output,
    /// which is what the `env` that `args` run printed, in name order.
    ///
    /// [`Setup::command`] clears the environment first, so the agent that
    /// runs the tests never counts.
    fn environment_of(&self, args: &[&str], agent: &[(&str, &str)]) -> Vec<String> {
        let output = self
            .command(args)
            .envs(agent.iter().copied())
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(0), "{args:?}: {output:?}");
        let mut lines: Vec<String> = String::from_utf8(output.stdout)
            .unwrap()
            .lines()
            .map(str::to_owned)
            .collect();
        lines.sort();
        lines
    }
}

/// The variables that Claude Code sets in the shell of each command it
/// runs, with a session id that mxv must not pass on.
const CLAUDE_CODE: &[(&str, &str)] = &[
    ("CLAUDECODE", "1"),
    ("CLAUDE_CODE_SESSION_ID", "not-for-the-command"),
];

/// A manifest with the ungated task `env`, which prints its environment.
const ENV_TASK: &str = "[tasks.env]\nargv = [\"env\"]\ngate = false\n";

/// The command lines whose command is `env`, in a workspace `triage` with
/// [`ENV_TASK`]: a command of `mxv exec` with no unit, and a declared task.
const PRINT_ENV: [&[&str]; 2] = [
    &["exec", "-w", "triage", "--no-gate", "--", "env"],
    &["run", "-w", "triage", "env"],
];

#[test]
fn an_agents_mxv_exec_and_mxv_run_pass_the_agents_id_to_their_command_and_nothing_else() {
    let setup = Setup::new();
    setup.workspace("triage", Some(ENV_TASK));
    for args in PRINT_ENV {
        let mut expected = setup.environment_of(args, &[]);
        expected.push("AI_AGENT=claude-code".to_owned());
        expected.sort();
        for agent in [CLAUDE_CODE, &[("AGENT", "claude-code")]] {
            assert_eq!(setup.environment_of(args, agent), expected, "{args:?}");
        }
    }
}

#[test]
fn with_no_agent_the_command_of_mxv_exec_and_mxv_run_gets_exactly_the_passed_through_variables() {
    let setup = Setup::new();
    setup.workspace("triage", Some(ENV_TASK));
    let root = setup.root();
    let expected = [
        format!("HOME={}", root.display()),
        format!("PATH={PATH}"),
        format!("XDG_CONFIG_HOME={}", root.join("config").display()),
        format!("XDG_STATE_HOME={}", root.join("state").display()),
    ];
    for args in PRINT_ENV {
        // mxv passes nothing through here: it sets the variable for work that
        // starts without a place because the command line says so.
        let held = args
            .contains(&"--no-gate")
            .then(|| "DEADBAND_HELD=1".to_owned());
        let expected: Vec<String> = held.into_iter().chain(expected.clone()).collect();
        assert_eq!(setup.environment_of(args, &[]), expected, "{args:?}");
    }
}

#[test]
fn an_agents_mise_task_gets_the_agents_id_beside_the_jobs_variables() {
    let mut setup = Setup::new();
    setup.fake_mise(
        "if [ \"$1\" = tasks ]; then printf '[{\"name\":\"test\"}]'; exit 0; fi\nexec env",
    );
    setup.workspace("triage", None);
    let args = ["run", "-w", "triage", "test"];
    let person = setup.environment_of(&args, &[]);
    let agent = setup.environment_of(&args, CLAUDE_CODE);
    assert!(person.contains(&"MISE_JOBS=1".to_owned()), "{person:?}");
    assert!(
        !person.iter().any(|line| line.starts_with("AI_AGENT=")),
        "{person:?}"
    );
    assert!(agent.contains(&"MISE_JOBS=1".to_owned()), "{agent:?}");
    assert!(
        agent.contains(&"AI_AGENT=claude-code".to_owned()),
        "{agent:?}"
    );
}

#[test]
fn an_agent_variable_that_a_service_declares_keeps_its_value_under_an_agent() {
    let mut setup = Setup::new();
    setup.fake_rustack();
    let manifest = format!(
        "[service.queues]\nkind = \"dynamodb\"\ntables.jobs = {{ hash = \"pk:S\" }}\nenv = {{ AI_AGENT = \"none\" }}\n\n{ENV_TASK}needs = [\"queues\"]\n"
    );
    setup.workspace("triage", Some(&manifest));
    let _stops = Stops(&setup);
    for args in PRINT_ENV {
        let lines = setup.environment_of(args, CLAUDE_CODE);
        let agents: Vec<&String> = lines
            .iter()
            .filter(|line| line.starts_with("AI_AGENT="))
            .collect();
        assert_eq!(agents, ["AI_AGENT=none"], "{args:?}");
    }
}
