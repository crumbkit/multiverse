//! Tests of the container runner through `Phase::up`, `restart` and
//! `down` against a real Docker daemon. Each test skips when no daemon
//! answers, when the compose plugin is missing, or when `busybox:1.37.0`
//! is not pulled, which the tests do not pull. CI's lane pulls the image,
//! pinned by digest, so the tests run there. Each test uses a workspace id
//! of its own and removes what it created. The tests of the log reader at
//! the end need no daemon.

#![expect(
    clippy::disallowed_methods,
    reason = "the tests read the real clock and the files and directories that they and the code under test write"
)]
#![expect(
    clippy::disallowed_macros,
    reason = "the tests print on standard output why they skip, which the test runner shows"
)]

use std::collections::BTreeSet;
use std::net::{Ipv4Addr, SocketAddr, TcpListener};
use std::num::NonZeroU16;
use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, Instant};

use tempfile::TempDir;

use super::{Attempts, Seen, Watcher, look_at_grace, seen};
use crate::cancel::Cancel;
use crate::clock::{POLL_INTERVAL, now, pause};
use crate::engine::container::ContainerState;
use crate::engine::probe::{Check, Outcome};
use crate::engine::wait_notice::WaitNotice;
use crate::env::{AppliedEnvironment, EnvironmentError, EnvironmentSource};
use crate::name::{AppName, ProcessName, WorkspaceId};
use crate::phase::{Phase, UpDeadlines};
use crate::plan::probe::{Probe, ProbeCheck};
use crate::plan::restart::{Restart, RestartLimits};
use crate::plan::{AppPlan, Plan, ProcessPlan, RunnerKind, SecretDelivery};
use crate::record::run::{EntryState, Ready};
use crate::record::store::RunStore;
use crate::report::{AppOutcome, Report, StartProblem};
use crate::select::Selection;
use crate::source::Source;
use crate::status::ProcessState;
use crate::test_docker::{OwnerLock, remove_labelled, sweep_left_behind};

mod labels;
mod published;
mod volume_owner;

/// The image of the tests.
const IMAGE: &str = "busybox:1.37.0";

/// The value of `MODE` that the tests' environment source gives, which is
/// not a secret.
const MODE: &str = "test-mode-7c1e";

/// How long an `up` or a `restart` of the tests may take to start its
/// containers. A loaded Docker host, such as one that runs other test lanes
/// at the same time, can take over a minute to create and start a
/// container, and an `up` whose deadline passes first reports the start as
/// uncertain. No test waits this long when Docker answers promptly.
const START_WAIT: Duration = Duration::from_secs(180);

/// Returns the deadline of an `up` or a `restart` that begins now.
fn start_deadline() -> Instant {
    Instant::now() + START_WAIT
}

/// Runs the real `docker <args>` and returns its standard output when it
/// succeeded.
fn docker(args: &[&str]) -> Option<String> {
    #[expect(
        clippy::disallowed_methods,
        reason = "the test reads and removes objects of its own in a real docker daemon"
    )]
    let output = Command::new("docker").args(args).output().ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Reports whether the tests can run, and prints why when they cannot.
fn docker_ready() -> bool {
    if docker(&["version", "--format", "{{.Server.Version}}"]).is_none() {
        println!("skipping: no docker daemon answers");
        return false;
    }
    if docker(&["compose", "version"]).is_none() {
        println!("skipping: docker's compose plugin is not installed");
        return false;
    }
    if docker(&["image", "inspect", IMAGE]).is_none() {
        println!("skipping: {IMAGE} is not pulled");
        return false;
    }
    true
}

/// The value of `SERVICES` that the tests' environment source gives, a
/// literal that is not a secret.
const SERVICES: &str = "s3,sqs,kms";

/// An environment source that gives every process `MODE` and `SERVICES`.
struct Mode;

impl EnvironmentSource for Mode {
    fn resolve(
        &self,
        _app: &AppName,
        _process: &ProcessName,
        _deadline: Instant,
    ) -> Result<Box<dyn AppliedEnvironment>, EnvironmentError> {
        Ok(Box::new(ModeValue))
    }
}

/// The environment that holds `MODE`.
struct ModeValue;

impl AppliedEnvironment for ModeValue {
    fn names(&self) -> BTreeSet<String> {
        BTreeSet::from(["MODE".to_owned(), "SERVICES".to_owned()])
    }

    fn expires_at(&self) -> Option<std::time::SystemTime> {
        None
    }

    fn digest(&self, key: &[u8; 32]) -> [u8; 32] {
        *key
    }

    fn apply_as(&self, command: &mut Command, reference: &dyn Fn(&str) -> Option<String>) {
        if let Some(name) = reference("MODE") {
            command.env(name, MODE);
        }
        if let Some(name) = reference("SERVICES") {
            command.env(name, SERVICES);
        }
    }
}

/// A workspace of the tests: its state directory, its id and its phase.
/// The state directory is the world's temp root, whose owner file it locks
/// while it lives, so a later world's sweep removes what this one left
/// when its process was killed.
struct World {
    state: TempDir,
    id: WorkspaceId,
    phase: Phase,
    owner: OwnerLock,
}

impl World {
    fn new() -> Self {
        Self::with_labels(crate::engine::container::LabelPrefix::mxv())
    }

    /// Returns a workspace whose phase labels its objects under `labels`.
    fn with_labels(labels: crate::engine::container::LabelPrefix) -> Self {
        let state = tempfile::tempdir().unwrap();
        let owner = OwnerLock::take(state.path());
        sweep_left_behind(&[]);
        let phase = Phase::new(state.path().to_path_buf())
            .with_start_grace(Duration::from_millis(500))
            .with_labels(labels);
        Self {
            id: crate::random::hex_id().unwrap().parse().unwrap(),
            phase,
            state,
            owner,
        }
    }

    fn plan(&self, apps: Vec<AppPlan>) -> Plan {
        Plan::new("phase-test".parse().unwrap(), self.id.clone(), apps).unwrap()
    }

    fn up(&self, plan: &Plan) -> Report {
        let ready = start_deadline();
        self.phase
            .up(
                plan,
                &Selection::All,
                &Mode,
                UpDeadlines::new(ready, ready),
                &Cancel::new(),
            )
            .unwrap()
    }

    fn down(&self) -> Report {
        self.phase
            .down(
                &self.id,
                &Selection::All,
                Instant::now() + Duration::from_secs(30),
            )
            .unwrap()
    }

    /// Returns the recorded id of the container of `process` of `app`.
    fn container(&self, app: &str, process: &str) -> Option<String> {
        let record = RunStore::new(self.state.path()).read(&self.id).unwrap()?;
        record
            .containers
            .iter()
            .find(|entry| entry.app.as_str() == app && entry.process.as_str() == process)
            .filter(|entry| entry.state == EntryState::Running)
            .and_then(|entry| entry.id.as_ref())
            .map(|id| id.as_str().to_owned())
    }

    /// Returns when the run record says phase observed the container of
    /// `process` of `app` ready.
    fn ready(&self, app: &str, process: &str) -> Option<Ready> {
        let record = RunStore::new(self.state.path()).read(&self.id).unwrap()?;
        record
            .containers
            .iter()
            .find(|entry| entry.app.as_str() == app && entry.process.as_str() == process)?
            .ready
            .clone()
    }

    /// Leaves the world's objects and state directory behind with its
    /// owner file unlocked, as a test process that was killed leaves them,
    /// and returns the state directory.
    fn leave_behind(self) -> PathBuf {
        self.owner.release();
        let state = self.state.path().to_path_buf();
        std::mem::forget(self);
        state
    }
}

impl Drop for World {
    fn drop(&mut self) {
        remove_labelled(&format!("{}workspace-id={}", self.phase.labels(), self.id));
    }
}

#[test]
fn a_world_that_never_drops_leaves_no_container_once_the_next_world_starts() {
    if !docker_ready() {
        return;
    }
    let world = World::new();
    let plan = world.plan(vec![app("db", "exec sleep 60")]);
    let report = world.up(&plan);
    assert_eq!(outcome(&report, "db"), &AppOutcome::Started, "{report:?}");
    let container = world.container("db", "server").unwrap();
    let state = world.leave_behind();

    let _next = World::new();

    let left = docker(&["container", "inspect", "--", &container]);
    let _ = std::fs::remove_dir_all(&state);
    assert!(
        left.is_none(),
        "the container {container} of a world left behind still exists"
    );
}

/// Returns a TCP port on 127.0.0.1 and the listener that holds it, which
/// the test drops just before phase publishes the port, so no other test
/// takes the port meanwhile.
fn free_port() -> (NonZeroU16, TcpListener) {
    let listener = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0))).unwrap();
    let port = NonZeroU16::new(listener.local_addr().unwrap().port()).unwrap();
    (port, listener)
}

/// Returns the container app `app` with one process, `server`, which runs
/// `script` in `sh` and receives `MODE`.
fn app(name: &str, script: &str) -> AppPlan {
    let mut app = AppPlan::new(
        name.parse().unwrap(),
        RunnerKind::Container,
        Source::image(IMAGE.parse().unwrap()),
    );
    let mut server = ProcessPlan::new(
        "server".parse().unwrap(),
        vec!["sh".to_owned(), "-c".to_owned(), script.to_owned()],
    );
    server.env.insert("MODE".to_owned());
    server.stop.grace = Duration::from_secs(1);
    app.processes.push(server);
    app
}

fn outcome<'r>(report: &'r Report, app: &str) -> &'r AppOutcome {
    &report
        .apps
        .iter()
        .find(|report| report.app.as_str() == app)
        .unwrap()
        .outcome
}

#[test]
fn up_runs_a_container_app_that_a_command_probe_finds_ready_and_down_removes_it() {
    if !docker_ready() {
        return;
    }
    let world = World::new();
    let mut db = app("db", "touch /tmp/ready; exec sleep 60");
    db.processes[0].ready = Some(Probe::new(ProbeCheck::command(vec![
        "test".to_owned(),
        "-e".to_owned(),
        "/tmp/ready".to_owned(),
    ])));
    db.processes[0]
        .volumes
        .insert("data".parse().unwrap(), PathBuf::from("/data"));
    let plan = world.plan(vec![db]);

    let report = world.up(&plan);

    assert_eq!(outcome(&report, "db"), &AppOutcome::Started, "{report:?}");
    let id = world.container("db", "server").unwrap();
    let printed = docker(&["exec", "--", &id, "printenv", "MODE"]).unwrap();
    assert_eq!(printed.trim(), MODE);
    let labels = docker(&[
        "container",
        "inspect",
        "--format",
        "{{json .Config.Labels}}",
        &id,
    ])
    .unwrap();
    assert!(
        labels.contains(&format!("\"mxv.workspace-id\":\"{}\"", world.id)),
        "{labels}"
    );
    assert!(labels.contains("\"mxv.app\":\"db\""), "{labels}");
    assert!(!labels.contains(MODE), "{labels}");
    let mounts = docker(&["container", "inspect", "--format", "{{json .Mounts}}", &id]).unwrap();
    assert!(mounts.contains(".data"), "{mounts}");
    let ready = world.ready("db", "server").unwrap();
    assert_eq!(ready.restarts, 0);
    let status = world.phase.status(&world.id, Some(&plan)).unwrap();
    assert_eq!(status.rows[0].state, ProcessState::Ready, "{status:?}");

    let report = world.down();

    assert_eq!(outcome(&report, "db"), &AppOutcome::Stopped, "{report:?}");
    assert!(docker(&["container", "inspect", &id]).is_none());
}

#[test]
fn a_container_that_docker_restarts_outside_phase_is_running_and_no_longer_ready() {
    if !docker_ready() {
        return;
    }
    let world = World::new();
    let plan = world.plan(vec![app("db", "exec sleep 60")]);
    let report = world.up(&plan);
    assert_eq!(outcome(&report, "db"), &AppOutcome::Started, "{report:?}");
    let state = || world.phase.status(&world.id, Some(&plan)).unwrap().rows[0].state;
    assert_eq!(state(), ProcessState::Ready);
    let id = world.container("db", "server").unwrap();

    // `docker restart` does not add to the container's RestartCount.
    docker(&["restart", "--time", "0", "--", &id]).unwrap();

    assert_eq!(state(), ProcessState::Running);
}

#[test]
fn a_container_that_exits_before_it_is_ready_fails_with_its_exit_code_and_no_output_and_is_removed()
{
    if !docker_ready() {
        return;
    }
    let world = World::new();
    let plan = world.plan(vec![app("db", "echo password=hunter2-going-away; exit 3")]);

    let report = world.up(&plan);

    let json = serde_json::to_string(&report).unwrap();
    assert!(!json.contains("hunter2"), "{json}");
    let reported = outcome(&report, "db");
    let AppOutcome::Failed {
        problem: problem @ StartProblem::Exited { code, .. },
        ..
    } = reported
    else {
        panic!("the up reported {reported:?} for the container, and the report was {report:?}");
    };
    assert_eq!(*code, Some(3));
    assert!(!problem.to_string().contains("hunter2"), "{problem}");
    let label = format!("label=mxv.workspace-id={}", world.id);
    let left = docker(&["container", "ls", "--all", "--quiet", "--filter", &label]).unwrap();
    assert_eq!(left.trim(), "");
}

#[test]
fn a_log_probe_reads_the_containers_output() {
    if !docker_ready() {
        return;
    }
    let world = World::new();
    let mut db = app("db", "sleep 1; echo \"ready $MODE\"; exec sleep 60");
    db.processes[0].ready = Some(Probe::new(ProbeCheck::log(format!("^ready {MODE}$"))));
    let plan = world.plan(vec![db]);

    let began = Instant::now();
    let report = world.up(&plan);

    assert_eq!(outcome(&report, "db"), &AppOutcome::Started, "{report:?}");
    assert!(began.elapsed() >= Duration::from_secs(1));
    world.down();
}

#[test]
fn a_tcp_probe_waits_for_a_listener_inside_the_container_and_not_for_dockers_proxy() {
    if !docker_ready() {
        return;
    }
    let mut world = World::new();
    let (sender, told) = std::sync::mpsc::channel();
    let notice = WaitNotice::new(Duration::from_secs(1), move |wait| {
        sender.send(wait.app.to_string()).unwrap();
    });
    world.phase = world.phase.clone().with_wait_notice(notice);
    let (port, holder) = free_port();
    let mut web = app("web", "sleep 4; exec nc -lk -p 8080 -e cat");
    web.ports.insert("http".parse().unwrap(), port);
    web.processes[0]
        .publish
        .insert("http".parse().unwrap(), NonZeroU16::new(8080).unwrap());
    // A fixed container port, published to the workspace's host port, with
    // the 60-second attempt timeout that mxv's manifests use.
    let mut probe = Probe::new(ProbeCheck::tcp("http".parse().unwrap()));
    probe.timeout = Duration::from_secs(60);
    web.processes[0].ready = Some(probe);
    let plan = world.plan(vec![web]);

    drop(holder);
    let began = Instant::now();
    let report = world.up(&plan);

    assert_eq!(outcome(&report, "web"), &AppOutcome::Started, "{report:?}");
    assert!(
        began.elapsed() >= Duration::from_secs(3),
        "{:?}",
        began.elapsed()
    );
    assert_eq!(told.try_iter().collect::<Vec<_>>(), ["web"]);
    world.down();
}

#[test]
fn a_container_that_crashes_in_a_restart_loop_fails_to_start_as_exited() {
    if !docker_ready() {
        return;
    }
    let world = World::new();
    let mut db = app("db", "echo crashing; exit 3");
    db.processes[0].restart = Restart::on_failure(RestartLimits::default());
    db.processes[0].ready = Some(Probe::new(ProbeCheck::command(vec!["false".to_owned()])));
    db.processes[0].ready_timeout = Duration::from_secs(300);
    let plan = world.plan(vec![db]);

    let report = world.up(&plan);

    // Without the restart check, the wait would last until the test's
    // 60-second ready deadline, and the start would be uncertain. A start
    // that failed because the container exited shows that the restart
    // loop ended the wait.
    let reported = outcome(&report, "db");
    assert!(
        matches!(
            reported,
            AppOutcome::Failed {
                problem: StartProblem::Exited { .. },
                ..
            }
        ),
        "{reported:?}"
    );
}

#[test]
fn a_published_port_that_something_holds_fails_the_start_before_docker_runs() {
    if !docker_ready() {
        return;
    }
    let world = World::new();
    let holder = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0))).unwrap();
    let port = NonZeroU16::new(holder.local_addr().unwrap().port()).unwrap();
    let mut web = app("web", "exec sleep 60");
    web.ports.insert("http".parse().unwrap(), port);
    web.processes[0]
        .publish
        .insert("http".parse().unwrap(), NonZeroU16::new(8080).unwrap());
    let plan = world.plan(vec![web]);

    let report = world.up(&plan);

    assert!(
        matches!(
            outcome(&report, "web"),
            AppOutcome::Failed { problem: StartProblem::PortTaken { port, .. }, .. } if port.as_str() == "http"
        ),
        "{report:?}"
    );
    drop(holder);
}

#[test]
fn restart_replaces_the_container_with_a_new_one() {
    if !docker_ready() {
        return;
    }
    let world = World::new();
    let plan = world.plan(vec![app("db", "exec sleep 60")]);
    world.up(&plan);
    let first = world.container("db", "server").unwrap();

    let report = world
        .phase
        .restart(
            &plan,
            &Selection::All,
            &Mode,
            start_deadline(),
            &Cancel::new(),
        )
        .unwrap();

    assert_eq!(outcome(&report, "db"), &AppOutcome::Restarted, "{report:?}");
    let second = world.container("db", "server").unwrap();
    assert_ne!(first, second);
    assert!(docker(&["container", "inspect", &first]).is_none());
    world.down();
}

#[test]
fn up_leaves_a_running_container_of_the_same_plan_alone_and_replaces_a_stopped_or_changed_one() {
    if !docker_ready() {
        return;
    }
    let world = World::new();
    let plan = world.plan(vec![app("db", "exec sleep 60")]);
    world.up(&plan);
    let first = world.container("db", "server").unwrap();

    let report = world.up(&plan);

    assert_eq!(
        outcome(&report, "db"),
        &AppOutcome::AlreadyRunning,
        "{report:?}"
    );
    assert_eq!(world.container("db", "server").unwrap(), first);

    docker(&["stop", "--time", "0", "--", &first]).unwrap();
    let report = world.up(&plan);

    assert_eq!(outcome(&report, "db"), &AppOutcome::Restarted, "{report:?}");
    let second = world.container("db", "server").unwrap();
    assert_ne!(first, second);
    assert!(docker(&["container", "inspect", &first]).is_none());

    let changed = world.plan(vec![app("db", "exec sleep 61")]);
    let report = world.up(&changed);

    assert_eq!(outcome(&report, "db"), &AppOutcome::Restarted, "{report:?}");
    let third = world.container("db", "server").unwrap();
    assert_ne!(second, third);
    assert!(docker(&["container", "inspect", &second]).is_none());
    world.down();
}

/// Returns what `docker logs --timestamps` prints for `text` at the
/// nanosecond `at` of a fixed second.
#[test]
fn a_container_failure_reaches_phase_as_a_docker_error_with_its_cause_and_its_text() {
    use super::ContainerError;
    use crate::error::PhaseError;
    use crate::record::docker::{DockerCause, DockerError, DockerKind};

    let cases = [
        (
            ContainerError::Missing {
                source: std::io::Error::from(std::io::ErrorKind::NotFound),
            },
            true,
            DockerCause::DockerMissing,
        ),
        (
            ContainerError::Unavailable {
                message: "Cannot connect".to_owned(),
                docker_line: None,
            },
            true,
            DockerCause::DaemonUnavailable,
        ),
        (
            ContainerError::ComposeMissing {
                message: "unknown command".to_owned(),
            },
            false,
            DockerCause::ComposeMissing,
        ),
        (
            ContainerError::NoAddressPool {
                message: "all predefined address pools have been fully subnetted".to_owned(),
                docker_line: None,
            },
            false,
            DockerCause::NoAddressPool,
        ),
        (
            ContainerError::failed("pull", None, "manifest unknown").in_pull(),
            false,
            DockerCause::PullFailed,
        ),
        (
            ContainerError::failed("compose up", Some("db"), "Error response from daemon: no"),
            false,
            DockerCause::Refused,
        ),
        (
            ContainerError::timed_out("stop", "docker did not finish within 3 seconds"),
            false,
            DockerCause::TimedOut,
        ),
        (
            ContainerError::Cancelled { operation: "pull" },
            false,
            DockerCause::Cancelled,
        ),
        (
            ContainerError::Foreign {
                kind: "container",
                name: "phase-db".to_owned(),
            },
            false,
            DockerCause::Foreign,
        ),
        (
            ContainerError::unexpected("scope check", None, "the scope does not match"),
            false,
            DockerCause::Unexpected,
        ),
    ];
    for (error, unavailable, cause) in cases {
        let text = error.to_string();
        let PhaseError::Docker { source } = super::docker_error(&error) else {
            panic!("{error:?}");
        };
        assert_eq!(source.cause(), cause, "{error:?}");
        let plain = if unavailable {
            DockerError::unavailable(text)
        } else {
            DockerError::refused(text)
        };
        let mut expected = plain.with_cause(cause);
        match &error {
            ContainerError::Failed {
                operation, service, ..
            } => expected = expected.during(operation, service.as_deref()),
            ContainerError::Cancelled { operation } => expected = expected.during(operation, None),
            ContainerError::Foreign { name, .. } => {
                expected = expected.about_foreign(DockerKind::Container, name);
            }
            ContainerError::Missing { .. }
            | ContainerError::ComposeMissing { .. }
            | ContainerError::NoAddressPool { .. }
            | ContainerError::Unavailable { .. }
            | ContainerError::Unreadable { .. } => {}
        }
        assert_eq!(source, expected, "{error:?}");
    }
}

#[test]
fn a_docker_error_names_the_operation_the_container_and_the_foreign_object() {
    use super::ContainerError;
    use crate::error::PhaseError;
    use crate::record::docker::DockerKind;

    let docker = |error: &ContainerError| {
        let found = super::docker_error(error);
        let PhaseError::Docker { source } = found else {
            panic!("{found:?}");
        };
        source
    };
    let up = docker(&ContainerError::failed(
        "compose up",
        Some("server"),
        "Error response from daemon: no",
    ));
    assert_eq!(up.operation(), Some("compose up"));
    assert_eq!(up.service(), Some("server"));
    assert_eq!(up.container_id(), None);
    assert_eq!(up.foreign(), None);

    let pull = docker(&ContainerError::Cancelled { operation: "pull" });
    assert_eq!(pull.operation(), Some("pull"));
    assert_eq!(pull.service(), None);

    let volume = docker(&ContainerError::Foreign {
        kind: "volume",
        name: "phase-0123456789abcdef.data".to_owned(),
    });
    let object = volume.foreign().unwrap();
    assert_eq!(object.kind(), DockerKind::Volume);
    assert_eq!(object.name(), "phase-0123456789abcdef.data");
    assert_eq!(volume.operation(), None);

    let missing = docker(&ContainerError::Missing {
        source: std::io::Error::from(std::io::ErrorKind::NotFound),
    });
    assert_eq!(missing.operation(), None);
    assert_eq!(missing.foreign(), None);
}

fn logged(at: u32, text: &str) -> String {
    format!("2026-11-05T10:00:00.{at:09}Z {text}\n")
}

/// Returns a log reader of a made-up container whose streams keep `cap`
/// bytes.
fn logs(cap: u64) -> super::DockerLogs {
    let mut logs = super::DockerLogs::new(
        crate::engine::container::names::ContainerId::new(&"a".repeat(64)).unwrap(),
    );
    logs.cap = cap;
    logs
}

#[test]
fn a_log_read_hands_each_line_over_once_in_time_order() {
    let mut reader = logs(1 << 20);
    let out = logged(1, "one") + &logged(3, "three");
    let err = logged(2, "two");
    assert_eq!(reader.after(&out, &err), ["one", "two", "three"]);
    // The next read, from the last line's time, gets that line again.
    let out = logged(3, "three") + &logged(4, "four");
    assert_eq!(reader.after(&out, ""), ["four"]);
}

#[test]
fn a_full_stream_holds_back_every_line_after_its_last_whole_line() {
    let out = logged(1, "one") + &logged(4, "four") + &logged(5, "fi");
    let cap = u64::try_from(out.len()).unwrap();
    let mut reader = logs(cap);
    let err = logged(2, "two") + &logged(6, "six");
    // stdout filled its cap, so `fi` may be cut and stdout lines after
    // `four` were not read; `six` waits for the next read.
    assert_eq!(reader.after(&out, &err), ["one", "two", "four"]);
    let mut reader2 = logs(1 << 20);
    reader2.since = reader.since.clone();
    let out = logged(4, "four") + &logged(5, "five");
    let err = logged(6, "six");
    assert_eq!(reader2.after(&out, &err), ["five", "six"]);
}

#[test]
fn a_line_longer_than_a_read_keeps_is_handed_over_cut_and_the_reads_move_past_it() {
    let long = logged(1, &"x".repeat(100));
    let cut = &long[..60];
    let mut reader = logs(60);
    let handed = reader.after(cut, "");
    assert_eq!(handed.len(), 1);
    assert!(handed[0].ends_with(super::CUT_LINE), "{handed:?}");
    assert_eq!(
        reader.since.as_ref().map(|(since, _)| since.as_str()),
        Some("2026-11-05T10:00:00.000000002Z")
    );
    assert_eq!(
        super::just_after("2026-11-05T10:00:00.000000999Z"),
        "2026-11-05T10:00:00.000001000Z"
    );
}

#[test]
fn a_refused_restart_policy_update_fails_only_a_container_that_still_runs() {
    use crate::engine::container::ContainerState;
    let refused = || {
        Err(crate::engine::container::ContainerError::failed(
            "update",
            Some("server"),
            "cannot update a stopped container",
        ))
    };
    let runs = |state: &ContainerState| state.runs();
    assert!(super::settled(refused(), Some(ContainerState::Running), runs).is_err());
    assert!(super::settled(refused(), Some(ContainerState::Paused), runs).is_err());
    for state in [
        ContainerState::Exited(1),
        ContainerState::Restarting,
        ContainerState::Created,
    ] {
        assert_eq!(
            super::settled(refused(), Some(state), runs).unwrap(),
            Some(state)
        );
    }
    assert_eq!(super::settled(refused(), None, runs).unwrap(), None);
    assert_eq!(
        super::settled(Ok(()), Some(ContainerState::Running), runs).unwrap(),
        Some(ContainerState::Running)
    );
}

#[test]
fn the_time_just_after_a_stamp_carries_into_the_seconds_and_the_date() {
    for (stamp, after) in [
        (
            "2026-11-05T10:00:59.999999999Z",
            "2026-11-05T10:01:00.000000000Z",
        ),
        (
            "2026-12-31T23:59:59.999999999Z",
            "2027-01-01T00:00:00.000000000Z",
        ),
        (
            "2028-02-28T23:59:59.999999999Z",
            "2028-02-29T00:00:00.000000000Z",
        ),
        (
            "2026-02-28T23:59:59.999999999Z",
            "2026-03-01T00:00:00.000000000Z",
        ),
        ("2026-11-05T10:00:00.5Z", "2026-11-05T10:00:00.500000001Z"),
    ] {
        assert_eq!(super::just_after(stamp), after, "{stamp}");
    }
    assert_eq!(super::just_after("not a time"), "not a time");
}

#[test]
fn a_read_moves_past_a_cut_line_even_when_another_line_shares_its_time() {
    let long = logged(1, &"x".repeat(100));
    let cut = &long[..60];
    let mut reader = logs(60);
    let handed = reader.after(cut, &logged(1, "beside"));
    assert_eq!(handed.len(), 2, "{handed:?}");
    assert_eq!(
        reader.since.as_ref().map(|(since, _)| since.as_str()),
        Some("2026-11-05T10:00:00.000000002Z")
    );
}

#[test]
fn a_container_runs_its_own_command_and_receives_its_literal_variables() {
    if !docker_ready() {
        return;
    }
    let world = World::new();
    let mut db = app("db", "echo overridden; exec sleep 60");
    db.processes[0].env.insert("SERVICES".to_owned());
    let plan = world.plan(vec![db]);

    let report = world.up(&plan);

    assert_eq!(outcome(&report, "db"), &AppOutcome::Started, "{report:?}");
    let id = world.container("db", "server").unwrap();
    let printed = docker(&["exec", "--", &id, "printenv", "SERVICES"]).unwrap();
    assert_eq!(printed.trim(), SERVICES);
    let command = docker(&[
        "container",
        "inspect",
        "--format",
        "{{json .Config.Cmd}}",
        &id,
    ])
    .unwrap();
    assert_eq!(
        command.trim(),
        r#"["sh","-c","echo overridden; exec sleep 60"]"#
    );
    let config = docker(&[
        "container",
        "inspect",
        "--format",
        "{{json .Config.Labels}}",
        &id,
    ])
    .unwrap();
    assert!(!config.contains(SERVICES), "{config}");
    world.down();
}

/// The value of `TOKEN` that [`Secrets`] gives first, a test value.
const TOKEN: &str = "test-token-3f9a2c71";

/// The value of `TOKEN` that [`Secrets`] gives after a rotation.
const ROTATED: &str = "test-token-rotated-b04e";

/// The value of `KEY` that [`Secrets`] gives, a test value.
const KEY: &str = "test-key-55d1e0";

/// An environment source that gives every process `MODE` and the secrets
/// `TOKEN` and `KEY`, whose values the test may change or leave out.
struct Secrets {
    values: std::sync::Mutex<SecretValues>,
}

impl Secrets {
    fn new(token: Option<&'static str>) -> Self {
        Self {
            values: std::sync::Mutex::new(SecretValues {
                token,
                key: Some(KEY),
            }),
        }
    }

    fn set(&self, values: SecretValues) {
        *self.values.lock().unwrap() = values;
    }
}

impl EnvironmentSource for Secrets {
    fn resolve(
        &self,
        _app: &AppName,
        _process: &ProcessName,
        _deadline: Instant,
    ) -> Result<Box<dyn AppliedEnvironment>, EnvironmentError> {
        Ok(Box::new(*self.values.lock().unwrap()))
    }
}

/// The environment that holds `MODE`, and `TOKEN` and `KEY` when they are
/// `Some`.
#[derive(Clone, Copy)]
struct SecretValues {
    token: Option<&'static str>,
    key: Option<&'static str>,
}

impl SecretValues {
    fn secret(&self, name: &str) -> Option<&'static str> {
        match name {
            "TOKEN" => self.token,
            "KEY" => self.key,
            _ => None,
        }
    }
}

impl AppliedEnvironment for SecretValues {
    fn names(&self) -> BTreeSet<String> {
        let mut names = BTreeSet::from(["MODE".to_owned()]);
        for name in ["TOKEN", "KEY"] {
            if self.secret(name).is_some() {
                names.insert(name.to_owned());
            }
        }
        names
    }

    fn expires_at(&self) -> Option<std::time::SystemTime> {
        None
    }

    fn digest(&self, key: &[u8; 32]) -> [u8; 32] {
        *key
    }

    fn apply_as(&self, command: &mut Command, reference: &dyn Fn(&str) -> Option<String>) {
        if let Some(name) = reference("MODE") {
            command.env(name, MODE);
        }
        for secret in ["TOKEN", "KEY"] {
            if let (Some(name), Some(value)) = (reference(secret), self.secret(secret)) {
                command.env(name, value);
            }
        }
    }

    fn write_value(&self, name: &str, out: &mut dyn std::io::Write) -> std::io::Result<()> {
        let value = if name == "MODE" {
            Some(MODE)
        } else {
            self.secret(name)
        };
        let value = value.ok_or(std::io::Error::from(std::io::ErrorKind::NotFound))?;
        out.write_all(value.as_bytes())
    }
}

impl World {
    fn up_with(&self, plan: &Plan, env: &dyn EnvironmentSource) -> Report {
        let ready = start_deadline();
        self.phase
            .up(
                plan,
                &Selection::All,
                env,
                UpDeadlines::new(ready, ready),
                &Cancel::new(),
            )
            .unwrap()
    }

    /// Returns the text of every file under the state directory, which
    /// holds the run record.
    fn state_text(&self) -> String {
        fn walk(dir: &std::path::Path, text: &mut String) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    walk(&path, text);
                } else {
                    text.push_str(&String::from_utf8_lossy(&std::fs::read(&path).unwrap()));
                }
            }
        }
        let mut text = String::new();
        walk(self.state.path(), &mut text);
        text
    }

    /// Returns the container runner of this workspace.
    fn runner(&self) -> super::ComposeRunner {
        super::ComposeRunner::new(
            self.state.path().to_path_buf(),
            Duration::ZERO,
            crate::engine::container::LabelPrefix::mxv(),
        )
    }

    /// Returns the inspection of the container of the first process of
    /// `app`.
    fn inspected(&self, app: &AppPlan) -> super::Inspected {
        let scope = self.runner().scope(&self.id, &app.name);
        let service = super::app::service(app, &app.processes[0].name).unwrap();
        super::inspect_named(&scope, &service).unwrap().unwrap()
    }

    /// Reports whether Docker has any container of this workspace.
    fn has_containers(&self) -> bool {
        let label = format!("label=mxv.workspace-id={}", self.id);
        let listed = docker(&["container", "ls", "--all", "--quiet", "--filter", &label]).unwrap();
        !listed.trim().is_empty()
    }
}

/// The script of a process that copies its secret files when it starts
/// and is then ready.
const COPY_SECRETS: &str = "cat /run/secrets/TOKEN > /tmp/seen && cat /run/secrets/KEY > /tmp/key && touch /tmp/ready; exec sleep 60";

/// Returns the container app `app` whose `server` runs `script`, receives
/// `MODE` and the secrets `TOKEN` and `KEY`, and is ready once
/// `/tmp/ready` exists.
fn secret_app_running(name: &str, script: &str) -> AppPlan {
    let mut app = app(name, script);
    for secret in ["TOKEN", "KEY"] {
        app.processes[0].env.insert(secret.to_owned());
        app.permissions
            .get_or_insert_default()
            .secrets
            .insert(secret.to_owned());
    }
    app.processes[0].ready = Some(Probe::new(ProbeCheck::command(vec![
        "test".to_owned(),
        "-e".to_owned(),
        "/tmp/ready".to_owned(),
    ])));
    app
}

/// Returns the container app `app` whose `server` runs as user 1000,
/// receives `MODE` and the secrets `TOKEN` and `KEY`, copies the secrets'
/// files when it starts, and is ready once it has.
fn secret_app(name: &str) -> AppPlan {
    let mut app = secret_app_running(name, COPY_SECRETS);
    app.container.user = Some("1000:1000".to_owned());
    app
}

/// Runs `docker compose config` on the compose file that `up` gives
/// `docker compose up` for `app` of `world`, with `env`'s values on the
/// child as `up` sets them, and returns the file and what it printed.
fn compose_config(world: &World, app: &AppPlan, env: &dyn AppliedEnvironment) -> String {
    use std::io::Write as _;
    use std::process::Stdio;
    let scope = world.runner().scope(&world.id, &app.name);
    let image = super::objects::image_config(IMAGE).unwrap();
    let file = super::app::compose_file(&scope, app, Some(&image)).unwrap();
    let process = &app.processes[0].name;
    #[expect(
        clippy::disallowed_methods,
        reason = "the test asks the real docker compose how it reads the file"
    )]
    let mut command = Command::new("docker");
    command
        .args(["compose", "--project-name", scope.project().as_str()])
        .args(["--project-directory", &world.state.path().to_string_lossy()])
        .args(["--env-file", "/dev/null", "--file", "-", "config"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    env.apply_as(&mut command, &|name| {
        super::app::reference(app, process, name)
    });
    #[expect(
        clippy::disallowed_methods,
        reason = "the test asks the real docker compose how it reads the file"
    )]
    let mut child = command.spawn().unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(file.to_string().as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "{output:?}");
    let mut printed = file.to_string();
    printed.push_str(&String::from_utf8_lossy(&output.stdout));
    printed
}

#[test]
fn a_container_reads_its_secret_from_a_tmpfs_file_and_the_value_appears_nowhere_else() {
    if !docker_ready() {
        return;
    }
    let world = World::new();
    let db = secret_app("db");
    let plan = world.plan(vec![db.clone()]);
    let env = Secrets::new(Some(TOKEN));

    let report = world.up_with(&plan, &env);

    assert_eq!(outcome(&report, "db"), &AppOutcome::Started, "{report:?}");
    assert!(!format!("{report:?}").contains(TOKEN));
    let id = world.container("db", "server").unwrap();
    // The app read the files when it started, so the wrapper waited.
    let seen = docker(&["exec", "--", &id, "cat", "/tmp/seen"]).unwrap();
    assert_eq!(seen, TOKEN);
    let key = docker(&["exec", "--", &id, "cat", "/tmp/key"]).unwrap();
    assert_eq!(key, KEY);
    let listed = docker(&["exec", "--", &id, "ls", "-lan", "/run/secrets"]).unwrap();
    assert!(
        listed
            .lines()
            .any(|line| line.starts_with("drwx------")
                && line.split_whitespace().nth(2) == Some("1000")),
        "{listed}"
    );
    assert!(
        listed.lines().any(|line| line.starts_with("-r--------")
            && line.ends_with(" TOKEN")
            && line.split_whitespace().nth(2) == Some("1000")),
        "{listed}"
    );
    assert!(!listed.contains(".new"), "{listed}");
    let mounts = docker(&["exec", "--", &id, "cat", "/proc/mounts"]).unwrap();
    assert!(
        mounts
            .lines()
            .any(|line| line.starts_with("tmpfs /run/secrets tmpfs")),
        "{mounts}"
    );
    let environment = docker(&["exec", "--", &id, "env"]).unwrap();
    assert!(!environment.contains(TOKEN), "{environment}");
    let inspected = docker(&["container", "inspect", &id]).unwrap();
    assert!(!inspected.contains(TOKEN), "{inspected}");
    assert!(!inspected.contains(KEY), "{inspected}");
    assert!(inspected.contains("mxv.workspace-id"));
    let policy = docker(&[
        "container",
        "inspect",
        "--format",
        "{{.HostConfig.RestartPolicy.Name}}",
        &id,
    ])
    .unwrap();
    assert_eq!(policy.trim(), "no");
    let config = compose_config(
        &world,
        &db,
        &SecretValues {
            token: Some(TOKEN),
            key: Some(KEY),
        },
    );
    assert!(config.contains("/run/secrets"), "{config}");
    assert!(!config.contains(TOKEN), "{config}");
    let state = world.state_text();
    assert!(state.contains(&id));
    assert!(!state.contains(TOKEN));
    world.down();
}

#[test]
fn a_secret_is_in_no_argument_list_or_environment_inside_the_container_while_it_is_written() {
    if !docker_ready() {
        return;
    }
    let world = World::new();
    let db = secret_app("db");
    let plan = world.plan(vec![db.clone()]);
    let report = world.up_with(&plan, &Secrets::new(Some(TOKEN)));
    assert_eq!(outcome(&report, "db"), &AppOutcome::Started, "{report:?}");
    let id = world.container("db", "server").unwrap();
    let inspected = world.inspected(&db);
    let _pause = super::super::command::FeedPause::set(100);
    // The write's docker receives only these variables, as a host program
    // that sets `Phase::with_docker_environment` gives them.
    #[expect(
        clippy::disallowed_methods,
        reason = "the test stands in for the host program, which reads its environment in main"
    )]
    let docker_environment: std::collections::BTreeMap<String, String> = std::env::vars()
        .filter(|(name, _)| name == "PATH" || name == "HOME" || name.starts_with("DOCKER_"))
        .collect();
    let writer = std::thread::spawn(move || {
        let values = SecretValues {
            token: Some(ROTATED),
            key: Some(KEY),
        };
        super::write_secrets(
            &inspected,
            super::Delivery {
                values: super::secret_values(&db, &db.processes[0], &values).unwrap(),
                removed: Vec::new(),
                owner: "1000:1000",
                docker_environment: Some(&docker_environment),
                starting: false,
            },
            (Instant::now() + Duration::from_secs(60), &Cancel::new()),
        )
    });
    let scan = "for p in /proc/[0-9]*; do tr '\\0' ' ' < $p/cmdline; echo; tr '\\0' ' ' < $p/environ; echo; done 2>/dev/null";
    let mut caught = false;
    while !writer.is_finished() {
        let seen =
            docker(&["exec", "--user", "0", "--", &id, "sh", "-c", scan]).unwrap_or_default();
        assert!(!seen.contains(ROTATED), "{seen}");
        assert!(!seen.contains(KEY), "{seen}");
        caught |= seen.contains("phase-secret-stage");
    }

    writer.join().unwrap().unwrap();
    assert!(caught, "no scan ran while a secret was staged");
    let read = docker(&["exec", "--", &id, "cat", "/run/secrets/TOKEN"]).unwrap();
    assert_eq!(read, ROTATED);
    world.down();
}

#[test]
fn writing_secrets_again_replaces_their_files_in_the_running_container_without_a_restart() {
    if !docker_ready() {
        return;
    }
    let world = World::new();
    let db = secret_app("db");
    let plan = world.plan(vec![db.clone()]);
    let env = Secrets::new(Some(TOKEN));
    let report = world.up_with(&plan, &env);
    assert_eq!(outcome(&report, "db"), &AppOutcome::Started, "{report:?}");
    let id = world.container("db", "server").unwrap();
    let started = docker(&[
        "container",
        "inspect",
        "--format",
        "{{.State.StartedAt}}",
        &id,
    ]);
    env.set(SecretValues {
        token: Some(ROTATED),
        key: Some(KEY),
    });
    let fresh = env
        .resolve(&db.name, &db.processes[0].name, Instant::now())
        .unwrap();

    super::write_secrets(
        &world.inspected(&db),
        super::Delivery {
            values: super::secret_values(&db, &db.processes[0], fresh.as_ref()).unwrap(),
            removed: Vec::new(),
            owner: "1000:1000",
            docker_environment: None,
            starting: false,
        },
        (Instant::now() + Duration::from_secs(30), &Cancel::new()),
    )
    .unwrap();

    let read = docker(&["exec", "--", &id, "cat", "/run/secrets/TOKEN"]).unwrap();
    assert_eq!(read, ROTATED);
    let listed = docker(&["exec", "--", &id, "ls", "-a", "/run/secrets"]).unwrap();
    assert_eq!(
        listed.split_whitespace().collect::<Vec<_>>(),
        [".", "..", "KEY", "TOKEN"]
    );
    assert_eq!(
        docker(&[
            "container",
            "inspect",
            "--format",
            "{{.State.StartedAt}}",
            &id
        ]),
        started
    );
    assert_eq!(
        world.container("db", "server").as_deref(),
        Some(id.as_str())
    );
    world.down();
}

#[test]
fn a_rotation_that_fails_on_one_secret_leaves_every_old_file_in_place() {
    if !docker_ready() {
        return;
    }
    let world = World::new();
    let db = secret_app("db");
    let plan = world.plan(vec![db.clone()]);
    let report = world.up_with(&plan, &Secrets::new(Some(TOKEN)));
    assert_eq!(outcome(&report, "db"), &AppOutcome::Started, "{report:?}");
    let id = world.container("db", "server").unwrap();

    // `KEY` is staged first, and the feed of `TOKEN` is cut short.
    let values = SecretValues {
        token: Some(ROTATED),
        key: Some("test-key-rotated"),
    };
    let failed = super::write_secrets(
        &world.inspected(&db),
        super::Delivery {
            values: vec![
                (
                    "KEY".to_owned(),
                    super::SecretBytes::of(&values, "KEY").unwrap(),
                ),
                (
                    "TOKEN".to_owned(),
                    super::SecretBytes::of(&values, "TOKEN").unwrap().cut(4),
                ),
            ],
            removed: Vec::new(),
            owner: "1000:1000",
            docker_environment: None,
            starting: false,
        },
        (Instant::now() + Duration::from_secs(30), &Cancel::new()),
    );

    let error = failed.unwrap_err().to_string();
    assert!(error.contains("the secret TOKEN arrived with"), "{error}");
    holds_no_value(&error);
    let key = docker(&["exec", "--", &id, "cat", "/run/secrets/KEY"]).unwrap();
    assert_eq!(key, KEY);
    let token = docker(&["exec", "--", &id, "cat", "/run/secrets/TOKEN"]).unwrap();
    assert_eq!(token, TOKEN);
    let listed = docker(&["exec", "--", &id, "ls", "-a", "/run/secrets"]).unwrap();
    assert!(!listed.contains(".new"), "{listed}");
    world.down();
}

#[test]
fn a_secret_feed_cut_short_fails_and_leaves_no_staged_file() {
    if !docker_ready() {
        return;
    }
    let world = World::new();
    let db = secret_app("db");
    let plan = world.plan(vec![db.clone()]);
    let report = world.up_with(&plan, &Secrets::new(Some(TOKEN)));
    assert_eq!(outcome(&report, "db"), &AppOutcome::Started, "{report:?}");
    let id = world.container("db", "server").unwrap();
    let values = SecretValues {
        token: Some(ROTATED),
        key: Some(KEY),
    };
    let bytes = super::SecretBytes::of(&values, "TOKEN").unwrap().cut(4);

    let finished = super::super::command::write_secret(
        &super::secrets::stage(&id, "TOKEN", "1000:1000"),
        bytes,
        None,
        (Duration::from_secs(30), &Cancel::new()),
    )
    .unwrap();

    assert_eq!(finished.code(), Some(super::secrets::SHORT_FEED));
    let listed = docker(&["exec", "--", &id, "ls", "-a", "/run/secrets"]).unwrap();
    assert!(!listed.contains(".new"), "{listed}");
    let token = docker(&["exec", "--", &id, "cat", "/run/secrets/TOKEN"]).unwrap();
    assert_eq!(token, TOKEN);
    world.down();
}

#[test]
fn a_required_secret_without_a_value_fails_the_start_before_a_container_exists() {
    if !docker_ready() {
        return;
    }
    let world = World::new();
    let plan = world.plan(vec![secret_app("db")]);

    let report = world.up_with(&plan, &Secrets::new(None));

    let reported = outcome(&report, "db");
    let AppOutcome::Errored { code, .. } = reported else {
        panic!("{reported:?}");
    };
    assert_eq!(code, "phase::environment");
    assert!(!world.has_containers());
}

#[test]
fn a_container_whose_secret_files_would_belong_to_root_is_refused_before_it_is_created() {
    if !docker_ready() {
        return;
    }
    let world = World::new();
    let plan = world.plan(vec![secret_app_running("db", COPY_SECRETS)]);

    let report = world.up_with(&plan, &Secrets::new(Some(TOKEN)));

    let reported = outcome(&report, "db");
    let AppOutcome::Errored { code, message, .. } = reported else {
        panic!("{reported:?}");
    };
    assert_eq!(code, "phase::container::secret_owner_unknown");
    assert!(message.contains("secret_owner"), "{message}");
    assert!(message.contains("secret_delivery"), "{message}");
    assert!(!world.has_containers());
}

#[test]
fn an_app_that_starts_as_root_and_drops_to_its_secret_owner_reads_its_files() {
    if !docker_ready() {
        return;
    }
    let world = World::new();
    let mut db = secret_app_running(
        "db",
        "echo 'app:x:1000:1000::/tmp:/bin/sh' >> /etc/passwd && su -s /bin/sh app -c 'id -u > /tmp/reader; cat /run/secrets/TOKEN > /tmp/seen' && touch /tmp/ready; exec sleep 60",
    );
    db.processes[0].secret_owner = Some("1000:1000".to_owned());
    let plan = world.plan(vec![db]);

    let report = world.up_with(&plan, &Secrets::new(Some(TOKEN)));

    assert_eq!(outcome(&report, "db"), &AppOutcome::Started, "{report:?}");
    let id = world.container("db", "server").unwrap();
    let seen = docker(&["exec", "--", &id, "cat", "/tmp/seen"]).unwrap();
    assert_eq!(seen, TOKEN);
    let reader = docker(&["exec", "--", &id, "cat", "/tmp/reader"]).unwrap();
    assert_eq!(reader.trim(), "1000");
    world.down();
}

#[test]
fn a_container_that_opts_into_environment_secrets_receives_them_as_variables() {
    if !docker_ready() {
        return;
    }
    let world = World::new();
    let mut db = app("db", "exec sleep 60");
    db.processes[0].env.insert("TOKEN".to_owned());
    db.permissions
        .get_or_insert_default()
        .secrets
        .insert("TOKEN".to_owned());
    db.processes[0].secret_delivery = crate::plan::SecretDelivery::Env;
    let plan = world.plan(vec![db]);

    let report = world.up_with(&plan, &Secrets::new(Some(TOKEN)));

    assert_eq!(outcome(&report, "db"), &AppOutcome::Started, "{report:?}");
    let id = world.container("db", "server").unwrap();
    let printed = docker(&["exec", "--", &id, "printenv", "TOKEN"]).unwrap();
    assert_eq!(printed.trim(), TOKEN);
    let mounts = docker(&["exec", "--", &id, "cat", "/proc/mounts"]).unwrap();
    assert!(!mounts.contains("/run/secrets"), "{mounts}");
    world.down();
}

/// An image that a test builds from busybox and removes when it ends.
struct BuiltImage {
    tag: String,
}

impl BuiltImage {
    /// Builds `dockerfile` into an image with a tag of its own, or returns
    /// `None` when the build fails, such as on a machine whose builder
    /// cannot reach the base image.
    fn build(dockerfile: &str) -> Option<Self> {
        use std::io::Write as _;
        use std::process::Stdio;
        let tag = format!("phase-test-{}:test", crate::random::hex_id().unwrap());
        #[expect(
            clippy::disallowed_methods,
            reason = "the test builds an image of its own in a real docker daemon"
        )]
        let mut child = Command::new("docker")
            .args(["build", "--quiet", "--tag", &tag, "-"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .ok()?;
        child.stdin.take()?.write_all(dockerfile.as_bytes()).ok()?;
        let output = child.wait_with_output().ok()?;
        if !output.status.success() {
            println!(
                "skipping: the image did not build: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            return None;
        }
        Some(Self { tag })
    }
}

impl Drop for BuiltImage {
    fn drop(&mut self) {
        let _ = docker(&["image", "rm", "--force", &self.tag]);
    }
}

/// Returns the container app `name` that runs `image` with the plan's
/// command `run`, receives `TOKEN` and `KEY` as files owned by user 1000,
/// and is ready once `/tmp/ready` exists.
fn built_app(name: &str, image: &BuiltImage, run: Vec<String>) -> AppPlan {
    let mut app = secret_app_running(name, "");
    app.source = Source::image(image.tag.parse().unwrap());
    app.processes[0].run = run;
    app.processes[0].secret_owner = Some("1000:1000".to_owned());
    app
}

#[test]
fn the_wrapper_runs_an_exec_form_entrypoint_with_the_images_command_or_the_plans() {
    if !docker_ready() {
        return;
    }
    let Some(image) = BuiltImage::build(&format!(
        "FROM {IMAGE}\nENTRYPOINT [\"/bin/sh\", \"-c\", \"echo \\\"$@\\\" > /tmp/args; cat /run/secrets/TOKEN > /tmp/seen; touch /tmp/ready; exec sleep 60\", \"entry\"]\nCMD [\"from\", \"image\"]\n"
    )) else {
        return;
    };
    let world = World::new();
    let plan = world.plan(vec![
        built_app("own", &image, Vec::new()),
        built_app(
            "planned",
            &image,
            vec!["from".to_owned(), "plan".to_owned()],
        ),
    ]);

    let report = world.up_with(&plan, &Secrets::new(Some(TOKEN)));

    for (app, args) in [("own", "from image"), ("planned", "from plan")] {
        assert_eq!(outcome(&report, app), &AppOutcome::Started, "{report:?}");
        let id = world.container(app, "server").unwrap();
        let printed = docker(&["exec", "--", &id, "cat", "/tmp/args"]).unwrap();
        assert_eq!(printed.trim(), args);
        let seen = docker(&["exec", "--", &id, "cat", "/tmp/seen"]).unwrap();
        assert_eq!(seen, TOKEN);
    }
    world.down();
}

#[test]
fn the_wrapper_runs_a_shell_form_entrypoint() {
    if !docker_ready() {
        return;
    }
    let Some(image) = BuiltImage::build(&format!(
        "FROM {IMAGE}\nENTRYPOINT cat /run/secrets/TOKEN > /tmp/seen; touch /tmp/ready; exec sleep 60\n"
    )) else {
        return;
    };
    let world = World::new();
    let plan = world.plan(vec![built_app("db", &image, Vec::new())]);

    let report = world.up_with(&plan, &Secrets::new(Some(TOKEN)));

    assert_eq!(outcome(&report, "db"), &AppOutcome::Started, "{report:?}");
    let id = world.container("db", "server").unwrap();
    let seen = docker(&["exec", "--", &id, "cat", "/tmp/seen"]).unwrap();
    assert_eq!(seen, TOKEN);
    world.down();
}

#[test]
fn an_image_without_bin_sh_fails_its_start_with_a_pointer_to_environment_secrets() {
    if !docker_ready() {
        return;
    }
    let Some(image) = BuiltImage::build(&format!(
        "FROM {IMAGE}\nRUN [\"/bin/busybox\", \"rm\", \"/bin/sh\"]\n"
    )) else {
        return;
    };
    let world = World::new();
    let plan = world.plan(vec![built_app(
        "db",
        &image,
        vec!["sleep".to_owned(), "60".to_owned()],
    )]);

    let report = world.up_with(&plan, &Secrets::new(Some(TOKEN)));

    let reported = outcome(&report, "db");
    let AppOutcome::Errored { message, .. } = reported else {
        panic!("{reported:?}");
    };
    assert!(message.contains("/bin/sh"), "{message}");
    assert!(message.contains("secret_delivery"), "{message}");
    assert!(!world.has_containers());
}

#[test]
fn an_image_without_sleep_fails_its_start_with_status_70_in_phases_own_words() {
    if !docker_ready() {
        return;
    }
    let Some(image) = BuiltImage::build(&format!(
        "FROM {IMAGE}\nRUN [\"/bin/busybox\", \"rm\", \"/bin/sleep\"]\n"
    )) else {
        return;
    };
    let world = World::new();
    let plan = world.plan(vec![built_app(
        "db",
        &image,
        vec!["cat".to_owned(), "/dev/zero".to_owned()],
    )]);

    let report = world.up_with(&plan, &Secrets::new(Some(TOKEN)));

    let reported = outcome(&report, "db");
    let AppOutcome::Errored { message, .. } = reported else {
        panic!("{reported:?}");
    };
    assert!(message.contains("status 70"), "{message}");
    assert!(
        message.contains("gave up waiting for the secret files KEY, TOKEN"),
        "{message}"
    );
    assert!(message.contains("has no sleep program"), "{message}");
    assert!(!world.has_containers());
}

/// An environment source whose environment names `MODE`, `TOKEN` and
/// `KEY`, and keeps the default `write_value`, which cannot write a value.
struct Unwritable;

impl EnvironmentSource for Unwritable {
    fn resolve(
        &self,
        _app: &AppName,
        _process: &ProcessName,
        _deadline: Instant,
    ) -> Result<Box<dyn AppliedEnvironment>, EnvironmentError> {
        Ok(Box::new(Unwritable))
    }
}

impl AppliedEnvironment for Unwritable {
    fn names(&self) -> BTreeSet<String> {
        ["MODE", "TOKEN", "KEY"].map(str::to_owned).into()
    }

    fn expires_at(&self) -> Option<std::time::SystemTime> {
        None
    }

    fn digest(&self, key: &[u8; 32]) -> [u8; 32] {
        *key
    }

    fn apply_as(&self, command: &mut Command, reference: &dyn Fn(&str) -> Option<String>) {
        if let Some(name) = reference("MODE") {
            command.env(name, MODE);
        }
    }
}

#[test]
fn an_environment_that_cannot_write_a_secret_leaves_the_running_container_in_place() {
    if !docker_ready() {
        return;
    }
    let world = World::new();
    let db = secret_app("db");
    let report = world.up_with(&world.plan(vec![db.clone()]), &Secrets::new(Some(TOKEN)));
    assert_eq!(outcome(&report, "db"), &AppOutcome::Started, "{report:?}");
    let first = world.container("db", "server").unwrap();
    let mut changed = db;
    changed.processes[0].run[2] = format!("{COPY_SECRETS} # changed");

    // `Unwritable`'s environment names every variable and keeps the
    // default `write_value`, which cannot write a value.
    let report = world.up_with(&world.plan(vec![changed]), &Unwritable);

    let reported = outcome(&report, "db");
    let AppOutcome::Errored { message, .. } = reported else {
        panic!("{reported:?}");
    };
    assert!(message.contains("cannot write the value"), "{message}");
    assert!(message.contains("secret_delivery"), "{message}");
    let state = docker(&[
        "container",
        "inspect",
        "--format",
        "{{.State.Status}}",
        &first,
    ]);
    assert_eq!(state.as_deref().map(str::trim), Some("running"));
    assert_eq!(
        world.container("db", "server").as_deref(),
        Some(first.as_str())
    );
    world.down();
}

/// Reports whether a `phase-secret-stage` exec of the container `id` is
/// left, on the host or inside the container.
fn stage_left(id: &str) -> (bool, bool) {
    let host = docker_free_ps()
        .lines()
        .any(|line| line.contains("phase-secret-stage") && line.contains(id));
    let inside = docker(&["exec", "--user", "0", "--", id, "ps", "-o", "args"])
        .unwrap_or_default()
        .contains("phase-secret-stage");
    (host, inside)
}

/// Returns the command line of every process on the host.
fn docker_free_ps() -> String {
    #[expect(
        clippy::disallowed_methods,
        reason = "the test lists the host's processes to find a docker exec that phase left"
    )]
    let output = Command::new("ps")
        .args(["-A", "-ww", "-o", "command="])
        .output()
        .unwrap();
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// Waits up to ten seconds until no `phase-secret-stage` exec of the
/// container `id` is left, and returns what is still left.
fn stage_gone(id: &str) -> (bool, bool) {
    let began = Instant::now();
    loop {
        let left = stage_left(id);
        if left == (false, false) || began.elapsed() > Duration::from_secs(10) {
            return left;
        }
        crate::clock::pause(Duration::from_millis(200));
    }
}

/// Starts the secret app of `world` and returns its container's id and a
/// slow write of its `TOKEN`'s arguments and bytes.
fn slow_write(world: &World) -> (String, Vec<String>, super::SecretBytes) {
    let db = secret_app("db");
    let report = world.up_with(&world.plan(vec![db]), &Secrets::new(Some(TOKEN)));
    assert_eq!(outcome(&report, "db"), &AppOutcome::Started, "{report:?}");
    let id = world.container("db", "server").unwrap();
    let values = SecretValues {
        token: Some(ROTATED),
        key: Some(KEY),
    };
    let bytes = super::SecretBytes::of(&values, "TOKEN").unwrap();
    let args = super::secrets::stage(&id, "TOKEN", "1000:1000");
    (id, args, bytes)
}

#[test]
fn a_secret_write_that_misses_its_deadline_fails_and_leaves_no_exec() {
    if !docker_ready() {
        return;
    }
    let world = World::new();
    let (id, args, bytes) = slow_write(&world);
    let _pause = super::super::command::FeedPause::set(1000);
    let began = Instant::now();

    let written = super::super::command::write_secret(
        &args,
        bytes,
        None,
        (Duration::from_secs(1), &Cancel::new()),
    );

    assert!(
        matches!(&written, Err(super::ContainerError::Failed { message, .. }) if message.contains("did not finish within 1 seconds")),
        "{:?}",
        written.as_ref().err()
    );
    assert!(
        began.elapsed() < Duration::from_secs(4),
        "{:?}",
        began.elapsed()
    );
    assert_eq!(stage_gone(&id), (false, false));
    let token = docker(&["exec", "--", &id, "cat", "/run/secrets/TOKEN"]).unwrap();
    assert_eq!(token, TOKEN);
    world.down();
}

#[test]
fn a_cancelled_secret_write_stops_and_leaves_no_exec() {
    if !docker_ready() {
        return;
    }
    let world = World::new();
    let (id, args, bytes) = slow_write(&world);
    let _pause = super::super::command::FeedPause::set(1000);
    let cancel = std::sync::Arc::new(Cancel::new());
    let flag = std::sync::Arc::clone(&cancel);
    let canceller = std::thread::spawn(move || {
        crate::clock::pause(Duration::from_millis(1500));
        flag.cancel();
    });
    let began = Instant::now();

    let written =
        super::super::command::write_secret(&args, bytes, None, (Duration::from_secs(60), &cancel));

    canceller.join().unwrap();
    assert!(
        matches!(&written, Err(super::ContainerError::Cancelled { .. })),
        "{:?}",
        written.as_ref().err()
    );
    assert!(
        began.elapsed() < Duration::from_secs(5),
        "{:?}",
        began.elapsed()
    );
    assert_eq!(stage_gone(&id), (false, false));
    let token = docker(&["exec", "--", &id, "cat", "/run/secrets/TOKEN"]).unwrap();
    assert_eq!(token, TOKEN);
    world.down();
}

/// The Dockerfile of an image that declares `VOLUME /data`, so docker
/// gives each of its containers an anonymous volume at `/data`.
fn volume_dockerfile() -> String {
    format!("FROM {IMAGE}\nVOLUME /data\n")
}

/// Returns the app `name` whose `server` runs `image`, with the plan's
/// named volume `keep` at `/keep`, and is ready once `/tmp/ready` exists.
/// Its script writes the line of its mount table that holds `/data` into
/// `/keep/data-mount`, so a test can learn the anonymous volume's name
/// after the container is gone.
fn volume_app(name: &str, image: &BuiltImage) -> AppPlan {
    let mut app = app(
        name,
        "grep ' /data ' /proc/self/mountinfo > /keep/data-mount && touch /tmp/ready; exec sleep 60",
    );
    app.source = Source::image(image.tag.parse().unwrap());
    app.processes[0]
        .volumes
        .insert("keep".parse().unwrap(), PathBuf::from("/keep"));
    app.processes[0].ready = Some(Probe::new(ProbeCheck::command(vec![
        "test".to_owned(),
        "-e".to_owned(),
        "/tmp/ready".to_owned(),
    ])));
    app
}

/// Returns the name of the volume that the container `id` mounts at
/// `path`.
fn volume_at(id: &str, path: &str) -> Option<String> {
    let printed = docker(&[
        "container",
        "inspect",
        "--format",
        "{{range .Mounts}}{{if eq .Type \"volume\"}}{{.Destination}} {{.Name}}\n{{end}}{{end}}",
        "--",
        id,
    ])?;
    printed
        .lines()
        .find_map(|line| line.strip_prefix(path)?.strip_prefix(' '))
        .map(str::to_owned)
}

/// Reports whether docker has the volume `name`.
fn volume_exists(name: &str) -> bool {
    docker(&["volume", "inspect", "--", name]).is_some()
}

/// Volumes that a test removes when it ends, so a test that fails leaves
/// none behind.
struct Leftovers(Vec<String>);

impl Drop for Leftovers {
    fn drop(&mut self) {
        for name in &self.0 {
            let _ = docker(&["volume", "rm", "--force", "--", name]);
        }
    }
}

#[test]
fn down_removes_the_anonymous_volume_of_an_images_volume_path_and_keeps_the_named_volume() {
    if !docker_ready() {
        return;
    }
    let Some(image) = BuiltImage::build(&volume_dockerfile()) else {
        return;
    };
    let world = World::new();
    let plan = world.plan(vec![volume_app("db", &image)]);
    let report = world.up(&plan);
    assert_eq!(outcome(&report, "db"), &AppOutcome::Started, "{report:?}");
    let id = world.container("db", "server").unwrap();
    let anonymous = volume_at(&id, "/data").unwrap();
    let named = volume_at(&id, "/keep").unwrap();
    let _leftovers = Leftovers(vec![anonymous.clone()]);
    assert!(volume_exists(&anonymous));

    let report = world.down();

    assert_eq!(outcome(&report, "db"), &AppOutcome::Stopped, "{report:?}");
    assert!(docker(&["container", "inspect", &id]).is_none());
    assert!(!volume_exists(&anonymous), "{anonymous} was left behind");
    assert!(volume_exists(&named), "{named} was removed");
}

#[test]
fn restart_removes_the_anonymous_volume_of_the_replaced_container_and_keeps_the_named_volume() {
    if !docker_ready() {
        return;
    }
    let Some(image) = BuiltImage::build(&volume_dockerfile()) else {
        return;
    };
    let world = World::new();
    let plan = world.plan(vec![volume_app("db", &image)]);
    world.up(&plan);
    let first = world.container("db", "server").unwrap();
    let anonymous = volume_at(&first, "/data").unwrap();
    let named = volume_at(&first, "/keep").unwrap();
    let mut leftovers = Leftovers(vec![anonymous.clone()]);

    let report = world
        .phase
        .restart(
            &plan,
            &Selection::All,
            &Mode,
            start_deadline(),
            &Cancel::new(),
        )
        .unwrap();

    assert_eq!(outcome(&report, "db"), &AppOutcome::Restarted, "{report:?}");
    let second = world.container("db", "server").unwrap();
    assert_ne!(first, second);
    let fresh = volume_at(&second, "/data").unwrap();
    leftovers.0.push(fresh.clone());
    assert_ne!(fresh, anonymous);
    assert!(!volume_exists(&anonymous), "{anonymous} was left behind");
    assert_eq!(volume_at(&second, "/keep").as_deref(), Some(named.as_str()));
    world.down();
    assert!(!volume_exists(&fresh), "{fresh} was left behind");
    assert!(volume_exists(&named), "{named} was removed");
}

#[test]
fn a_failed_start_removes_the_anonymous_volumes_of_the_containers_it_cleans_up() {
    if !docker_ready() {
        return;
    }
    let Some(image) = BuiltImage::build(&volume_dockerfile()) else {
        return;
    };
    let world = World::new();
    let mut db = volume_app("db", &image);
    // The second process needs a secret that the environment does not
    // supply, so the start fails after the first process is ready.
    let broken = secret_app_running("db", COPY_SECRETS).processes.remove(0);
    let mut broken = broken;
    broken.name = "broken".parse().unwrap();
    broken.secret_owner = Some("1000:1000".to_owned());
    for secret in ["TOKEN", "KEY"] {
        db.permissions
            .get_or_insert_default()
            .secrets
            .insert(secret.to_owned());
    }
    db.processes.push(broken);
    let plan = world.plan(vec![db]);

    let report = world.up_with(&plan, &Secrets::new(None));

    assert!(
        matches!(outcome(&report, "db"), AppOutcome::Errored { .. }),
        "{report:?}"
    );
    assert!(!world.has_containers());
    // The named volume holds the line of the mount table that names the
    // anonymous volume of the removed container.
    let label = format!("label=mxv.workspace-id={}", world.id);
    let named = docker(&["volume", "ls", "--quiet", "--filter", &label]).unwrap();
    let named = named.trim();
    assert!(!named.is_empty());
    let mount = docker(&[
        "run",
        "--rm",
        "--volume",
        &format!("{named}:/keep"),
        IMAGE,
        "cat",
        "/keep/data-mount",
    ])
    .unwrap();
    let anonymous = mount
        .split('/')
        .find(|part| part.len() == 64 && part.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .unwrap_or_else(|| panic!("no volume name in {mount}"))
        .to_owned();
    let _leftovers = Leftovers(vec![anonymous.clone()]);
    assert!(!volume_exists(&anonymous), "{anonymous} was left behind");
    assert!(volume_exists(named), "{named} was removed");
}

/// The value of `LANG` that [`Listed`] gives when the caller's shell sets
/// it, a test value.
const LANG: &str = "test-lang-9e2b";

/// An environment source and environment that give the variables they
/// list, and fail for a variable that `refused` names.
#[derive(Clone)]
struct Listed {
    values: Vec<(&'static str, &'static str)>,
    refused: Option<&'static str>,
}

impl Listed {
    fn of(values: &[(&'static str, &'static str)]) -> Self {
        Self {
            values: values.to_vec(),
            refused: None,
        }
    }

    fn value(&self, name: &str) -> Option<&'static str> {
        self.values
            .iter()
            .find(|(known, _)| *known == name)
            .map(|(_, value)| *value)
    }
}

impl EnvironmentSource for Listed {
    fn resolve(
        &self,
        _app: &AppName,
        _process: &ProcessName,
        _deadline: Instant,
    ) -> Result<Box<dyn AppliedEnvironment>, EnvironmentError> {
        if let Some(variable) = self.refused {
            return Err(EnvironmentError::new(
                variable.to_owned(),
                "vault".to_owned(),
                "the vault has no such item".into(),
            ));
        }
        Ok(Box::new(self.clone()))
    }
}

impl AppliedEnvironment for Listed {
    fn names(&self) -> BTreeSet<String> {
        self.values
            .iter()
            .map(|(name, _)| (*name).to_owned())
            .collect()
    }

    fn expires_at(&self) -> Option<std::time::SystemTime> {
        None
    }

    fn digest(&self, key: &[u8; 32]) -> [u8; 32] {
        *key
    }

    fn apply_as(&self, command: &mut Command, reference: &dyn Fn(&str) -> Option<String>) {
        for (name, value) in &self.values {
            if let Some(reference) = reference(name) {
                command.env(reference, value);
            }
        }
    }

    fn write_value(&self, name: &str, out: &mut dyn std::io::Write) -> std::io::Result<()> {
        let value = self
            .value(name)
            .ok_or(std::io::Error::from(std::io::ErrorKind::NotFound))?;
        out.write_all(value.as_bytes())
    }
}

/// Returns the container app `app` whose `server` receives `MODE` and the
/// optional `LANG`, and is ready at once.
fn optional_app(name: &str) -> AppPlan {
    let mut app = app(name, "exec sleep 60");
    app.processes[0].env.insert("LANG".to_owned());
    app.processes[0].optional_env.insert("LANG".to_owned());
    app
}

impl World {
    /// Returns the recorded plan hash of the container of `process` of
    /// `app`.
    fn plan_hash(&self, app: &str, process: &str) -> Option<crate::record::run::PlanHash> {
        let record = RunStore::new(self.state.path())
            .read(&self.id)
            .unwrap()
            .unwrap();
        record
            .containers
            .iter()
            .find(|entry| entry.app.as_str() == app && entry.process.as_str() == process)
            .unwrap()
            .plan_hash
            .clone()
    }

    /// Returns the environment of the container of `process` of `app`, as
    /// `env` prints it inside the container.
    fn container_env(&self, app: &str, process: &str) -> String {
        let id = self.container(app, process).unwrap();
        docker(&["exec", "--", &id, "env"]).unwrap()
    }
}

#[test]
fn an_optional_variable_that_has_a_value_reaches_the_container() {
    if !docker_ready() {
        return;
    }
    let world = World::new();
    let plan = world.plan(vec![optional_app("db")]);

    let report = world.up_with(&plan, &Listed::of(&[("MODE", MODE), ("LANG", LANG)]));

    assert_eq!(outcome(&report, "db"), &AppOutcome::Started, "{report:?}");
    let env = world.container_env("db", "server");
    assert!(
        env.lines().any(|line| line == format!("LANG={LANG}")),
        "{env}"
    );
    assert!(
        env.lines().any(|line| line == format!("MODE={MODE}")),
        "{env}"
    );
    world.down();
}

#[test]
fn an_absent_optional_variable_is_unset_in_the_container_and_the_start_succeeds() {
    if !docker_ready() {
        return;
    }
    let world = World::new();
    let plan = world.plan(vec![optional_app("db")]);

    let report = world.up_with(&plan, &Listed::of(&[("MODE", MODE)]));

    assert_eq!(outcome(&report, "db"), &AppOutcome::Started, "{report:?}");
    let env = world.container_env("db", "server");
    assert!(!env.lines().any(|line| line.starts_with("LANG=")), "{env}");
    assert!(
        env.lines().any(|line| line == format!("MODE={MODE}")),
        "{env}"
    );
    world.down();
}

#[test]
fn a_container_records_another_plan_hash_once_the_shell_sets_an_optional_variable() {
    if !docker_ready() {
        return;
    }
    let world = World::new();
    let plan = world.plan(vec![optional_app("db")]);
    let report = world.up_with(&plan, &Listed::of(&[("MODE", MODE), ("LANG", LANG)]));
    assert_eq!(outcome(&report, "db"), &AppOutcome::Started, "{report:?}");
    let with_lang = world.plan_hash("db", "server");
    assert!(with_lang.is_some());
    world.down();

    let report = world.up_with(&plan, &Listed::of(&[("MODE", MODE)]));

    assert_eq!(outcome(&report, "db"), &AppOutcome::Started, "{report:?}");
    assert_ne!(world.plan_hash("db", "server"), with_lang);
    world.down();

    let report = world.up_with(&plan, &Listed::of(&[("MODE", MODE), ("LANG", LANG)]));

    assert_eq!(outcome(&report, "db"), &AppOutcome::Started, "{report:?}");
    assert_eq!(world.plan_hash("db", "server"), with_lang);
    world.down();
}

#[test]
fn a_required_variable_that_the_source_cannot_supply_fails_the_start_as_before() {
    if !docker_ready() {
        return;
    }
    let world = World::new();
    let plan = world.plan(vec![optional_app("db")]);
    let mut source = Listed::of(&[("LANG", LANG)]);
    source.refused = Some("MODE");

    let report = world.up_with(&plan, &source);

    let reported = outcome(&report, "db");
    let AppOutcome::Errored {
        code,
        message,
        cause,
        context,
    } = reported
    else {
        panic!("{reported:?}");
    };
    assert_eq!(code, "phase::environment");
    assert!(message.contains("db"), "{message}");
    assert_eq!(*cause, None);
    assert_eq!(*context, None);
    assert!(!world.has_containers());
}

/// The script of a process that copies its `TOKEN` file and is then
/// ready, whether or not it has a `KEY` file.
const COPY_TOKEN: &str = "cat /run/secrets/TOKEN > /tmp/seen && touch /tmp/ready; exec sleep 60";

/// Returns the app of [`secret_app`] whose `server` copies only `TOKEN`
/// and treats the secret `KEY` as optional.
fn optional_secret_app(name: &str) -> AppPlan {
    let mut app = secret_app_running(name, COPY_TOKEN);
    app.container.user = Some("1000:1000".to_owned());
    app.processes[0].optional_env.insert("KEY".to_owned());
    app
}

#[test]
fn an_optional_secret_that_has_a_value_gets_its_file() {
    if !docker_ready() {
        return;
    }
    let world = World::new();
    let plan = world.plan(vec![optional_secret_app("db")]);

    let report = world.up_with(&plan, &Secrets::new(Some(TOKEN)));

    assert_eq!(outcome(&report, "db"), &AppOutcome::Started, "{report:?}");
    let id = world.container("db", "server").unwrap();
    let key = docker(&["exec", "--", &id, "cat", "/run/secrets/KEY"]).unwrap();
    assert_eq!(key, KEY);
    world.down();
}

#[test]
fn an_absent_optional_secret_gets_no_file_and_the_wrapper_does_not_wait_for_it() {
    if !docker_ready() {
        return;
    }
    let world = World::new();
    let plan = world.plan(vec![optional_secret_app("db")]);
    let source = Secrets::new(Some(TOKEN));
    source.set(SecretValues {
        token: Some(TOKEN),
        key: None,
    });

    let report = world.up_with(&plan, &source);

    assert_eq!(outcome(&report, "db"), &AppOutcome::Started, "{report:?}");
    let id = world.container("db", "server").unwrap();
    assert_eq!(
        docker(&["exec", "--", &id, "cat", "/tmp/seen"]).unwrap(),
        TOKEN
    );
    assert!(docker(&["exec", "--", &id, "test", "-e", "/run/secrets/KEY"]).is_none());
    world.down();
}

#[test]
fn a_source_that_leaves_out_a_required_variable_fails_a_container_start() {
    if !docker_ready() {
        return;
    }
    let world = World::new();
    let plan = world.plan(vec![optional_app("db")]);

    let report = world.up_with(&plan, &Listed::of(&[("LANG", LANG)]));

    let reported = outcome(&report, "db");
    let AppOutcome::Errored { code, .. } = reported else {
        panic!("{reported:?}");
    };
    assert_eq!(code, "phase::environment");
    assert!(!world.has_containers());
}

#[test]
fn a_rotation_removes_the_file_of_an_optional_secret_that_lost_its_value() {
    if !docker_ready() {
        return;
    }
    let world = World::new();
    let db = optional_secret_app("db");
    let plan = world.plan(vec![db.clone()]);
    let env = Secrets::new(Some(TOKEN));
    let report = world.up_with(&plan, &env);
    assert_eq!(outcome(&report, "db"), &AppOutcome::Started, "{report:?}");
    let id = world.container("db", "server").unwrap();
    env.set(SecretValues {
        token: Some(ROTATED),
        key: None,
    });
    let fresh = env
        .resolve(&db.name, &db.processes[0].name, Instant::now())
        .unwrap();

    super::write_secrets(
        &world.inspected(&db),
        super::Delivery {
            values: super::secret_values(&db, &db.processes[0], fresh.as_ref()).unwrap(),
            removed: super::lost_secrets(&db, &db.processes[0], fresh.as_ref()),
            owner: "1000:1000",
            docker_environment: None,
            starting: false,
        },
        (Instant::now() + Duration::from_secs(30), &Cancel::new()),
    )
    .unwrap();

    let read = docker(&["exec", "--", &id, "cat", "/run/secrets/TOKEN"]).unwrap();
    assert_eq!(read, ROTATED);
    let listed = docker(&["exec", "--", &id, "ls", "-a", "/run/secrets"]).unwrap();
    assert_eq!(
        listed.split_whitespace().collect::<Vec<_>>(),
        [".", "..", "TOKEN"]
    );
    world.down();
}

#[test]
fn a_process_whose_every_secret_file_is_optional_and_absent_needs_no_owner() {
    let mut db = secret_app_running("db", COPY_TOKEN);
    db.processes[0].optional_env = ["TOKEN".to_owned(), "KEY".to_owned()].into();
    // The image runs as root and the plan names no owner, so the files
    // would belong to root.
    let image = super::secrets::ImageConfig::new(&[], &["sh"], "");
    let none = Listed::of(&[("MODE", MODE)]);
    let token = Listed::of(&[("MODE", MODE), ("TOKEN", TOKEN)]);

    let absent = super::delivered(&db, &db.processes[0], Some(&image), &none);
    let present = super::delivered(&db, &db.processes[0], Some(&image), &token);

    assert!(matches!(absent, Ok(None)));
    assert!(matches!(
        present,
        Err(crate::error::PhaseError::SecretOwnerUnknown { .. })
    ));
}

/// Returns the time at which the container `id` last started, as Docker
/// prints it.
fn started_at(id: &str) -> Option<String> {
    docker(&[
        "container",
        "inspect",
        "--format",
        "{{.State.StartedAt}}",
        id,
    ])
}

#[test]
fn up_rewrites_the_secret_files_of_a_running_container_from_a_fresh_environment_without_a_restart()
{
    if !docker_ready() {
        return;
    }
    let world = World::new();
    let plan = world.plan(vec![secret_app("db")]);
    let env = Secrets::new(Some(TOKEN));
    let report = world.up_with(&plan, &env);
    assert_eq!(outcome(&report, "db"), &AppOutcome::Started, "{report:?}");
    let id = world.container("db", "server").unwrap();
    let started = started_at(&id);
    env.set(SecretValues {
        token: Some(ROTATED),
        key: Some(KEY),
    });

    let report = world.up_with(&plan, &env);

    assert_eq!(
        outcome(&report, "db"),
        &AppOutcome::AlreadyRunning,
        "{report:?}"
    );
    assert!(!format!("{report:?}").contains(ROTATED));
    let notes = &report
        .apps
        .iter()
        .find(|app| app.app.as_str() == "db")
        .unwrap()
        .notes;
    assert_eq!(
        notes,
        &[crate::report::Note::secrets_rewritten(
            &"db".parse().unwrap(),
            "server".parse().unwrap(),
            2,
            0,
        )]
    );
    assert_eq!(
        world.container("db", "server").as_deref(),
        Some(id.as_str())
    );
    assert_eq!(started_at(&id), started);
    let read = docker(&["exec", "--", &id, "cat", "/run/secrets/TOKEN"]).unwrap();
    assert_eq!(read, ROTATED);
    let listed = docker(&["exec", "--", &id, "ls", "-a", "/run/secrets"]).unwrap();
    assert_eq!(
        listed.split_whitespace().collect::<Vec<_>>(),
        [".", "..", "KEY", "TOKEN"]
    );
    assert!(!world.state_text().contains(ROTATED));
    world.down();
}

#[test]
fn up_removes_the_file_of_an_optional_secret_that_lost_its_value_from_a_running_container() {
    if !docker_ready() {
        return;
    }
    let world = World::new();
    let plan = world.plan(vec![optional_secret_app("db")]);
    let env = Secrets::new(Some(TOKEN));
    let report = world.up_with(&plan, &env);
    assert_eq!(outcome(&report, "db"), &AppOutcome::Started, "{report:?}");
    let id = world.container("db", "server").unwrap();
    env.set(SecretValues {
        token: Some(TOKEN),
        key: None,
    });

    let report = world.up_with(&plan, &env);

    assert_eq!(
        outcome(&report, "db"),
        &AppOutcome::AlreadyRunning,
        "{report:?}"
    );
    assert_eq!(
        world.container("db", "server").as_deref(),
        Some(id.as_str())
    );
    let listed = docker(&["exec", "--", &id, "ls", "-a", "/run/secrets"]).unwrap();
    assert_eq!(
        listed.split_whitespace().collect::<Vec<_>>(),
        [".", "..", "TOKEN"]
    );
    world.down();
}

/// Returns the app of [`secret_app_running`] whose `server` runs as user
/// 1000, is ready at once, and treats both of its secrets as optional.
fn all_optional_secret_app(name: &str) -> AppPlan {
    let mut app = secret_app_running(name, "touch /tmp/ready; exec sleep 60");
    app.container.user = Some("1000:1000".to_owned());
    app.processes[0].optional_env = ["TOKEN".to_owned(), "KEY".to_owned()].into();
    app
}

#[test]
fn up_replaces_a_container_that_started_without_secret_files_once_a_secret_has_a_value() {
    if !docker_ready() {
        return;
    }
    let world = World::new();
    let plan = world.plan(vec![all_optional_secret_app("db")]);
    let env = Secrets::new(None);
    env.set(SecretValues {
        token: None,
        key: None,
    });
    let report = world.up_with(&plan, &env);
    assert_eq!(outcome(&report, "db"), &AppOutcome::Started, "{report:?}");
    let first = world.container("db", "server").unwrap();
    assert!(docker(&["exec", "--", &first, "test", "-d", "/run/secrets"]).is_none());

    // While no secret has a value, the container stays as it is.
    let report = world.up_with(&plan, &env);
    assert_eq!(
        outcome(&report, "db"),
        &AppOutcome::AlreadyRunning,
        "{report:?}"
    );
    assert_eq!(
        world.container("db", "server").as_deref(),
        Some(first.as_str())
    );

    env.set(SecretValues {
        token: Some(TOKEN),
        key: None,
    });
    let report = world.up_with(&plan, &env);

    assert_eq!(outcome(&report, "db"), &AppOutcome::Restarted, "{report:?}");
    let second = world.container("db", "server").unwrap();
    assert_ne!(first, second);
    assert!(docker(&["container", "inspect", &first]).is_none());
    let read = docker(&["exec", "--", &second, "cat", "/run/secrets/TOKEN"]).unwrap();
    assert_eq!(read, TOKEN);
    world.down();
}

/// An environment source that a test expects never to be asked.
struct Unasked;

impl EnvironmentSource for Unasked {
    fn resolve(
        &self,
        app: &AppName,
        process: &ProcessName,
        _deadline: Instant,
    ) -> Result<Box<dyn AppliedEnvironment>, EnvironmentError> {
        panic!("the environment of {app}/{process} was resolved");
    }
}

impl World {
    /// Rewrites the secret files of the recorded container of the first
    /// process of `app` through the runner, with `env`.
    fn rewrite(
        &self,
        app: &AppPlan,
        env: &dyn EnvironmentSource,
    ) -> Result<crate::engine::containers::Rewritten, crate::error::PhaseError> {
        use crate::engine::containers::{ContainerRewrite, ContainerRunner as _};
        let record = RunStore::new(self.state.path())
            .read(&self.id)
            .unwrap()
            .unwrap();
        let entry = record
            .containers
            .iter()
            .find(|entry| entry.app == app.name && entry.process == app.processes[0].name)
            .unwrap();
        self.runner().rewrite(&ContainerRewrite {
            workspace: &self.id,
            app,
            entry,
            env,
            deadline: Instant::now() + Duration::from_secs(30),
            cancel: &Cancel::new(),
        })
    }
}

#[test]
fn a_rewrite_of_a_container_stopped_by_hand_asks_for_its_replacement_and_resolves_nothing() {
    if !docker_ready() {
        return;
    }
    let world = World::new();
    let db = secret_app("db");
    let plan = world.plan(vec![db.clone()]);
    let report = world.up_with(&plan, &Secrets::new(Some(TOKEN)));
    assert_eq!(outcome(&report, "db"), &AppOutcome::Started, "{report:?}");
    let id = world.container("db", "server").unwrap();
    docker(&["stop", "--time", "0", "--", &id]).unwrap();

    let rewritten = world.rewrite(&db, &Unasked).unwrap();

    assert_eq!(rewritten, crate::engine::containers::Rewritten::Replace);
    world.down();
}

/// Returns the app of [`app`] whose `server` also receives `SERVICES`, a
/// literal that is not a secret.
fn services_app(name: &str) -> AppPlan {
    let mut app = app(name, "exec sleep 60");
    app.processes[0].env.insert("SERVICES".to_owned());
    app
}

impl World {
    /// Replaces the recorded plan hash of the container of the first
    /// process of `app` with `hash`, as a run of an earlier phase left it.
    fn set_plan_hash(&self, app: &AppPlan, hash: crate::record::run::PlanHash) {
        let store = RunStore::new(self.state.path());
        let lock = store.lock(&self.id, Duration::from_secs(5)).unwrap();
        let mut record = store.read(&self.id).unwrap().unwrap();
        record
            .containers
            .iter_mut()
            .find(|entry| entry.app == app.name && entry.process == app.processes[0].name)
            .unwrap()
            .plan_hash = Some(hash);
        store.write(&record, &lock).unwrap();
    }
}

#[test]
fn up_replaces_a_running_container_when_a_value_that_is_not_a_secret_changes() {
    use std::os::unix::fs::PermissionsExt as _;
    if !docker_ready() {
        return;
    }
    let world = World::new();
    let plan = world.plan(vec![services_app("db")]);
    let s3 = Listed::of(&[("MODE", MODE), ("SERVICES", "s3")]);
    let report = world.up_with(&plan, &s3);
    assert_eq!(outcome(&report, "db"), &AppOutcome::Started, "{report:?}");
    let first = world.container("db", "server").unwrap();
    let key = std::fs::metadata(world.state.path().join("env-digest.key")).unwrap();
    assert_eq!(key.permissions().mode() & 0o777, 0o600);
    assert_eq!(key.len(), 32);

    let report = world.up_with(&plan, &s3);

    assert_eq!(
        outcome(&report, "db"),
        &AppOutcome::AlreadyRunning,
        "{report:?}"
    );
    assert_eq!(world.container("db", "server").unwrap(), first);

    let more = Listed::of(&[("MODE", MODE), ("SERVICES", "s3,sqs")]);
    let report = world.up_with(&plan, &more);

    assert_eq!(outcome(&report, "db"), &AppOutcome::Restarted, "{report:?}");
    let second = world.container("db", "server").unwrap();
    assert_ne!(second, first);
    assert!(
        world
            .container_env("db", "server")
            .contains("SERVICES=s3,sqs")
    );

    let report = world.up_with(&plan, &more);

    assert_eq!(
        outcome(&report, "db"),
        &AppOutcome::AlreadyRunning,
        "{report:?}"
    );
    assert_eq!(world.container("db", "server").unwrap(), second);
    assert!(!world.state_text().contains("s3,sqs"));
    world.down();
}

#[test]
fn a_renewed_secret_keeps_the_running_container_whatever_its_delivery() {
    for delivery in [SecretDelivery::File, SecretDelivery::Env] {
        if !docker_ready() {
            return;
        }
        let world = World::new();
        let mut db = secret_app_running("db", "touch /tmp/ready; exec sleep 60");
        db.container.user = Some("1000:1000".to_owned());
        db.processes[0].secret_delivery = delivery;
        let plan = world.plan(vec![db]);
        let secrets = Secrets::new(Some(TOKEN));
        let report = world.up_with(&plan, &secrets);
        assert_eq!(outcome(&report, "db"), &AppOutcome::Started, "{report:?}");
        let first = world.container("db", "server").unwrap();
        let hash = world.plan_hash("db", "server");

        secrets.set(SecretValues {
            token: Some("renewed-token-40b2"),
            key: Some("renewed-key-77ac"),
        });
        let report = world.up_with(&plan, &secrets);

        assert_eq!(
            outcome(&report, "db"),
            &AppOutcome::AlreadyRunning,
            "{delivery:?} {report:?}"
        );
        assert_eq!(world.container("db", "server").unwrap(), first);
        assert_eq!(world.plan_hash("db", "server"), hash);
        world.down();
    }
}

#[test]
fn the_first_up_after_the_upgrade_replaces_a_running_container_once_and_later_ups_keep_it() {
    if !docker_ready() {
        return;
    }
    let world = World::new();
    let db = services_app("db");
    let plan = world.plan(vec![db.clone()]);
    let values = Listed::of(&[("MODE", MODE), ("SERVICES", "s3")]);
    let report = world.up_with(&plan, &values);
    assert_eq!(outcome(&report, "db"), &AppOutcome::Started, "{report:?}");
    let first = world.container("db", "server").unwrap();
    // An earlier phase recorded the hash of the service alone.
    let scope = world.runner().scope(&world.id, &db.name);
    let earlier = super::app::plan_hash(&scope, &db, &db.processes[0].name, None).unwrap();
    world.set_plan_hash(&db, earlier);

    let report = world.up_with(&plan, &values);

    assert_eq!(outcome(&report, "db"), &AppOutcome::Restarted, "{report:?}");
    let second = world.container("db", "server").unwrap();
    assert_ne!(second, first);

    for _ in 0..2 {
        let report = world.up_with(&plan, &values);

        assert_eq!(
            outcome(&report, "db"),
            &AppOutcome::AlreadyRunning,
            "{report:?}"
        );
        assert_eq!(world.container("db", "server").unwrap(), second);
    }
    world.down();
}

#[test]
fn up_reports_a_failed_environment_of_a_container_without_secret_files_and_leaves_it_running() {
    if !docker_ready() {
        return;
    }
    let world = World::new();
    let plan = world.plan(vec![services_app("db")]);
    let values = Listed::of(&[("MODE", MODE), ("SERVICES", "s3")]);
    let report = world.up_with(&plan, &values);
    assert_eq!(outcome(&report, "db"), &AppOutcome::Started, "{report:?}");
    let first = world.container("db", "server").unwrap();
    let mut locked = values.clone();
    locked.refused = Some("MODE");

    let report = world.up_with(&plan, &locked);

    assert!(
        matches!(outcome(&report, "db"), AppOutcome::Errored { code, .. } if code == "phase::environment"),
        "{report:?}"
    );
    assert_eq!(world.container("db", "server").unwrap(), first);
    assert_eq!(
        docker(&[
            "container",
            "inspect",
            "--format",
            "{{.State.Status}}",
            &first
        ])
        .unwrap()
        .trim(),
        "running"
    );
    world.down();
}

#[test]
fn up_fails_and_leaves_the_container_running_when_it_refuses_the_key_file() {
    use std::os::unix::fs::PermissionsExt as _;
    if !docker_ready() {
        return;
    }
    let world = World::new();
    let plan = world.plan(vec![services_app("db")]);
    let values = Listed::of(&[("MODE", MODE), ("SERVICES", "s3")]);
    let report = world.up_with(&plan, &values);
    assert_eq!(outcome(&report, "db"), &AppOutcome::Started, "{report:?}");
    let first = world.container("db", "server").unwrap();
    let key = world.state.path().join("env-digest.key");
    std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o644)).unwrap();

    let report = world.up_with(&plan, &values);

    assert!(
        matches!(outcome(&report, "db"), AppOutcome::Errored { .. }),
        "{report:?}"
    );
    assert_eq!(world.container("db", "server").unwrap(), first);
    assert_eq!(
        std::fs::metadata(&key).unwrap().permissions().mode() & 0o777,
        0o644
    );
    world.down();
}

#[test]
fn up_keeps_a_running_container_whose_environment_fails_with_its_earlier_files_and_a_note() {
    if !docker_ready() {
        return;
    }
    let world = World::new();
    let plan = world.plan(vec![secret_app("db")]);
    let report = world.up_with(&plan, &Secrets::new(Some(TOKEN)));
    assert_eq!(outcome(&report, "db"), &AppOutcome::Started, "{report:?}");
    let id = world.container("db", "server").unwrap();
    let mut locked = Listed::of(&[("MODE", MODE)]);
    locked.refused = Some("TOKEN");

    let report = world.up_with(&plan, &locked);

    assert_eq!(
        outcome(&report, "db"),
        &AppOutcome::AlreadyRunning,
        "{report:?}"
    );
    let app = report
        .apps
        .iter()
        .find(|app| app.app.as_str() == "db")
        .unwrap();
    assert_eq!(
        app.notes,
        [crate::report::Note::secrets_kept(
            &"db".parse().unwrap(),
            "server".parse().unwrap(),
            "vault could not supply the variable TOKEN",
        )]
    );
    assert_eq!(
        world.container("db", "server").as_deref(),
        Some(id.as_str())
    );
    let read = docker(&["exec", "--", &id, "cat", "/run/secrets/TOKEN"]).unwrap();
    assert_eq!(read, TOKEN);
    world.down();
}

#[test]
fn a_rewrite_gives_the_files_the_owner_the_container_was_created_with_after_its_tag_moves() {
    if !docker_ready() {
        return;
    }
    let Some(first) = BuiltImage::build(&format!("FROM {IMAGE}\nUSER 1000:1000\n")) else {
        return;
    };
    let Some(second) = BuiltImage::build(&format!("FROM {IMAGE}\nUSER 2000:2000\n")) else {
        return;
    };
    let world = World::new();
    let mut db = secret_app_running("db", COPY_SECRETS);
    db.source = Source::image(first.tag.parse().unwrap());
    let plan = world.plan(vec![db]);
    let env = Secrets::new(Some(TOKEN));
    let report = world.up_with(&plan, &env);
    assert_eq!(outcome(&report, "db"), &AppOutcome::Started, "{report:?}");
    let id = world.container("db", "server").unwrap();
    let created_from = docker(&["image", "inspect", "--format", "{{.Id}}", &first.tag]).unwrap();
    // The tag now names an image whose user is 2000.
    docker(&["tag", &second.tag, &first.tag]).unwrap();
    env.set(SecretValues {
        token: Some(ROTATED),
        key: Some(KEY),
    });

    let report = world.up_with(&plan, &env);

    assert_eq!(
        outcome(&report, "db"),
        &AppOutcome::AlreadyRunning,
        "{report:?}"
    );
    let listed = docker(&["exec", "--", &id, "ls", "-ln", "/run/secrets"]).unwrap();
    assert!(
        listed
            .lines()
            .filter(|line| line.starts_with('-'))
            .all(|line| line.split_whitespace().nth(2) == Some("1000")),
        "{listed}"
    );
    let read = docker(&["exec", "--", &id, "cat", "/run/secrets/TOKEN"]).unwrap();
    assert_eq!(read, ROTATED);
    world.down();
    let _ = docker(&["image", "rm", "--force", created_from.trim()]);
}

/// Looks at a container's grace, as `up` does, until the wait ends.
fn watch_grace(
    grace_end: Instant,
    deadline: Instant,
    ended: &mut dyn FnMut() -> bool,
    running_since: &dyn Fn() -> Option<Instant>,
    cancel: &Cancel,
) -> Outcome {
    let began = now();
    loop {
        let ends = (grace_end, deadline);
        if let Some(outcome) = look_at_grace(began, ends, ended, running_since, cancel) {
            return outcome;
        }
        pause(POLL_INTERVAL);
    }
}

/// Makes the attempts of `check`, as `up` does, until the wait ends.
fn wait_for(
    probe: &Probe,
    check: &mut Check<'_>,
    deadline: Instant,
    watcher: &Watcher<'_>,
    cancel: &Cancel,
) -> Outcome {
    let mut attempts = Attempts::new(probe);
    loop {
        if let Some(outcome) = attempts.step(probe, check, deadline, watcher, cancel) {
            return outcome;
        }
        pause(POLL_INTERVAL);
    }
}

/// The start grace of the tests of [`watch_grace`].
const GRACE: Duration = Duration::from_millis(100);

/// How long a test of [`watch_grace`] lets the watch run at most.
const PATIENCE: Duration = Duration::from_secs(30);

// A slow Docker answers a read that began within the grace after the grace
// has ended, with a state it took before the container exited. That read
// proves nothing about the end of the grace, so the watch goes on until a
// later read finds the container exited.
#[test]
fn a_container_that_a_read_from_within_its_grace_found_running_is_not_ready_once_the_grace_passes()
{
    let grace_end = now() + GRACE;
    let mut ended = || now() >= grace_end + GRACE;
    let within = || Some(grace_end - GRACE / 2);

    let outcome = watch_grace(
        grace_end,
        now() + PATIENCE,
        &mut ended,
        &within,
        &Cancel::new(),
    );

    assert!(matches!(outcome, Outcome::Ended), "{outcome:?}");
}

#[test]
fn a_container_that_a_read_from_after_its_grace_found_running_is_ready() {
    let grace_end = now() + GRACE;
    let mut ended = || false;
    let read_now = || Some(now());

    let outcome = watch_grace(
        grace_end,
        now() + PATIENCE,
        &mut ended,
        &read_now,
        &Cancel::new(),
    );

    assert!(matches!(outcome, Outcome::Ready), "{outcome:?}");
    assert!(now() >= grace_end);
}

#[test]
fn a_container_that_no_read_found_running_after_its_grace_is_not_ready_at_the_deadline() {
    let grace_end = now() + GRACE;
    let mut ended = || false;
    let unread = || None;

    let outcome = watch_grace(
        grace_end,
        grace_end + GRACE,
        &mut ended,
        &unread,
        &Cancel::new(),
    );

    assert!(matches!(outcome, Outcome::NotReady { .. }), "{outcome:?}");
}

#[test]
fn a_cancelled_watch_of_a_containers_grace_ends_at_once() {
    let cancel = Cancel::new();
    cancel.cancel();
    let mut ended = || false;
    let unread = || None;

    let outcome = watch_grace(
        now() + PATIENCE,
        now() + PATIENCE,
        &mut ended,
        &unread,
        &cancel,
    );

    assert!(matches!(outcome, Outcome::Cancelled), "{outcome:?}");
}

#[test]
fn a_watch_whose_deadline_comes_before_the_end_of_the_grace_is_not_ready_at_the_deadline() {
    let grace_end = now() + PATIENCE;
    let mut ended = || false;
    let read_now = || Some(now());

    let outcome = watch_grace(
        grace_end,
        now() + GRACE,
        &mut ended,
        &read_now,
        &Cancel::new(),
    );

    assert!(matches!(outcome, Outcome::NotReady { .. }), "{outcome:?}");
    assert!(now() < grace_end);
}

#[test]
fn a_container_is_ready_once_a_read_after_its_grace_follows_one_from_within_it() {
    let grace_end = now() + GRACE;
    let mut ended = || false;
    // The first read began within the grace, and the next one after it.
    let reads = || {
        Some(if now() < grace_end + GRACE {
            grace_end - GRACE / 2
        } else {
            now()
        })
    };

    let outcome = watch_grace(
        grace_end,
        now() + PATIENCE,
        &mut ended,
        &reads,
        &Cancel::new(),
    );

    assert!(matches!(outcome, Outcome::Ready), "{outcome:?}");
    assert!(now() >= grace_end + GRACE);
}

#[test]
fn an_end_wins_over_a_read_after_the_grace_that_found_the_container_running() {
    let grace_end = now() + GRACE;
    let mut ended = || now() >= grace_end;
    let read_now = || Some(now());

    let outcome = watch_grace(
        grace_end,
        now() + PATIENCE,
        &mut ended,
        &read_now,
        &Cancel::new(),
    );

    assert!(matches!(outcome, Outcome::Ended), "{outcome:?}");
}

#[test]
fn only_a_running_container_counts_as_running_and_only_an_end_counts_as_ended() {
    for (read, expected) in [
        (None, Seen::Ended(None)),
        (Some((ContainerState::Exited(3), 0)), Seen::Ended(Some(3))),
        (Some((ContainerState::Restarting, 0)), Seen::Ended(None)),
        (Some((ContainerState::Running, 1)), Seen::Ended(None)),
        (Some((ContainerState::Running, 0)), Seen::Running),
        (Some((ContainerState::Paused, 0)), Seen::Unsure),
        (Some((ContainerState::Created, 0)), Seen::Unsure),
        (Some((ContainerState::Unknown, 0)), Seen::Unsure),
    ] {
        assert_eq!(seen(read), expected, "{read:?}");
    }
}

#[test]
fn a_failed_secret_write_reports_its_context_without_a_docker_line_or_a_secret_value() {
    if !docker_ready() {
        return;
    }
    let world = World::new();
    let db = secret_app("db");
    let plan = world.plan(vec![db.clone()]);
    let report = world.up_with(&plan, &Secrets::new(Some(TOKEN)));
    assert_eq!(outcome(&report, "db"), &AppOutcome::Started, "{report:?}");

    // The feed of `TOKEN` is cut short, so the stage script inside the
    // container fails and writes its own line on standard error.
    let values = SecretValues {
        token: Some(ROTATED),
        key: Some(KEY),
    };
    let failed = super::write_secrets(
        &world.inspected(&db),
        super::Delivery {
            values: vec![(
                "TOKEN".to_owned(),
                super::SecretBytes::of(&values, "TOKEN").unwrap().cut(4),
            )],
            removed: Vec::new(),
            owner: "1000:1000",
            docker_environment: None,
            starting: false,
        },
        (Instant::now() + Duration::from_secs(30), &Cancel::new()),
    )
    .unwrap_err();

    let crate::error::PhaseError::Docker { source } = super::docker_error(&failed) else {
        panic!("{failed:?}");
    };
    assert_eq!(source.operation(), Some("secret write"));
    assert_eq!(source.service(), Some("server"));
    assert_eq!(source.docker_line(), None);
    let errored = AppOutcome::errored(&crate::error::PhaseError::Docker { source });
    let json = serde_json::to_string(&crate::report::AppReport::new(
        "db".parse().unwrap(),
        errored,
    ))
    .unwrap();
    holds_no_value(&json);
    assert!(!json.contains("docker_line"), "{json}");
    world.down();
}

#[test]
fn a_container_failure_passes_dockers_own_line_to_the_docker_error_and_keeps_its_text() {
    use super::ContainerError;
    use crate::error::PhaseError;

    let line =
        "Error response from daemon: Bind for 127.0.0.1:8080 failed: port is already allocated";
    let cases = [
        ContainerError::failed("compose up", Some("web"), line)
            .with_docker_line(Some(line.to_owned())),
        ContainerError::unexpected(
            "compose up",
            Some("web"),
            "docker reported a port that the process does not publish as allocated",
        )
        .with_docker_line(Some(line.to_owned())),
        ContainerError::Unavailable {
            message: "Cannot connect to the Docker daemon".to_owned(),
            docker_line: Some(line.to_owned()),
        },
        ContainerError::NoAddressPool {
            message: "all predefined address pools have been fully subnetted".to_owned(),
            docker_line: Some(line.to_owned()),
        },
    ];
    for error in cases {
        let PhaseError::Docker { source } = super::docker_error(&error) else {
            panic!("{error:?}");
        };
        assert_eq!(source.docker_line(), Some(line), "{error:?}");
        let plain = super::docker_error(&error.with_docker_line(None));
        assert_eq!(PhaseError::Docker { source }.to_string(), plain.to_string());
    }
    let cancelled =
        ContainerError::Cancelled { operation: "pull" }.with_docker_line(Some(line.to_owned()));
    let PhaseError::Docker { source } = super::docker_error(&cancelled) else {
        panic!("{cancelled:?}");
    };
    assert_eq!(source.docker_line(), None);
}

/// The distinctive marks inside the test values [`TOKEN`], [`ROTATED`] and
/// [`KEY`], and a prefix of each, none of which any phase sentence holds.
const VALUE_MARKS: [&str; 6] = [
    "3f9a2c71",
    "b04e",
    "55d1e0",
    "test-token",
    "test-key",
    "test-tok",
];

/// Asserts that `text` holds no mark or prefix of a test value.
fn holds_no_value(text: &str) {
    for mark in VALUE_MARKS {
        assert!(!text.contains(mark), "{mark} in {text}");
    }
}

/// Builds an image whose `/bin/sh` runs `leak` in place of the stage
/// script of a secret write, with the framed value on its standard input,
/// and runs every other script with busybox's own shell.
fn leaking_shell(leak: &str) -> Option<BuiltImage> {
    BuiltImage::build(&format!(
        "FROM {IMAGE}\n\
         RUN [\"/bin/busybox\", \"mkdir\", \"/real\"]\n\
         RUN [\"/bin/busybox\", \"ln\", \"-s\", \"/bin/busybox\", \"/real/sh\"]\n\
         RUN [\"/bin/busybox\", \"rm\", \"/bin/sh\"]\n\
         COPY --chmod=755 <<'SHIM' /bin/sh\n\
         #!/real/sh\n\
         if [ \"$3\" = {stage} ]; then {leak}; exit 1; fi\n\
         exec /real/sh \"$@\"\n\
         SHIM\n",
        stage = super::secrets::STAGE_NAME,
    ))
}

/// Starts an app on `image` with the secrets of [`Secrets`], whose stage
/// script the image's shell replaces, and asserts that the failed start
/// reports no value of a secret anywhere.
fn assert_start_reports_no_value(image: &BuiltImage) {
    let world = World::new();
    let plan = world.plan(vec![built_app(
        "db",
        image,
        vec!["sleep".to_owned(), "60".to_owned()],
    )]);

    let report = world.up_with(&plan, &Secrets::new(Some(TOKEN)));

    let reported = outcome(&report, "db");
    let AppOutcome::Errored {
        message, context, ..
    } = reported
    else {
        panic!("{reported:?}");
    };
    holds_no_value(message);
    let context = context.as_ref().unwrap();
    assert_eq!(context.operation.as_deref(), Some("secret write"));
    assert_eq!(context.docker_line, None);
    assert!(
        message.contains("the script exited with status 1"),
        "{message}"
    );
    holds_no_value(&format!("{report:?}"));
    holds_no_value(&serde_json::to_string(&report).unwrap());
    assert!(!world.has_containers());
}

#[test]
fn a_shell_that_copies_the_secret_to_standard_error_leaks_nothing_into_the_report() {
    if !docker_ready() {
        return;
    }
    let Some(image) = leaking_shell("cat >&2") else {
        return;
    };
    assert_start_reports_no_value(&image);
}

#[test]
fn a_shell_that_prints_the_secret_as_dockers_error_leaks_nothing_into_the_report() {
    if !docker_ready() {
        return;
    }
    let Some(image) = leaking_shell("echo \"Error response from daemon: $(cat)\" >&2") else {
        return;
    };
    assert_start_reports_no_value(&image);
}

#[test]
fn the_message_for_status_70_is_phases_own_and_never_the_containers_log() {
    let names = ["KEY".to_owned(), "TOKEN".to_owned()];
    assert_eq!(
        super::ended_message(super::secrets::WRAPPER_FAILED, &names),
        "the container exited with status 70 before its secrets were written: its wrapper gave up waiting for the secret files KEY, TOKEN, or the image has no sleep program or no command to run"
    );
}

#[test]
fn a_wrapper_that_prints_a_lookalike_line_and_exits_with_70_leaks_nothing_into_the_report() {
    if !docker_ready() {
        return;
    }
    // The image's shell runs the wrapper as a line that imitates the
    // wrapper's own and holds a value's mark, then exits with 70. It fails
    // the stage script a second later, once the container has exited.
    let Some(image) = BuiltImage::build(&format!(
        "FROM {IMAGE}\n\
         RUN [\"/bin/busybox\", \"mkdir\", \"/real\"]\n\
         RUN [\"/bin/busybox\", \"ln\", \"-s\", \"/bin/busybox\", \"/real/sh\"]\n\
         RUN [\"/bin/busybox\", \"rm\", \"/bin/sh\"]\n\
         COPY --chmod=755 <<'SHIM' /bin/sh\n\
         #!/real/sh\n\
         if [ \"$3\" = phase-secrets ]; then echo 'phase: test-token-3f9a2c71' >&2; exit 70; fi\n\
         if [ \"$3\" = {stage} ]; then /real/sh -c 'sleep 1'; exit 1; fi\n\
         exec /real/sh \"$@\"\n\
         SHIM\n",
        stage = super::secrets::STAGE_NAME,
    )) else {
        return;
    };
    let world = World::new();
    let plan = world.plan(vec![built_app(
        "db",
        &image,
        vec!["sleep".to_owned(), "60".to_owned()],
    )]);

    let report = world.up_with(&plan, &Secrets::new(Some(TOKEN)));

    let reported = outcome(&report, "db");
    let AppOutcome::Errored { message, .. } = reported else {
        panic!("{reported:?}");
    };
    assert!(message.contains("status 70"), "{message}");
    assert!(message.contains("gave up waiting"), "{message}");
    holds_no_value(&format!("{report:?}"));
    holds_no_value(&serde_json::to_string(&report).unwrap());
    assert!(!world.has_containers());
}

/// The full name of the keeper tests' test that runs a keeper when this
/// test binary is started as one.
const KEEPER_ENTRY: &str =
    "engine::keeper::tests::the_test_binary_runs_a_keeper_when_it_is_started_as_one";

#[test]
fn a_host_oneshot_that_depends_on_a_container_app_runs_after_the_container_is_ready() {
    if !docker_ready() {
        return;
    }
    let mut world = World::new();
    world.phase = Phase::new(world.state.path().to_path_buf())
        .with_start_grace(Duration::from_millis(500))
        .with_keeper(
            std::env::current_exe().unwrap(),
            ["--exact", "--nocapture", "--", KEEPER_ENTRY, "keep"]
                .into_iter()
                .map(std::ffi::OsString::from)
                .collect(),
        )
        .with_inherited(std::collections::BTreeMap::from([
            ("PATH".to_owned(), "/usr/bin:/bin".to_owned()),
            ("HOME".to_owned(), world.state.path().display().to_string()),
        ]));
    let (port, holder) = free_port();
    // The database listens only after three seconds, so a provisioning
    // step that ran before its readiness would find no listener.
    let mut db = app(
        "db",
        "sleep 3; mkdir -p /www; exec httpd -f -p 8080 -h /www",
    );
    db.ports.insert("http".parse().unwrap(), port);
    db.processes[0]
        .publish
        .insert("http".parse().unwrap(), NonZeroU16::new(8080).unwrap());
    let mut probe = Probe::new(ProbeCheck::tcp("http".parse().unwrap()));
    probe.timeout = Duration::from_secs(60);
    db.processes[0].ready = Some(probe);
    let checkout = tempfile::tempdir().unwrap();
    let mut tables = AppPlan::new(
        "tables".parse().unwrap(),
        RunnerKind::Host,
        Source::checkout(checkout.path().to_path_buf(), None),
    );
    let mut provision = ProcessPlan::new(
        "provision".parse().unwrap(),
        vec![
            "/bin/sh".to_owned(),
            "-c".to_owned(),
            format!("curl -s -o /dev/null http://127.0.0.1:{port}/ && echo provisioned"),
        ],
    );
    provision.kind = crate::plan::ProcessKind::oneshot(true);
    tables.processes.push(provision);
    tables.depends.push("db".parse().unwrap());
    let plan = world.plan(vec![db, tables]);

    drop(holder);
    let report = world.up(&plan);

    assert_eq!(outcome(&report, "db"), &AppOutcome::Started, "{report:?}");
    assert_eq!(
        outcome(&report, "tables"),
        &AppOutcome::Started,
        "{report:?}"
    );
    let status = world.phase.status(&world.id, Some(&plan)).unwrap();
    let row = status
        .rows
        .iter()
        .find(|row| row.process.as_str() == "provision")
        .unwrap();
    assert_eq!(row.state, ProcessState::Completed, "{status:?}");
    world.down();
}
