//! Tests of `Phase::exec` for host processes, which run real commands.

#![expect(
    clippy::disallowed_methods,
    reason = "the tests read the real clock and the files and directories that they and the code under test write"
)]

use std::collections::{BTreeMap, BTreeSet};
use std::os::unix::process::ExitStatusExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::{ExecIo, ExecOutcome, ExecRequest, Session, Stop, run};
use crate::cancel::Cancel;
use crate::env::{AppliedEnvironment, EnvironmentError, EnvironmentSource};
use crate::error::PhaseError;
use crate::name::{AppName, ProcessName, VariableName, WorkspaceId};
use crate::phase::Phase;
use crate::plan::{AppPlan, Plan, ProcessPlan, RunnerKind};
use crate::record::store::RunStore;
use crate::source::Source;

/// The full name of the keeper tests' test that runs a keeper, or the
/// launcher, when this test binary is started as one.
const KEEPER_ENTRY: &str =
    "engine::keeper::tests::the_test_binary_runs_a_keeper_when_it_is_started_as_one";

fn id() -> WorkspaceId {
    "5d2e7a10".parse().unwrap()
}

/// An environment source and environment that give the variables they
/// list.
#[derive(Clone)]
struct Listed(Vec<(&'static str, &'static str)>);

impl EnvironmentSource for Listed {
    fn resolve(
        &self,
        _app: &AppName,
        _process: &ProcessName,
        _deadline: Instant,
    ) -> Result<Box<dyn AppliedEnvironment>, EnvironmentError> {
        Ok(Box::new(self.clone()))
    }
}

impl AppliedEnvironment for Listed {
    fn names(&self) -> BTreeSet<String> {
        self.0.iter().map(|(name, _)| (*name).to_owned()).collect()
    }

    fn expires_at(&self) -> Option<std::time::SystemTime> {
        None
    }

    fn digest(&self, key: &[u8; 32]) -> [u8; 32] {
        *key
    }

    fn apply_as(&self, command: &mut Command, reference: &dyn Fn(&str) -> Option<String>) {
        for (name, value) in &self.0 {
            if let Some(reference) = reference(name) {
                command.env(reference, value);
            }
        }
    }
}

/// A phase in `state` whose keeper is this test binary, and the plan of
/// one host app, `api`, from `checkout`, whose process `server` requires
/// `GREETING`, may receive `LANG`, and starts in `cwd` within the checkout.
fn world(state: &Path, checkout: &Path, cwd: Option<&str>) -> (Phase, Plan) {
    let phase = Phase::new(state.to_path_buf())
        .with_keeper(
            std::env::current_exe().unwrap(),
            ["--exact", "--nocapture", "--", KEEPER_ENTRY, "keep"]
                .into_iter()
                .map(std::ffi::OsString::from)
                .collect(),
        )
        .with_inherited(BTreeMap::from([
            ("PATH".to_owned(), "/usr/bin:/bin".to_owned()),
            ("HOME".to_owned(), state.display().to_string()),
        ]))
        .with_kill_wait(Duration::from_secs(2));
    let mut api = AppPlan::new(
        "api".parse().unwrap(),
        RunnerKind::Host,
        Source::checkout(checkout.to_path_buf(), None),
    );
    let mut server = ProcessPlan::new(
        "server".parse().unwrap(),
        vec!["/bin/sh".into(), "-c".into(), "exec sleep 30".into()],
    );
    server.env.insert("GREETING".to_owned());
    server.env.insert("LANG".to_owned());
    server.optional_env.insert("LANG".to_owned());
    server.cwd = cwd.map(PathBuf::from);
    api.processes.push(server);
    let plan = Plan::new("reading-list".parse().unwrap(), id(), vec![api]).unwrap();
    (phase, plan)
}

/// The output of a command that `exec` ran with its standard output and
/// standard error in a file.
struct Ran {
    result: Result<ExitStatus, PhaseError>,
    output: String,
}

/// Runs `script` in `sh` in the context of `api/server` of `plan`, with
/// `source` as the environment, its output in a file in `scratch`.
fn exec_script(phase: &Phase, plan: &Plan, source: &Listed, script: &str, scratch: &Path) -> Ran {
    exec_script_with(phase, plan, source, script, scratch, Vec::new())
}

/// Runs `script` as [`exec_script`] does, with `variables` added to its
/// environment.
fn exec_script_with(
    phase: &Phase,
    plan: &Plan,
    source: &Listed,
    script: &str,
    scratch: &Path,
    variables: Vec<(VariableName, String)>,
) -> Ran {
    exec_run_with(
        phase,
        plan,
        source,
        vec!["/bin/sh".into(), "-c".into(), script.into()],
        scratch,
        variables,
    )
}

/// Runs `run` in the context of `api/server` of `plan`, with `source` as
/// the environment and `variables` added to it, its output in a file in
/// `scratch`.
fn exec_run_with(
    phase: &Phase,
    plan: &Plan,
    source: &Listed,
    run: Vec<String>,
    scratch: &Path,
    variables: Vec<(VariableName, String)>,
) -> Ran {
    let _ = scratch;
    let (io, output) = copied();
    let request = ExecRequest::new("api".parse().unwrap(), "server".parse().unwrap(), run, io)
        .with_variables(variables);
    let result = phase
        .exec(
            plan,
            request,
            source,
            Instant::now() + Duration::from_secs(10),
            &Cancel::new(),
        )
        .map(|finished| finished.exit_status());
    Ran {
        result,
        output: output.text(),
    }
}

/// What a command's copied output held, as phase gave it.
#[derive(Clone, Default)]
struct Output(Arc<Mutex<Vec<u8>>>);

impl Output {
    /// Returns the output as text.
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().unwrap()).into_owned()
    }

    /// Adds the bytes of one call that phase made.
    fn add(&self, bytes: &[u8]) {
        self.0.lock().unwrap().extend_from_slice(bytes);
    }
}

/// Returns streams whose output phase copies to the returned [`Output`].
fn copied() -> (ExecIo, Output) {
    let output = Output::default();
    let sink = output.clone();
    (ExecIo::copied(move |bytes| sink.add(bytes)), output)
}

/// Returns streams whose output phase copies and drops.
fn dropped() -> ExecIo {
    ExecIo::copied(|_| {})
}

/// Returns the stop of a run with `cancel`, a kill wait of `kill_wait` and
/// no deadline.
const fn stop(cancel: &Cancel, kill_wait: Duration) -> Stop<'_> {
    Stop {
        cancel,
        kill_wait,
        deadline: None,
    }
}

fn greeting() -> Listed {
    Listed(vec![("GREETING", "hello")])
}

#[test]
fn exec_returns_the_exit_code_of_a_host_command() {
    let state = tempfile::tempdir().unwrap();
    let checkout = tempfile::tempdir().unwrap();
    let (phase, plan) = world(state.path(), checkout.path(), None);

    let ran = exec_script(&phase, &plan, &greeting(), "exit 7", state.path());

    assert_eq!(ran.result.unwrap().code(), Some(7));
}

#[test]
fn exec_returns_the_signal_that_ended_a_host_command() {
    let state = tempfile::tempdir().unwrap();
    let checkout = tempfile::tempdir().unwrap();
    let (phase, plan) = world(state.path(), checkout.path(), None);

    let ran = exec_script(&phase, &plan, &greeting(), "kill -TERM $$", state.path());

    let status = ran.result.unwrap();
    assert_eq!(status.code(), None);
    assert_eq!(status.signal(), Some(15));
}

#[test]
fn a_host_command_receives_the_resolved_environment_and_nothing_else_of_the_callers() {
    let state = tempfile::tempdir().unwrap();
    let checkout = tempfile::tempdir().unwrap();
    let (phase, plan) = world(state.path(), checkout.path(), None);
    let script = "echo \"$GREETING lang=${LANG-unset} path=$PATH manifest=${CARGO_MANIFEST_DIR-unset} tmp=${TMPDIR-unset}\"";

    let without = exec_script(&phase, &plan, &greeting(), script, state.path());
    let with = exec_script(
        &phase,
        &plan,
        &Listed(vec![("GREETING", "hello"), ("LANG", "C")]),
        script,
        state.path(),
    );

    assert!(without.result.unwrap().success());
    assert_eq!(
        without.output,
        "hello lang=unset path=/usr/bin:/bin manifest=unset tmp=unset\n"
    );
    assert!(with.result.unwrap().success());
    assert_eq!(
        with.output,
        "hello lang=C path=/usr/bin:/bin manifest=unset tmp=unset\n"
    );
}

#[test]
fn a_host_command_receives_the_added_variables_and_a_declared_variable_keeps_its_value() {
    let state = tempfile::tempdir().unwrap();
    let checkout = tempfile::tempdir().unwrap();
    let (phase, plan) = world(state.path(), checkout.path(), None);
    let added = |name: &str, value: &str| (name.parse().unwrap(), value.to_owned());

    let ran = exec_script_with(
        &phase,
        &plan,
        &greeting(),
        "echo \"$CARGO_BUILD_JOBS $GREETING $PATH\"",
        state.path(),
        vec![
            added("CARGO_BUILD_JOBS", "3"),
            added("GREETING", "the job's value"),
            added("PATH", "/the/job/path"),
        ],
    );

    assert!(ran.result.unwrap().success());
    assert_eq!(ran.output, "3 hello /usr/bin:/bin\n");
}

#[test]
fn a_host_command_runs_in_its_processs_directory() {
    let state = tempfile::tempdir().unwrap();
    let checkout = tempfile::tempdir().unwrap();
    std::fs::create_dir(checkout.path().join("web")).unwrap();
    let (phase, plan) = world(state.path(), checkout.path(), Some("web"));

    let ran = exec_script(&phase, &plan, &greeting(), "pwd -P", state.path());

    assert!(ran.result.unwrap().success());
    assert_eq!(
        ran.output.trim_end(),
        checkout
            .path()
            .join("web")
            .canonicalize()
            .unwrap()
            .to_str()
            .unwrap()
    );
}

#[test]
fn exec_refuses_a_host_command_whose_required_variable_has_no_value_and_runs_nothing() {
    let state = tempfile::tempdir().unwrap();
    let checkout = tempfile::tempdir().unwrap();
    let (phase, plan) = world(state.path(), checkout.path(), None);
    let marker = state.path().join("ran");

    let ran = exec_script(
        &phase,
        &plan,
        &Listed(vec![("LANG", "C")]),
        &format!("touch '{}'", marker.display()),
        state.path(),
    );

    let error = ran.result.unwrap_err();
    assert_eq!(error.code(), "phase::environment");
    assert_eq!(
        std::error::Error::source(&error).unwrap().to_string(),
        "the environment source could not supply the variable GREETING"
    );
    assert!(!marker.exists());
}

#[test]
fn exec_writes_no_run_record() {
    let state = tempfile::tempdir().unwrap();
    let checkout = tempfile::tempdir().unwrap();
    let (phase, plan) = world(state.path(), checkout.path(), None);

    let ran = exec_script(&phase, &plan, &greeting(), "true", state.path());

    assert!(ran.result.unwrap().success());
    assert_eq!(RunStore::new(state.path()).read(&id()).unwrap(), None);
}

#[test]
fn exec_refuses_a_process_that_the_plan_lacks() {
    let state = tempfile::tempdir().unwrap();
    let checkout = tempfile::tempdir().unwrap();
    let (phase, plan) = world(state.path(), checkout.path(), None);
    let request = ExecRequest::new(
        "api".parse().unwrap(),
        "worker".parse().unwrap(),
        vec!["true".into()],
        ExecIo::Inherit { terminal: false },
    );

    let error = phase
        .exec(
            &plan,
            request,
            &greeting(),
            Instant::now() + Duration::from_secs(5),
            &Cancel::new(),
        )
        .unwrap_err();

    assert_eq!(error.code(), "phase::select::unknown");
    assert_eq!(error.to_string(), "the plan has no api/worker");
}

#[test]
fn exec_waits_for_the_lifecycle_lock_until_its_deadline() {
    let state = tempfile::tempdir().unwrap();
    let checkout = tempfile::tempdir().unwrap();
    let (phase, plan) = world(state.path(), checkout.path(), None);
    let store = RunStore::new(state.path());
    let held = store.lock(&id(), Duration::ZERO).unwrap();
    let marker = state.path().join("ran");

    let request = ExecRequest::new(
        "api".parse().unwrap(),
        "server".parse().unwrap(),
        vec!["touch".into(), marker.display().to_string()],
        ExecIo::Inherit { terminal: false },
    );
    let busy = phase.exec(
        &plan,
        request,
        &greeting(),
        Instant::now() + Duration::from_millis(100),
        &Cancel::new(),
    );

    assert_eq!(busy.unwrap_err().code(), "phase::lock::busy");
    assert!(!marker.exists());
    drop(held);
}

/// Returns the request to create the file `marker` in the context of
/// `api/server`.
fn touches(marker: &Path) -> ExecRequest {
    ExecRequest::new(
        "api".parse().unwrap(),
        "server".parse().unwrap(),
        vec!["touch".into(), marker.display().to_string()],
        ExecIo::Inherit { terminal: false },
    )
}

#[test]
fn a_cancel_during_the_wait_for_the_lifecycle_lock_starts_nothing() {
    let state = tempfile::tempdir().unwrap();
    let checkout = tempfile::tempdir().unwrap();
    let (phase, plan) = world(state.path(), checkout.path(), None);
    let held = RunStore::new(state.path())
        .lock(&id(), Duration::ZERO)
        .unwrap();
    let marker = state.path().join("ran");
    let cancel = Cancel::new();
    let setter = cancel.clone();
    let canceller = std::thread::spawn(move || {
        crate::clock::pause(Duration::from_millis(200));
        setter.cancel();
    });
    let begun = Instant::now();

    let ended = phase
        .exec(
            &plan,
            touches(&marker),
            &greeting(),
            begun + Duration::from_secs(30),
            &cancel,
        )
        .map(|finished| finished.exit_status());
    let waited = begun.elapsed();

    canceller.join().unwrap();
    drop(held);
    assert_eq!(ended.unwrap().signal(), Some(15));
    assert!(
        waited < Duration::from_secs(15),
        "exec returned after {waited:?}"
    );
    assert!(!marker.exists());
}

#[test]
fn exec_runs_its_command_once_the_lifecycle_lock_is_free() {
    let state = tempfile::tempdir().unwrap();
    let checkout = tempfile::tempdir().unwrap();
    let (phase, plan) = world(state.path(), checkout.path(), None);
    let held = RunStore::new(state.path())
        .lock(&id(), Duration::ZERO)
        .unwrap();
    let marker = state.path().join("ran");
    let holder = std::thread::spawn(move || {
        crate::clock::pause(Duration::from_millis(200));
        drop(held);
    });

    let ended = phase
        .exec(
            &plan,
            touches(&marker),
            &greeting(),
            Instant::now() + Duration::from_secs(30),
            &Cancel::new(),
        )
        .map(|finished| finished.exit_status());

    holder.join().unwrap();
    assert_eq!(ended.unwrap().code(), Some(0));
    assert!(marker.exists());
}

#[test]
fn a_command_cancelled_before_it_starts_never_runs() {
    let scratch = tempfile::tempdir().unwrap();
    let marker = scratch.path().join("ran");
    #[expect(
        clippy::disallowed_methods,
        reason = "the test builds a command for the exec runner"
    )]
    let mut command = Command::new("touch");
    command.arg(&marker);
    let cancel = Cancel::new();
    cancel.cancel();

    let status = run(
        command,
        Session::Caller,
        ExecIo::Inherit { terminal: false },
        &stop(&cancel, Duration::from_secs(2)),
    )
    .unwrap()
    .exit_status();

    assert_eq!(status.signal(), Some(15));
    assert!(!marker.exists());
}

#[test]
fn a_cancelled_command_is_stopped_with_term() {
    #[expect(
        clippy::disallowed_methods,
        reason = "the test builds a command for the exec runner"
    )]
    let mut command = Command::new("/bin/sh");
    command.args(["-c", "exec sleep 30"]);
    let cancel = Cancel::new();
    let setter = cancel.clone();
    let canceller = std::thread::spawn(move || {
        crate::clock::pause(Duration::from_millis(200));
        setter.cancel();
    });
    let status = run(
        command,
        Session::Caller,
        dropped(),
        &stop(&cancel, Duration::from_secs(2)),
    )
    .unwrap()
    .exit_status();

    canceller.join().unwrap();
    assert_eq!(status.signal(), Some(15));
}

#[test]
fn a_command_that_cannot_start_is_reported_by_name() {
    let state = tempfile::tempdir().unwrap();
    let checkout = tempfile::tempdir().unwrap();
    let (phase, plan) = world(state.path(), checkout.path(), None);
    let request = ExecRequest::new(
        "api".parse().unwrap(),
        "server".parse().unwrap(),
        vec!["/nonexistent/program".into()],
        ExecIo::Inherit { terminal: false },
    );

    let error = phase
        .exec(
            &plan,
            request,
            &greeting(),
            Instant::now() + Duration::from_secs(5),
            &Cancel::new(),
        )
        .unwrap_err();

    assert_eq!(error.code(), "phase::exec::unstartable");
    assert!(!error.to_string().contains("hello"), "{error}");
}

#[test]
fn a_cancel_kills_a_group_member_that_ignores_term_after_the_leader_exits() {
    let scratch = tempfile::tempdir().unwrap();
    let pid_file = scratch.path().join("member.pid");
    #[expect(
        clippy::disallowed_methods,
        reason = "the test builds a command for the exec runner"
    )]
    let mut command = Command::new("/bin/sh");
    command.args([
        "-c",
        &format!(
            "sh -c 'trap \"\" TERM; echo $$ > \"{}\"; while :; do sleep 1; done' & wait",
            pid_file.display()
        ),
    ]);
    let cancel = Cancel::new();
    let setter = cancel.clone();
    let watched = pid_file.clone();
    let canceller = std::thread::spawn(move || {
        while std::fs::read_to_string(&watched).map_or(true, |text| !text.ends_with('\n')) {
            crate::clock::pause(Duration::from_millis(20));
        }
        setter.cancel();
    });
    run(
        command,
        Session::Caller,
        dropped(),
        &stop(&cancel, Duration::from_millis(300)),
    )
    .unwrap();

    canceller.join().unwrap();
    let member: i32 = std::fs::read_to_string(&pid_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let member = rustix::process::Pid::from_raw(member).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while rustix::process::test_kill_process(member).is_ok() {
        assert!(
            Instant::now() < deadline,
            "the member that ignores TERM outlived the run"
        );
        crate::clock::pause(Duration::from_millis(20));
    }
}

/// Waits until `output` holds a line that is a number, and returns the
/// process id that the first such line names.
fn first_pid(output: &Output) -> rustix::process::Pid {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        // A sandboxed command's launcher is this test binary, whose test
        // harness prints lines of its own first.
        let text = output.text();
        let pid = text
            .lines()
            .find_map(|line| line.trim().parse::<i32>().ok());
        if let Some(pid) = pid {
            return rustix::process::Pid::from_raw(pid).unwrap();
        }
        assert!(Instant::now() < deadline, "the command printed no pid");
        crate::clock::pause(Duration::from_millis(20));
    }
}

/// Asserts that the process `pid` ends within five seconds.
fn assert_ends(pid: rustix::process::Pid, what: &str) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while rustix::process::test_kill_process(pid).is_ok() {
        assert!(Instant::now() < deadline, "{what}");
        crate::clock::pause(Duration::from_millis(20));
    }
}

/// Returns the command `sh -c script`.
fn shell(script: &str) -> Command {
    #[expect(
        clippy::disallowed_methods,
        reason = "the test builds a command for the exec runner"
    )]
    let mut command = Command::new("/bin/sh");
    command.args(["-c", script]);
    command
}

#[test]
fn a_cancelled_command_with_copied_output_leaves_no_process_of_its_group() {
    let (io, output) = copied();
    let cancel = Cancel::new();
    let setter = cancel.clone();
    let watched = output.clone();
    let canceller = std::thread::spawn(move || {
        let pid = first_pid(&watched);
        setter.cancel();
        pid
    });

    let finished = run(
        shell("sleep 30 & echo $!; wait"),
        Session::Caller,
        io,
        &stop(&cancel, Duration::from_secs(2)),
    )
    .unwrap();

    let child = canceller.join().unwrap();
    assert_eq!(finished.outcome(), ExecOutcome::Cancelled);
    assert_ends(child, "the command's child survived the cancel");
}

#[test]
fn an_output_function_that_panics_makes_the_command_unstartable_and_is_not_called_again() {
    let state = tempfile::tempdir().unwrap();
    let checkout = tempfile::tempdir().unwrap();
    let (phase, plan) = world(state.path(), checkout.path(), None);
    let calls = Arc::new(Mutex::new(0_u32));
    let counted = Arc::clone(&calls);
    let io = ExecIo::copied(move |_| {
        *counted.lock().unwrap() += 1;
        panic!("the output function fails");
    });
    // The first line reaches the function, and the end of standard error,
    // which has no line end, is left for after the command ends.
    let request = ExecRequest::new(
        "api".parse().unwrap(),
        "server".parse().unwrap(),
        vec![
            "/bin/sh".into(),
            "-c".into(),
            "echo a-line; printf no-line-end >&2".into(),
        ],
        io,
    );

    let ended = phase.exec(
        &plan,
        request,
        &greeting(),
        Instant::now() + Duration::from_secs(10),
        &Cancel::new(),
    );

    assert_eq!(ended.unwrap_err().code(), "phase::exec::unstartable");
    assert_eq!(*calls.lock().unwrap(), 1);
}

#[test]
fn the_scope_of_a_command_follows_its_session_its_streams_and_the_callers_terminal() {
    use crumbkit_process::Scope;

    use super::child::{Terminals, scope};

    let none = Terminals {
        stream: false,
        controlling: false,
    };
    let controlling = Terminals {
        stream: false,
        controlling: true,
    };
    let stream = Terminals {
        stream: true,
        controlling: true,
    };
    let inherit = |terminal| ExecIo::Inherit { terminal };
    let rows = [
        (Session::Caller, inherit(false), none, Scope::Group),
        (Session::Caller, inherit(false), controlling, Scope::Child),
        (Session::Caller, inherit(false), stream, Scope::Child),
        (Session::Caller, inherit(true), none, Scope::Child),
        (Session::Caller, dropped(), stream, Scope::Group),
        (Session::Own, inherit(false), none, Scope::Session),
        (Session::Own, inherit(false), controlling, Scope::Session),
        (Session::Own, dropped(), stream, Scope::Session),
    ];

    for (session, io, terminals, expected) in rows {
        let found = scope(session, &io, || terminals);
        assert_eq!(found, expected, "{session:?} {io:?} {terminals:?}");
    }
}

#[test]
fn a_command_without_a_terminal_that_exits_leaves_no_background_process_and_reports_it() {
    let (io, output) = copied();

    let finished = run(
        shell("sleep 30 & echo $!"),
        Session::Caller,
        io,
        &stop(&Cancel::new(), Duration::from_secs(2)),
    )
    .unwrap();

    assert_eq!(finished.outcome(), ExecOutcome::Ended);
    assert_eq!(finished.status(), crumbkit_process::Status::Code(0));
    assert!(finished.survivors(), "the run did not report the survivor");
    assert_ends(
        first_pid(&output),
        "the background process outlived the command",
    );
}

#[test]
fn a_command_past_its_deadline_ends_timed_out_with_its_group() {
    let (io, output) = copied();
    let cancel = Cancel::new();

    let finished = run(
        shell("sleep 30 & echo $!; wait"),
        Session::Caller,
        io,
        &Stop {
            cancel: &cancel,
            kill_wait: Duration::from_secs(2),
            deadline: Some(Instant::now() + Duration::from_millis(500)),
        },
    )
    .unwrap();

    assert_eq!(finished.outcome(), ExecOutcome::TimedOut);
    assert_eq!(finished.status(), crumbkit_process::Status::Signal(15));
    assert!(!finished.survivors());
    assert_ends(
        first_pid(&output),
        "the command's child outlived the deadline",
    );
}

#[test]
fn copied_output_keeps_each_line_whole_across_both_streams() {
    let (io, output) = copied();
    let script = "i=0; while [ $i -lt 20 ]; do \
         printf 'out-%s-' $i; sleep 0.01; printf 'err-%s-' $i >&2; sleep 0.01; \
         printf 'end\n'; sleep 0.01; printf 'end\n' >&2; i=$((i + 1)); done; \
         printf 'last-out'; printf 'last-err' >&2";

    let finished = run(
        shell(script),
        Session::Caller,
        io,
        &stop(&Cancel::new(), Duration::from_secs(2)),
    )
    .unwrap();

    assert_eq!(finished.outcome(), ExecOutcome::Ended);
    let text = output.text();
    let lines: Vec<&str> = text.lines().collect();
    for i in 0..20 {
        assert!(lines.contains(&format!("out-{i}-end").as_str()), "{text}");
        assert!(lines.contains(&format!("err-{i}-end").as_str()), "{text}");
    }
    assert!(lines.contains(&"last-out"), "{text}");
    assert!(lines.contains(&"last-err"), "{text}");
    assert_eq!(lines.len(), 42, "{text}");
}

#[test]
fn a_cancel_before_the_start_starts_nothing_and_reports_term() {
    let scratch = tempfile::tempdir().unwrap();
    let marker = scratch.path().join("ran");
    let cancel = Cancel::new();
    cancel.cancel();

    let finished = run(
        shell(&format!("touch '{}'", marker.display())),
        Session::Caller,
        dropped(),
        &stop(&cancel, Duration::from_secs(2)),
    )
    .unwrap();

    assert_eq!(finished.outcome(), ExecOutcome::Cancelled);
    assert_eq!(finished.status(), crumbkit_process::Status::Signal(15));
    assert!(!finished.survivors());
    assert!(!marker.exists());
}
