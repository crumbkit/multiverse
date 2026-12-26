//! End-to-end tests of the commands that stop or delete a workspace while
//! docker may still be creating a container for an `mxv up` that was
//! interrupted. A fake `docker`, first on `PATH`, takes the request for the
//! container, writes the file `asked` and then waits at a named pipe, so the
//! container cannot exist before the test writes to the pipe. No test needs
//! a docker daemon, and none waits for the two minutes: a test sets the
//! modification time of the run record back.

#![cfg(test)]
#![expect(
    clippy::disallowed_methods,
    reason = "the tests read the real clock and the files that the code under test writes, and start mxv as a child so that they can interrupt it"
)]
#![expect(
    clippy::disallowed_types,
    reason = "a test holds the child mxv that it interrupts"
)]

#[path = "support/grants.rs"]
mod grants;
#[path = "support/git.rs"]
mod support;
#[path = "support/terminal.rs"]
#[expect(
    dead_code,
    reason = "these tests start `script` themselves, so that they can interrupt what it runs"
)]
mod terminal;
#[path = "support/ports.rs"]
mod test_ports;

use std::fs;
use std::io::Write as _;
use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant, SystemTime};

use serde_json::Value;
use tempfile::TempDir;

use crate::support::{GIT_ENV, PATH, git, repository};
use crate::test_ports::PortBlock;

/// The longest that a test waits for something to happen.
const MOST_WAIT: Duration = Duration::from_secs(30);

/// The code of phase that a stop of a container that docker may still be
/// creating fails with.
const CREATING: &str = "phase::stop::creating";

/// A manifest with one container that mounts a volume.
const STORE: &str =
    "[containers.db]\nimage = \"store:1\"\ncommand = [\"serve\"]\nvolumes = { data = \"/data\" }\n";

/// The fake `docker`. It keeps each volume and container as a file that
/// holds its labels, and each call as a line of `calls`.
const DOCKER: &str = r#"#!/bin/sh
cd 'DIR' || exit 1
echo "$*" >> calls
for last; do :; done
no_such() {
  echo "Error response from daemon: No such container: $last" >&2
  exit 1
}
case "$1 $2" in
'version --format') echo 29.0.0 ;;
'compose version') echo 5.0.0 ;;
'container ls') ;;
'image inspect')
  if [ -e pulling ]; then
    echo 'Error: No such image: store:1' >&2
    exit 1
  fi
  case "$4" in
  '{{.Id}}') echo sha256:1 ;;
  *) echo '{"entrypoint":[],"cmd":["serve"],"user":""}' ;;
  esac ;;
'pull --quiet')
  touch pull-asked
  read -r _ < pull-pipe
  exit 1 ;;
'compose --project-name')
  if [ -e refuse ]; then
    cat refuse >&2
    exit 1
  fi
  file=$(cat)
  name=$(printf '%s' "$file" | sed 's/.*"container_name":"\([^"]*\)".*/\1/')
  labels=$(printf '%s' "$file" | sed 's/.*"labels":\({[^}]*}\).*/\1/')
  printf '%s' "$name" > last-name
  printf '%s\n' "$labels" > last-labels
  if [ -e "creating/$name" ]; then
    echo "Error response from daemon: Conflict. The container name \"/$name\" is already in use by container \"c0\"." >&2
    exit 1
  fi
  if [ -e block ]; then
    touch "creating/$name"
    echo $$ > client
    echo $PPID > parent
    touch asked
    read -r _ < pipe
    rm -f "creating/$name"
    if [ -e refuse-late ]; then
      cat refuse-late >&2
      exit 1
    fi
  fi
  printf '%s\n' "$labels" > "containers/$name" ;;
'container inspect')
  name=$last
  [ "$last" != ID ] || name=$(ls containers | head -n 1)
  [ -n "$name" ] && [ -e "containers/$name" ] || no_such
  labels=$(cat "containers/$name")
  case "$4" in
  '{{json .Config.Labels}}'*)
    printf '%s\nID\nrunning 0\n2026-12-26T10:00:00Z\n0\n""\n' "$labels" ;;
  '{{.Id}}'*)
    printf 'ID\n%s\nrunning 0\n0 \n2026-12-26T10:00:00Z\n' "$labels" ;;
  '{{.State.Status}}'*) echo 'running 0' ;;
  *) echo null ;;
  esac ;;
'update --restart' | 'stop --time') ;;
'rm '*)
  rm -f containers/*
  echo removed >> removals ;;
'volume create')
  labels=
  for word; do
    case "$word" in
    mxv.*=*) labels="$labels,\"${word%%=*}\":\"${word#*=}\"" ;;
    esac
  done
  printf '{%s}\n' "${labels#,}" > "volumes/$last" ;;
'volume inspect')
  if [ ! -e "volumes/$last" ]; then
    echo "Error response from daemon: get $last: no such volume" >&2
    exit 1
  fi
  cat "volumes/$last" ;;
'volume ls')
  only=
  for word; do
    case "$word" in
    label=mxv.workspace-id=*) only=${word#label=mxv.workspace-id=} ;;
    esac
  done
  for name in $(ls volumes); do
    grep -q "\"mxv.workspace-id\":\"$only" "volumes/$name" || continue
    case "$*" in
    *--quiet*) echo "$name" ;;
    *)
      id=$(sed 's/.*"mxv.workspace-id":"\([^"]*\)".*/\1/' "volumes/$name")
      record=$(sed 's/.*"mxv.run-record":"\([^"]*\)".*/\1/' "volumes/$name")
      printf '%s\t%s\t%s\n' "$name" "$id" "$record" ;;
    esac
  done ;;
'volume rm') rm "volumes/$last" ;;
*)
  echo "the fake docker has no answer to $*" >&2
  exit 1 ;;
esac
"#;

/// Writes `text` to the file at `path`, and creates its directory.
fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

/// A temporary directory with a repository, the XDG directories and the fake
/// `docker`.
struct Setup {
    /// The temporary directory.
    dir: TempDir,
    /// The block of host ports that the state directory allocates from.
    ports: PortBlock,
}

impl Setup {
    /// Creates a setup without a workspace.
    fn new() -> Self {
        let setup = Self {
            dir: tempfile::tempdir().unwrap(),
            ports: PortBlock::claim(),
        };
        let clone = repository(&setup.root());
        write(&clone.join(".git/info/exclude"), "mxv.toml\n");
        write(
            &setup.root().join("config/mxv/config.toml"),
            &setup.ports.config_line(),
        );
        let docker = setup.docker();
        for name in ["containers", "volumes", "creating"] {
            fs::create_dir_all(docker.join(name)).unwrap();
        }
        let id = "c0".repeat(32);
        let program = docker.join("bin/docker");
        write(
            &program,
            &DOCKER
                .replace("DIR", &docker.display().to_string())
                .replace("ID\\n", &format!("{id}\\n"))
                .replace("!= ID", &format!("!= {id}")),
        );
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
        for pipe in ["pipe", "pull-pipe"] {
            let made = Command::new("mkfifo")
                .arg(docker.join(pipe))
                .env("PATH", PATH)
                .status()
                .unwrap();
            assert!(made.success());
        }
        setup
    }

    /// Creates the workspace `name`, whose `mxv.toml` is [`STORE`].
    fn workspace(&self, name: &str) {
        let (exit, document) = self.json(&["new", name, "--repo", "app", "--no-sweep"]);
        assert_eq!(exit, 0, "{document}");
        write(&self.checkout(name).join("mxv.toml"), STORE);
    }

    /// Creates the workspace `name` and kills its `mxv up` with SIGKILL
    /// while docker creates the container `db`. The docker client lives on.
    fn interrupted(&self, name: &str) {
        self.workspace(name);
        write(&self.docker().join("block"), "");
        let mut up = self.up(name);
        self.wait_for("asked", &mut up);
        up.kill().unwrap();
        up.wait().unwrap();
        fs::remove_file(self.docker().join("asked")).unwrap();
    }

    fn root(&self) -> PathBuf {
        self.dir.path().canonicalize().unwrap()
    }

    fn docker(&self) -> PathBuf {
        self.root().join("docker")
    }

    fn state(&self) -> PathBuf {
        self.root().join("state/mxv")
    }

    fn checkout(&self, name: &str) -> PathBuf {
        self.root().join("workspaces").join(name).join("app")
    }

    /// Returns the command `mxv <args>`.
    fn command(&self, args: &[&str]) -> Command {
        let root = self.root();
        grants::before(&self.state(), args);
        let mut command = Command::new(env!("CARGO_BIN_EXE_mxv"));
        command
            .args(args)
            .current_dir(&root)
            .env_clear()
            .env(
                "PATH",
                format!("{}:{PATH}", self.docker().join("bin").display()),
            )
            .envs(GIT_ENV.iter().copied())
            .env("HOME", &root)
            .env("XDG_CONFIG_HOME", root.join("config"))
            .env("XDG_STATE_HOME", root.join("state"))
            .env("XDG_DATA_HOME", root.join("data"))
            .env("MXV_ROOT", root.join("workspaces"))
            .stdin(Stdio::null());
        command
    }

    /// Runs `mxv` with `args` and `--json`, and returns the exit code and
    /// the document.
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

    /// Runs `mxv` with `args`, and returns the exit code and what it
    /// printed for a person.
    fn text(&self, args: &[&str]) -> (i32, String) {
        let output = self.command(args).output().unwrap();
        let mut printed = String::from_utf8(output.stdout).unwrap();
        printed.push_str(&String::from_utf8(output.stderr).unwrap());
        (output.status.code().unwrap(), printed)
    }

    /// Starts `mxv up` of the workspace `name` in a process group of its
    /// own, as a shell at a terminal does.
    fn up(&self, name: &str) -> Child {
        let said = fs::File::create(self.root().join("up-said")).unwrap();
        self.command(&["up", "-w", name])
            .stdout(said.try_clone().unwrap())
            .stderr(said)
            .process_group(0)
            .spawn()
            .unwrap()
    }

    /// Waits until the fake docker has written the file `name`, while `up`
    /// runs.
    fn wait_for(&self, name: &str, up: &mut Child) {
        let deadline = Instant::now() + MOST_WAIT;
        while !self.docker().join(name).exists() {
            assert!(Instant::now() < deadline, "docker never wrote {name}");
            let ended = up.try_wait().unwrap();
            let said = fs::read_to_string(self.root().join("up-said")).unwrap();
            assert_eq!(ended, None, "up ended before {name}: {said}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Lets the fake docker finish each creation that waits at the pipe.
    fn finish_creation(&self) {
        let deadline = Instant::now() + MOST_WAIT;
        fs::write(self.docker().join("pipe"), "go\n").unwrap();
        while self.containers() == 0 {
            assert!(Instant::now() < deadline, "docker never made the container");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn containers(&self) -> usize {
        fs::read_dir(self.docker().join("containers"))
            .unwrap()
            .count()
    }

    /// Returns the name of the container that the last request named.
    fn name(&self) -> String {
        fs::read_to_string(self.docker().join("last-name")).unwrap()
    }

    /// Returns the labels of the container that the last request named.
    fn labels(&self) -> String {
        fs::read_to_string(self.docker().join("last-labels")).unwrap()
    }

    fn volumes(&self) -> usize {
        fs::read_dir(self.docker().join("volumes")).unwrap().count()
    }

    /// Returns the containers that mxv asked docker to remove.
    fn removals(&self) -> usize {
        fs::read_to_string(self.docker().join("removals"))
            .unwrap_or_default()
            .lines()
            .count()
    }

    /// Returns the run records.
    fn run_records(&self) -> Vec<PathBuf> {
        let Ok(entries) = fs::read_dir(self.state().join("phase/runs")) else {
            return Vec::new();
        };
        entries
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.extension().is_some_and(|kind| kind == "json"))
            .collect()
    }

    /// Sets the time at which each run record was last written to more than
    /// two minutes ago.
    fn age_records(&self) {
        let then = SystemTime::now() - Duration::from_secs(121);
        for path in self.run_records() {
            let file = fs::OpenOptions::new().write(true).open(&path).unwrap();
            file.set_modified(then).unwrap();
        }
    }

    /// Returns the state of `db` in `mxv status` of the workspace `name`.
    fn status(&self, name: &str) -> Value {
        let (exit, document) = self.json(&["status", "-w", name]);
        assert_eq!(exit, 0, "{document}");
        document["data"][0]["state"].clone()
    }

    /// Asserts that the workspace `name` is whole: its checkout, its record,
    /// its run record and its volume are there.
    fn assert_whole(&self, name: &str, when: &str) {
        assert!(self.checkout(name).join("mxv.toml").exists(), "{when}");
        let (_, shown) = self.json(&["show", name]);
        assert_eq!(shown["data"][0]["name"], name, "{when}: {shown}");
        assert_eq!(self.run_records().len(), 1, "{when}");
        assert_eq!(self.volumes(), 1, "{when}");
    }
}

impl Drop for Setup {
    /// Lets a docker client that still waits at a pipe end.
    fn drop(&mut self) {
        for pipe in ["pipe", "pull-pipe"] {
            // The open fails when no client waits.
            let waiting = fs::OpenOptions::new()
                .write(true)
                .custom_flags(rustix::fs::OFlags::NONBLOCK.bits().cast_signed())
                .open(self.docker().join(pipe));
            if let Ok(mut pipe) = waiting {
                let _ = pipe.write_all(b"go\n");
            }
        }
    }
}

/// Asserts that `document` is the failure of a stop of `db` that docker may
/// still be creating.
fn assert_creating(document: &Value) {
    assert_eq!(document["code"], "mxv::phase::failed", "{document}");
    assert_eq!(document["fields"]["phase_code"], CREATING, "{document}");
}

#[test]
fn down_keeps_a_container_that_docker_is_still_creating_and_the_next_down_removes_it() {
    let setup = Setup::new();
    setup.interrupted("triage");
    assert_eq!(setup.status("triage"), "starting");
    let (exit, document) = setup.json(&["down", "-w", "triage"]);
    assert_eq!(exit, 1, "{document}");
    assert_creating(&document);
    assert_eq!(setup.status("triage"), "stopping");
    setup.finish_creation();
    let (exit, document) = setup.json(&["down", "-w", "triage"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(document["data"][0]["state"], "stopped", "{document}");
    assert_eq!((setup.containers(), setup.removals()), (0, 1));
    assert!(setup.run_records().is_empty());
}

/// The start of the call with which a stop looks for a container.
const LOOK: &str = "container inspect --format {{json .Config.Labels}}";

#[test]
fn the_first_down_removes_a_container_that_appears_while_it_looks() {
    let setup = Setup::new();
    setup.interrupted("triage");
    let looks = || {
        fs::read_to_string(setup.docker().join("calls"))
            .unwrap()
            .lines()
            .filter(|call| call.starts_with(LOOK))
            .count()
    };
    let before = looks();
    let mut down = setup
        .command(&["down", "-w", "triage"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    // The second look says that the first one found nothing. A `down` that
    // looks once ends before it.
    let deadline = Instant::now() + MOST_WAIT;
    while looks() < before + 2 {
        assert!(Instant::now() < deadline, "down never looked again");
        assert_eq!(down.try_wait().unwrap(), None, "down ended after one look");
        std::thread::sleep(Duration::from_millis(10));
    }
    // `down` can remove the container at once, so nothing waits to see it.
    fs::write(setup.docker().join("pipe"), "go\n").unwrap();
    assert_eq!(end_of(&mut down).code(), Some(0));
    assert_eq!((setup.containers(), setup.removals()), (0, 1));
    assert!(setup.run_records().is_empty());
}

/// Runs `command`, which deletes the workspace `triage`, while docker may be
/// creating its container, and again once the wait is over.
fn deletes_only_after_the_wait(command: &[&str]) {
    let setup = Setup::new();
    setup.interrupted("triage");
    let (exit, document) = setup.json(command);
    assert_eq!(exit, 1, "{document}");
    assert_creating(&document);
    setup.assert_whole("triage", "after the refusal");
    setup.age_records();
    assert_eq!(setup.status("triage"), "stopped");
    let (exit, document) = setup.json(command);
    assert_eq!(exit, 0, "{document}");
    assert!(!setup.checkout("triage").exists());
    assert!(setup.run_records().is_empty());
    assert_eq!(setup.volumes(), 0);
}

#[test]
fn remove_deletes_nothing_while_docker_may_be_creating_a_container() {
    deletes_only_after_the_wait(&[
        "remove",
        "triage",
        "--force",
        "--delete-volumes",
        "--delete-unmerged",
        "--yes",
    ]);
}

#[test]
fn archive_deletes_nothing_while_docker_may_be_creating_a_container() {
    deletes_only_after_the_wait(&[
        "archive",
        "-w",
        "triage",
        "--force",
        "--delete-volumes",
        "--yes",
    ]);
}

#[test]
fn down_says_why_it_failed_and_that_the_same_command_works_in_two_minutes() {
    let setup = Setup::new();
    setup.interrupted("triage");
    let (exit, printed) = setup.text(&["down", "-w", "triage"]);
    assert_eq!(exit, 1, "{printed}");
    assert!(
        printed.contains(
            "docker may still be creating the container of db for an interrupted `mxv up`, so mxv cannot tell yet whether db has stopped. If the container exists in 2 minutes, mxv removes it. If not, mxv counts db as stopped. Until then mxv keeps the workspace and its volumes."
        ),
        "{printed}"
    );
    assert!(printed.contains("wait 2 minutes"), "{printed}");
    assert!(printed.contains("mxv up"), "{printed}");
}

#[test]
fn a_second_down_within_the_wait_does_not_start_the_wait_again() {
    let setup = Setup::new();
    setup.interrupted("triage");
    assert_eq!(setup.json(&["down", "-w", "triage"]).0, 1);
    let record = &setup.run_records()[0];
    let written = || fs::metadata(record).unwrap().modified().unwrap();
    let (first, text) = (written(), fs::read(record).unwrap());
    assert_eq!(setup.json(&["down", "-w", "triage"]).0, 1);
    assert_eq!((written(), fs::read(record).unwrap()), (first, text));
    setup.age_records();
    let (exit, document) = setup.json(&["down", "-w", "triage"]);
    assert_eq!(exit, 0, "{document}");
    assert!(setup.run_records().is_empty());
}

/// The longest that an `up` or a `down` takes when it waits for nothing. It
/// lies below the 5 seconds that each waits for docker.
const PROMPT: Duration = Duration::from_secs(4);

/// Sends SIGINT to the process group of `up`, as a Ctrl-C at a terminal
/// does.
fn ctrl_c(up: &Child) {
    let sent = Command::new("kill")
        // procps sends nothing to a group that no `--` precedes.
        .args(["-INT", "--", &format!("-{}", up.id())])
        .env("PATH", PATH)
        .status()
        .unwrap();
    assert!(sent.success());
}

/// Presses Ctrl-C for `up` and waits for its end, which it returns the time
/// of.
fn interrupt(up: &mut Child) -> Duration {
    let pressed = Instant::now();
    ctrl_c(up);
    assert_ne!(end_of(up).code(), Some(0));
    pressed.elapsed()
}

/// Waits for the end of `child`, and kills it when it still runs after
/// [`MOST_WAIT`], so that a signal which never arrived fails the test soon.
fn end_of(child: &mut Child) -> ExitStatus {
    let deadline = Instant::now() + MOST_WAIT;
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            return status;
        }
        if Instant::now() >= deadline {
            child.kill().unwrap();
            child.wait().unwrap();
            panic!("the child still ran after {MOST_WAIT:?}; did its signal arrive?");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

impl Setup {
    /// Presses Ctrl-C for an `up` of `triage` while docker creates its
    /// container, and returns the `up`, which still waits for docker.
    fn interrupted_and_waiting(&self) -> Child {
        self.workspace("triage");
        write(&self.docker().join("block"), "");
        let mut up = self.up("triage");
        self.wait_for("asked", &mut up);
        ctrl_c(&up);
        // The line says that the signal arrived and that the `up` waits. mxv
        // writes its end in a second write, so the end is waited for too.
        self.wait_until_said(&format!("{WAITING}\n"));
        assert_eq!(up.try_wait().unwrap(), None, "up did not wait for docker");
        up
    }

    /// Asserts that `mxv down` succeeds and does not look for a container
    /// that docker may be creating.
    fn assert_down_is_prompt(&self) {
        let begun = Instant::now();
        let (exit, document) = self.json(&["down", "-w", "triage"]);
        assert_eq!(exit, 0, "{document}");
        assert!(begun.elapsed() < PROMPT, "{:?}", begun.elapsed());
    }

    /// Reports whether the docker client of the last creation still runs.
    fn client_runs(&self) -> bool {
        let pid = fs::read_to_string(self.docker().join("client")).unwrap();
        Command::new("kill")
            .args(["-0", pid.trim()])
            .env("PATH", PATH)
            .stderr(Stdio::null())
            .status()
            .unwrap()
            .success()
    }
}

/// What `up` says when it waits for docker after a signal.
const WAITING: &str =
    "Waiting up to 5 seconds for docker to finish with db, so that mxv can remove its container.";

/// What `up` adds for a person who can press Ctrl-C again.
const AGAIN: &str = " Press Ctrl-C again to stop now.";

impl Setup {
    /// Returns what the last `up` printed so far.
    fn said(&self) -> String {
        fs::read_to_string(self.root().join("up-said")).unwrap()
    }

    /// Waits until the last `up` has printed `text`, for less time than it
    /// waits for docker.
    fn wait_until_said(&self, text: &str) {
        let deadline = Instant::now() + PROMPT;
        while !self.said().contains(text) {
            assert!(Instant::now() < deadline, "up said only {:?}", self.said());
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Starts an `up` of `triage` at a terminal, sends it `signal` while
    /// docker creates its container, lets docker finish once the `up` says
    /// that it waits, and returns everything that the terminal showed.
    fn shown_at_a_terminal(&self, signal: &str) -> String {
        self.workspace("triage");
        write(&self.docker().join("block"), "");
        let up = self.command(&["up", "-w", "triage"]);
        let words: Vec<String> = std::iter::once(up.get_program())
            .chain(up.get_args())
            .map(|word| word.to_str().unwrap().to_owned())
            .collect();
        let shown = fs::File::create(self.root().join("up-said")).unwrap();
        let mut script = Command::new("script")
            .args(terminal::script_args(&words))
            .current_dir(self.root())
            .env_clear()
            .envs(
                up.get_envs()
                    .filter_map(|(name, value)| Some((name, value?))),
            )
            .stdin(Stdio::piped())
            .stdout(shown.try_clone().unwrap())
            .stderr(shown)
            .spawn()
            .unwrap();
        self.wait_for("asked", &mut script);
        let mxv = fs::read_to_string(self.docker().join("parent")).unwrap();
        let sent = Command::new("kill")
            .args([signal, mxv.trim()])
            .env("PATH", PATH)
            .status()
            .unwrap();
        assert!(sent.success());
        self.wait_until_said(WAITING);
        assert_eq!(script.try_wait().unwrap(), None, "up ended before docker");
        fs::write(self.docker().join("pipe"), "go\n").unwrap();
        end_of(&mut script);
        self.said()
    }
}

#[test]
fn an_up_at_a_terminal_says_what_it_waits_for_and_what_a_second_ctrl_c_does() {
    let shown = Setup::new().shown_at_a_terminal("-INT");
    assert_eq!(
        shown.matches(&format!("{WAITING}{AGAIN}\r\n")).count(),
        1,
        "{shown:?}"
    );
}

#[test]
fn an_up_that_something_terminates_does_not_speak_of_ctrl_c() {
    let shown = Setup::new().shown_at_a_terminal("-TERM");
    assert_eq!(
        shown.matches(&format!("{WAITING}\r\n")).count(),
        1,
        "{shown:?}"
    );
    assert!(!shown.contains("Press Ctrl-C"), "{shown:?}");
}

#[test]
fn a_blocked_standard_error_does_not_hold_a_second_ctrl_c() {
    let setup = Setup::new();
    setup.workspace("triage");
    write(&setup.docker().join("block"), "");
    // Nobody reads the pipe, and it is full, so every write to it blocks.
    let (reader, mut full) = std::io::pipe().unwrap();
    let flags = rustix::fs::fcntl_getfl(&full).unwrap();
    rustix::fs::fcntl_setfl(&full, flags | rustix::fs::OFlags::NONBLOCK).unwrap();
    while full.write(&[b'x'; 4096]).is_ok() {}
    while full.write(b"x").is_ok() {}
    rustix::fs::fcntl_setfl(&full, flags).unwrap();
    let mut up = setup
        .command(&["up", "-w", "triage"])
        .stdout(Stdio::null())
        .stderr(full)
        .process_group(0)
        .spawn()
        .unwrap();
    write(&setup.root().join("up-said"), "");
    setup.wait_for("asked", &mut up);
    ctrl_c(&up);
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(up.try_wait().unwrap(), None, "up did not wait for docker");
    let took = interrupt(&mut up);
    assert!(took < Duration::from_secs(3), "{took:?}");
    assert!(!setup.client_runs());
    drop(reader);
}

#[test]
fn an_up_after_a_ctrl_c_removes_the_container_that_docker_finishes_within_the_wait() {
    let setup = Setup::new();
    let mut up = setup.interrupted_and_waiting();
    // The line comes before the `up` ends. No person can press Ctrl-C here,
    // because standard input is no terminal.
    assert_eq!(setup.said(), format!("{WAITING}\n"));
    fs::write(setup.docker().join("pipe"), "go\n").unwrap();
    assert_ne!(end_of(&mut up).code(), Some(0));
    assert_eq!(
        setup.said().matches("Waiting").count(),
        1,
        "{}",
        setup.said()
    );
    assert_eq!((setup.containers(), setup.removals()), (0, 1));
    setup.assert_down_is_prompt();
}

#[test]
fn an_up_after_a_ctrl_c_settles_a_refusal_that_arrives_within_the_wait() {
    let setup = Setup::new();
    let mut up = setup.interrupted_and_waiting();
    write(
        &setup.docker().join("refuse-late"),
        "Error response from daemon: invalid mount config\n",
    );
    fs::write(setup.docker().join("pipe"), "go\n").unwrap();
    assert_ne!(end_of(&mut up).code(), Some(0));
    assert_eq!((setup.containers(), setup.removals()), (0, 0));
    setup.assert_down_is_prompt();
}

#[test]
fn a_second_ctrl_c_ends_the_wait_for_docker_and_leaves_no_docker_client() {
    let setup = Setup::new();
    let mut up = setup.interrupted_and_waiting();
    assert!(setup.client_runs());
    let took = interrupt(&mut up);
    assert!(took < Duration::from_secs(3), "{took:?}");
    assert!(!setup.client_runs());
    let (exit, document) = setup.json(&["down", "-w", "triage"]);
    assert_eq!(exit, 1, "{document}");
    assert_creating(&document);
}

#[test]
fn a_ctrl_c_during_the_image_pull_leaves_nothing_that_down_waits_for() {
    let setup = Setup::new();
    setup.workspace("triage");
    write(&setup.docker().join("pulling"), "");
    let mut up = setup.up("triage");
    setup.wait_for("pull-asked", &mut up);
    assert_eq!(setup.status("triage"), "starting");
    let took = interrupt(&mut up);
    assert!(took < PROMPT, "{took:?}");
    assert!(!setup.said().contains("Waiting"), "{}", setup.said());
    let calls = fs::read_to_string(setup.docker().join("calls")).unwrap();
    assert!(!calls.contains("compose --project-name"), "{calls}");
    let (exit, document) = setup.json(&["archive", "-w", "triage", "--force", "--yes"]);
    assert_eq!(exit, 0, "{document}");
}

#[test]
fn a_kill_during_the_image_pull_leaves_nothing_that_down_waits_for() {
    let setup = Setup::new();
    setup.workspace("triage");
    write(&setup.docker().join("pulling"), "");
    let mut up = setup.up("triage");
    setup.wait_for("pull-asked", &mut up);
    up.kill().unwrap();
    up.wait().unwrap();
    let (exit, document) = setup.json(&["down", "-w", "triage"]);
    assert_eq!(exit, 0, "{document}");
}

#[test]
fn a_ctrl_c_while_docker_creates_the_container_keeps_it_until_down_removes_it() {
    let setup = Setup::new();
    setup.workspace("triage");
    write(&setup.docker().join("block"), "");
    let mut up = setup.up("triage");
    setup.wait_for("asked", &mut up);
    // The `up` gives docker 5 seconds, and then ends its client.
    let took = interrupt(&mut up);
    assert!(took >= Duration::from_secs(4), "{took:?}");
    assert!(took < Duration::from_secs(15), "{took:?}");
    assert!(setup.said().contains(WAITING), "{}", setup.said());
    assert!(!setup.client_runs());
    let (exit, document) = setup.json(&["down", "-w", "triage"]);
    assert_eq!(exit, 1, "{document}");
    assert_creating(&document);
    // Docker finishes the creation, although its client has gone.
    let labels = setup.labels();
    write(
        &setup.docker().join("containers").join(setup.name()),
        &labels,
    );
    let (exit, document) = setup.json(&["down", "-w", "triage"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!((setup.containers(), setup.removals()), (0, 1));
}

#[test]
fn an_up_that_docker_refuses_leaves_nothing_that_down_waits_for() {
    let setup = Setup::new();
    setup.workspace("triage");
    write(
        &setup.docker().join("refuse"),
        "Error response from daemon: invalid mount config\n",
    );
    let (exit, document) = setup.json(&["up", "-w", "triage"]);
    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["code"], "mxv::docker::failed", "{document}");
    let (exit, document) = setup.json(&["down", "-w", "triage"]);
    assert_eq!(exit, 0, "{document}");
}

#[test]
fn an_up_whose_name_docker_still_holds_leaves_a_container_that_down_waits_for() {
    let setup = Setup::new();
    setup.workspace("triage");
    write(
        &setup.docker().join("refuse"),
        "Error response from daemon: Conflict. The container name is already in use\n",
    );
    assert_eq!(setup.json(&["up", "-w", "triage"]).0, 1);
    let (exit, document) = setup.json(&["down", "-w", "triage"]);
    assert_eq!(exit, 1, "{document}");
    assert_creating(&document);
}

#[test]
fn an_up_that_finds_its_port_taken_leaves_nothing_that_down_waits_for() {
    let setup = Setup::new();
    setup.workspace("triage");
    write(
        &setup.checkout("triage").join("mxv.toml"),
        "ports = [\"db\"]\n\n[containers.db]\nimage = \"store:1\"\ncommand = [\"serve\"]\nports = { 80 = \"db\" }\n",
    );
    // The first `up` allocates the port, and docker refuses the container.
    write(
        &setup.docker().join("refuse"),
        "Error response from daemon: invalid mount config\n",
    );
    assert_eq!(setup.json(&["up", "-w", "triage"]).0, 1);
    fs::remove_file(setup.docker().join("refuse")).unwrap();
    let (_, shown) = setup.json(&["show", "triage"]);
    let port = u16::try_from(shown["data"][0]["ports"]["db"].as_u64().unwrap()).unwrap();
    let _held = std::net::TcpListener::bind(("127.0.0.1", port)).unwrap();
    let (exit, document) = setup.json(&["up", "-w", "triage"]);
    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["code"], "mxv::port::taken", "{document}");
    let (exit, document) = setup.json(&["down", "-w", "triage"]);
    assert_eq!(exit, 0, "{document}");
}

#[test]
fn an_up_during_the_creation_fails_and_the_next_up_after_it_replaces_the_container() {
    let setup = Setup::new();
    setup.interrupted("triage");
    let (exit, document) = setup.json(&["up", "-w", "triage"]);
    assert_eq!(exit, 1, "{document}");
    let (exit, document) = setup.json(&["down", "-w", "triage"]);
    assert_eq!(exit, 1, "{document}");
    assert_creating(&document);
    setup.finish_creation();
    fs::remove_file(setup.docker().join("block")).unwrap();
    let (exit, document) = setup.json(&["up", "-w", "triage"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!((setup.containers(), setup.removals()), (1, 1));
    let (exit, document) = setup.json(&["down", "-w", "triage"]);
    assert_eq!(exit, 0, "{document}");
}

/// Commits in the workspace `name` and merges the commit into origin's
/// branches, so `mxv sweep` archives the workspace.
fn merge(setup: &Setup, name: &str) {
    let checkout = setup.checkout(name);
    write(&checkout.join(name), name);
    git(&checkout, &["add", name]);
    git(&checkout, &["commit", "--quiet", "-m", "Add notes"]);
    git(
        &checkout,
        &["pull", "--quiet", "--rebase", "origin", "main"],
    );
    let branch = format!("HEAD:{name}");
    git(
        &checkout,
        &["push", "--quiet", "origin", "HEAD:main", &branch],
    );
}

/// Runs `command`, which goes over every workspace, while docker may be
/// creating the container of `triage`. Both `triage` and `spare` are merged,
/// and `why` opens the reason for keeping `triage`.
fn keeps_only_the_open_workspace(command: &[&str], why: &str) {
    let setup = Setup::new();
    setup.interrupted("triage");
    setup.workspace("spare");
    merge(&setup, "triage");
    merge(&setup, "spare");
    let (_, document) = setup.json(command);
    assert!(
        document.to_string().contains(&format!(
            "{why}: docker may still be creating the container of db for an interrupted `mxv up`"
        )),
        "{document}"
    );
    setup.assert_whole("triage", "after the command");
    assert!(!setup.checkout("spare").exists(), "{document}");
}

#[test]
fn sweep_keeps_a_workspace_whose_container_docker_may_be_creating_and_archives_the_next() {
    keeps_only_the_open_workspace(&["sweep", "--yes"], "the archive failed");
}

#[test]
fn clean_all_keeps_a_workspace_whose_container_docker_may_be_creating_and_archives_the_next() {
    keeps_only_the_open_workspace(&["clean", "--all", "--yes"], "the archive refuses");
}

#[test]
fn reclaim_keeps_a_workspace_whose_container_docker_may_be_creating_and_archives_the_next() {
    let setup = Setup::new();
    setup.interrupted("triage");
    setup.workspace("spare");
    write(
        &setup.root().join("config/mxv/config.toml"),
        &format!("{}archive_idle = \"1s\"\n", setup.ports.config_line()),
    );
    std::thread::sleep(Duration::from_millis(1_100));
    let (_, document) = setup.json(&["reclaim", "--need", "disk=900GiB"]);
    assert!(
        document.to_string().contains("its units run: db"),
        "{document}"
    );
    setup.assert_whole("triage", "after the reclaim");
    assert!(!setup.checkout("spare").exists(), "{document}");
}

#[test]
fn repair_of_an_unfinished_archive_keeps_the_volumes_while_docker_may_be_creating_a_container() {
    let setup = Setup::new();
    setup.interrupted("triage");
    // The archive that stopped is one of the same workspace id, whose run
    // record names the container.
    let record = setup.run_records().remove(0);
    let open = fs::read(&record).unwrap();
    setup.age_records();
    fs::write(
        &record,
        String::from_utf8(open.clone())
            .unwrap()
            .replace("planned", "stopping"),
    )
    .unwrap();
    setup.age_records();
    let (exit, document) = setup.json(&["archive", "-w", "triage", "--force", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    let archive = setup.state().join("archives/triage/archive.json");
    let text = fs::read_to_string(&archive).unwrap();
    write(
        &archive,
        &text.replace("\"state\": \"archived\"", "\"state\": \"retired\""),
    );
    fs::write(&record, open).unwrap();
    setup.workspace("triage");
    let (exit, document) = setup.json(&["repair", "triage", "--yes"]);
    assert_eq!(exit, 1, "{document}");
    assert_creating(&document);
    assert!(record.exists());
    assert_eq!(setup.volumes(), 1);
    setup.age_records();
    // The repair renamed the older archive before it stopped, and `mxv list`
    // names the command that finishes it.
    let (_, listed) = setup.json(&["list", "--archived"]);
    let finish = listed["data"][0]["repair"].as_str().unwrap();
    let mut words: Vec<&str> = finish.split(' ').skip(1).collect();
    words.push("--yes");
    let (exit, document) = setup.json(&words);
    assert_eq!(exit, 0, "{document}");
    assert!(!record.exists(), "{document}");
}

#[test]
fn repair_orphans_keeps_a_run_record_and_its_volumes_while_docker_may_be_creating_a_container() {
    let setup = Setup::new();
    setup.interrupted("triage");
    // No workspace record names the id any more.
    fs::remove_dir_all(setup.state().join("workspaces/triage")).unwrap_or_default();
    let _ = fs::remove_file(setup.state().join("workspaces/triage.json"));
    let command = ["repair", "--orphans", "--delete-volumes", "--yes"];
    let (_, document) = setup.json(&command);
    assert!(
        document.to_string().contains(
            "docker may still be creating the container of db for an interrupted `mxv up`; run `mxv repair --orphans` again in 2 minutes"
        ),
        "{document}"
    );
    assert_eq!((setup.run_records().len(), setup.volumes()), (1, 1));
    setup.age_records();
    let (exit, document) = setup.json(&command);
    assert_eq!(exit, 0, "{document}");
    assert_eq!((setup.run_records().len(), setup.volumes()), (0, 0));
}
