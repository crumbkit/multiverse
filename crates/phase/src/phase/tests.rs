#![expect(
    clippy::disallowed_methods,
    reason = "the tests read the real clock and the files and directories that they and the code under test write"
)]

use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use super::{DEFAULT_KILL_WAIT, DEFAULT_LOCK_WAIT, DEFAULT_START_GRACE, Phase, UpDeadlines};
use crate::AppliedEnvironment;
use crate::cancel::Cancel;
use crate::env::{EnvironmentError, EnvironmentSource};
use crate::error::{Operation, PhaseError};
use crate::logs::{LineSink, LogLine, LogRequest};
use crate::name::{AppName, ProcessName, WorkspaceId};
use crate::plan::Plan;
use crate::record::store::RunStore;
use crate::select::Selection;

mod oneshot;

struct Unused;

impl EnvironmentSource for Unused {
    fn resolve(
        &self,
        app: &AppName,
        _process: &ProcessName,
        _deadline: Instant,
    ) -> Result<Box<dyn AppliedEnvironment>, EnvironmentError> {
        Err(EnvironmentError::new(
            app.to_string(),
            "test".into(),
            "the test resolves nothing".into(),
        ))
    }
}

impl LineSink for Unused {
    fn line(&mut self, _line: &LogLine<'_>) -> ControlFlow<()> {
        ControlFlow::Break(())
    }
}

fn id() -> WorkspaceId {
    "0b9f3c8e".parse().unwrap()
}

fn plan() -> Plan {
    Plan::new("reading-list".parse().unwrap(), id(), Vec::new()).unwrap()
}

#[test]
fn a_new_phase_keeps_its_state_directory_and_the_default_waits() {
    let phase = Phase::new(PathBuf::from("/state/phase"));

    assert_eq!(phase.state_dir(), Path::new("/state/phase"));
    assert_eq!(phase.lock_wait(), DEFAULT_LOCK_WAIT);
    assert_eq!(phase.start_grace(), DEFAULT_START_GRACE);
    assert_eq!(phase.kill_wait(), DEFAULT_KILL_WAIT);
}

#[test]
fn a_workspaces_run_record_is_the_path_that_the_run_store_keeps_it_at() {
    let phase = Phase::new(PathBuf::from("/state/phase"));

    assert_eq!(
        phase.run_record(&id()),
        Path::new("/state/phase/runs/0b9f3c8e.json")
    );
    assert_eq!(
        phase.run_record(&id()),
        RunStore::new(phase.state_dir()).path(&id())
    );
}

#[test]
fn a_phase_takes_other_waits_from_its_builder() {
    let phase = Phase::new(PathBuf::from("/state/phase"))
        .with_lock_wait(Duration::from_millis(1))
        .with_start_grace(Duration::from_millis(2))
        .with_kill_wait(Duration::from_millis(3));

    assert_eq!(phase.lock_wait(), Duration::from_millis(1));
    assert_eq!(phase.start_grace(), Duration::from_millis(2));
    assert_eq!(phase.kill_wait(), Duration::from_millis(3));
}

#[test]
fn a_workspace_without_a_record_is_stopped_and_has_no_log() {
    let state = tempfile::tempdir().unwrap();
    let phase = Phase::new(state.path().to_path_buf());

    let status = phase.status(&id(), None).unwrap();
    assert_eq!(status.state, crate::WorkspaceState::Stopped);
    assert!(status.rows.is_empty());
    let request = LogRequest::new("api".parse().unwrap(), "server".parse().unwrap());
    assert!(matches!(
        phase.logs(&id(), &request, &mut Unused),
        Err(PhaseError::UnknownTarget { .. })
    ));
}

#[test]
fn up_and_down_of_an_empty_plan_start_and_stop_nothing() {
    let state = tempfile::tempdir().unwrap();
    let phase = Phase::new(state.path().to_path_buf());
    let soon = Instant::now() + Duration::from_secs(5);

    let up = phase
        .up(
            &plan(),
            &Selection::All,
            &Unused,
            UpDeadlines::new(soon, soon),
            &Cancel::new(),
        )
        .unwrap();
    let down = phase.down(&id(), &Selection::All, soon).unwrap();

    assert!(up.apps.is_empty());
    assert!(down.apps.is_empty());
}

/// The full name of the keeper tests' test that runs a keeper when this
/// test binary is started as one.
const KEEPER_ENTRY: &str =
    "engine::keeper::tests::the_test_binary_runs_a_keeper_when_it_is_started_as_one";

/// An environment source that gives each process `GREETING`.
struct Greeting;

impl EnvironmentSource for Greeting {
    fn resolve(
        &self,
        _app: &AppName,
        _process: &ProcessName,
        _deadline: Instant,
    ) -> Result<Box<dyn AppliedEnvironment>, EnvironmentError> {
        Ok(Box::new(GreetingValue))
    }
}

/// The environment that holds `GREETING`.
struct GreetingValue;

impl AppliedEnvironment for GreetingValue {
    fn names(&self) -> std::collections::BTreeSet<String> {
        std::collections::BTreeSet::from(["GREETING".to_owned()])
    }

    fn expires_at(&self) -> Option<std::time::SystemTime> {
        None
    }

    fn digest(&self, key: &[u8; 32]) -> [u8; 32] {
        *key
    }

    fn apply_as(
        &self,
        command: &mut std::process::Command,
        reference: &dyn Fn(&str) -> Option<String>,
    ) {
        if let Some(name) = reference("GREETING") {
            command.env(name, "hello");
        }
    }
}

/// A phase whose keeper is this test binary, and the plan of one app,
/// `api`, whose process `server` writes `ready hello` and then sleeps.
fn real_keeper(state: &std::path::Path, checkout: &std::path::Path) -> (Phase, Plan) {
    real_keeper_running(
        state,
        checkout,
        "echo \"ready $GREETING\"; exec sleep 30",
        Some("^ready hello$"),
        &[],
    )
}

/// A phase whose keeper is this test binary, and the plan of one app,
/// `api`, whose process `server` receives `GREETING` and the optional
/// variables `optional`, runs `script` in `sh`, and is ready once its log
/// matches `ready`, or has no readiness probe when `ready` is `None`.
fn real_keeper_running(
    state: &std::path::Path,
    checkout: &std::path::Path,
    script: &str,
    ready: Option<&str>,
    optional: &[&str],
) -> (Phase, Plan) {
    use crate::plan::probe::{Probe, ProbeCheck};
    use crate::plan::{AppPlan, ProcessPlan, RunnerKind};
    use crate::source::Source;

    let phase = Phase::new(state.to_path_buf())
        .with_keeper(
            std::env::current_exe().unwrap(),
            ["--exact", "--nocapture", "--", KEEPER_ENTRY, "keep"]
                .into_iter()
                .map(std::ffi::OsString::from)
                .collect(),
        )
        .with_inherited(std::collections::BTreeMap::from([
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
        vec!["/bin/sh".into(), "-c".into(), script.into()],
    );
    server.env.insert("GREETING".to_owned());
    for name in optional {
        server.env.insert((*name).to_owned());
        server.optional_env.insert((*name).to_owned());
    }
    server.ready = ready.map(|ready| Probe::new(ProbeCheck::log(ready.to_owned())));
    api.processes.push(server);
    let plan = Plan::new("reading-list".parse().unwrap(), id(), vec![api]).unwrap();
    (phase, plan)
}

#[test]
fn up_starts_a_host_process_under_a_real_keeper_and_down_stops_it() {
    use crate::engine::host::HostRunner as _;
    use crate::record::process::{Identity, System};
    use crate::report::AppOutcome;

    let state = tempfile::tempdir().unwrap();
    let checkout = tempfile::tempdir().unwrap();
    let (phase, plan) = real_keeper(state.path(), checkout.path());
    let soon = Instant::now() + Duration::from_secs(30);

    let up = phase
        .up(
            &plan,
            &Selection::All,
            &Greeting,
            UpDeadlines::new(soon, soon),
            &Cancel::new(),
        )
        .unwrap();

    assert_eq!(up.apps[0].outcome, AppOutcome::Started, "{up:?}");
    let record = RunStore::new(state.path()).read(&id()).unwrap().unwrap();
    let app = record.processes[0].host.clone().unwrap();
    assert_eq!(System.identity(&app).unwrap(), Identity::Ours);

    let down = phase.down(&id(), &Selection::All, soon).unwrap();

    assert_eq!(down.apps[0].outcome, AppOutcome::Stopped, "{down:?}");
    assert_eq!(RunStore::new(state.path()).read(&id()).unwrap(), None);
    assert!(matches!(
        System.identity(&app).unwrap(),
        Identity::Gone | Identity::Reused
    ));
}

/// Waits until the keeper's diagnostic log in `state` holds `line`, and
/// fails the test after 10 seconds.
fn keeper_noted(state: &std::path::Path, line: &str) {
    let log = state
        .join("logs")
        .join(id().as_str())
        .join("api.server.keeper.log");
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let noted = std::fs::read_to_string(&log).unwrap_or_default();
        if noted.contains(line) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "the keeper never noted {line:?}: {noted}"
        );
        crate::clock::pause(Duration::from_millis(20));
    }
}

#[test]
fn a_real_keepers_note_of_its_first_start_keeps_the_readiness_that_up_recorded() {
    use crate::status::ProcessState;

    for ready in [Some("^ready hello$"), None] {
        let state = tempfile::tempdir().unwrap();
        let checkout = tempfile::tempdir().unwrap();
        let (phase, plan) = real_keeper_running(
            state.path(),
            checkout.path(),
            "echo \"ready $GREETING\"; exec sleep 30",
            ready,
            &[],
        );
        let soon = Instant::now() + Duration::from_secs(30);
        phase
            .up(
                &plan,
                &Selection::All,
                &Greeting,
                UpDeadlines::new(soon, soon),
                &Cancel::new(),
            )
            .unwrap();

        // The keeper writes its note of the first start once `up` has
        // released the lifecycle lock.
        keeper_noted(state.path(), "already names process");

        let record = RunStore::new(state.path()).read(&id()).unwrap().unwrap();
        assert!(record.processes[0].ready.is_some(), "{ready:?}: {record:?}");
        let status = phase.status(&id(), Some(&plan)).unwrap();
        assert_eq!(status.rows[0].state, ProcessState::Ready, "{ready:?}");
        phase.down(&id(), &Selection::All, soon).unwrap();
    }
}

#[test]
fn down_of_a_real_keeper_does_not_wait_for_the_keepers_record_writes() {
    use crate::report::AppOutcome;

    let state = tempfile::tempdir().unwrap();
    let checkout = tempfile::tempdir().unwrap();
    let (phase, plan) = real_keeper(state.path(), checkout.path());
    let soon = Instant::now() + Duration::from_secs(30);
    phase
        .up(
            &plan,
            &Selection::All,
            &Greeting,
            UpDeadlines::new(soon, soon),
            &Cancel::new(),
        )
        .unwrap();

    let down = phase.down(&id(), &Selection::All, soon).unwrap();

    assert_eq!(down.apps[0].outcome, AppOutcome::Stopped, "{down:?}");
    // The keeper asked for the lock once while `down` held it, and dropped
    // its writes instead of waiting.
    let diagnostics = std::fs::read_to_string(
        state
            .path()
            .join("logs")
            .join(id().as_str())
            .join("api.server.keeper.log"),
    )
    .unwrap();
    assert!(
        diagnostics.contains("another operation holds the lifecycle lock"),
        "{diagnostics}"
    );
}

#[test]
fn a_not_built_error_names_the_operation() {
    let error = PhaseError::NotBuilt {
        operation: Operation::Sweep,
    };
    assert_eq!(
        error.to_string(),
        "phase cannot sweep yet, because it is not built"
    );
}

#[test]
fn sweeping_a_workspace_with_no_run_record_finds_nothing() {
    let state = tempfile::tempdir().unwrap();
    let phase = Phase::new(state.path().to_path_buf());

    let swept = phase.sweep(&id(), false).unwrap();

    assert!(swept.items.is_empty());
    assert!(swept.objects.is_empty());
}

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
    fn names(&self) -> std::collections::BTreeSet<String> {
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

    fn apply_as(
        &self,
        command: &mut std::process::Command,
        reference: &dyn Fn(&str) -> Option<String>,
    ) {
        for (name, value) in &self.values {
            if let Some(reference) = reference(name) {
                command.env(reference, value);
            }
        }
    }
}

/// The script of a host process that writes its greeting and its `LANG`,
/// or `unset`, and then sleeps.
const GREET_LANG: &str = "echo \"ready $GREETING lang=${LANG-unset}\"; exec sleep 30";

/// Starts the plan of [`real_keeper_running`] in `state` with the
/// optional `LANG` from `source`, ready once its log matches `ready`, and
/// returns the result of `up` and the recorded plan hash of the process.
/// It stops the app again before it returns.
fn up_with_optional_lang(
    state: &std::path::Path,
    checkout: &std::path::Path,
    source: &Listed,
    ready: &str,
) -> (
    Result<crate::report::Report, PhaseError>,
    Option<crate::record::run::PlanHash>,
) {
    let (phase, plan) = real_keeper_running(state, checkout, GREET_LANG, Some(ready), &["LANG"]);
    let soon = Instant::now() + Duration::from_secs(30);
    let up = phase.up(
        &plan,
        &Selection::All,
        source,
        UpDeadlines::new(soon, soon),
        &Cancel::new(),
    );
    let hash = RunStore::new(state)
        .read(&id())
        .unwrap()
        .and_then(|record| {
            record
                .processes
                .first()
                .and_then(|entry| entry.plan_hash.clone())
        });
    phase.down(&id(), &Selection::All, soon).unwrap();
    (up, hash)
}

#[test]
fn an_optional_variable_that_has_a_value_reaches_a_host_process() {
    use crate::report::AppOutcome;
    let state = tempfile::tempdir().unwrap();
    let checkout = tempfile::tempdir().unwrap();

    let (up, _) = up_with_optional_lang(
        state.path(),
        checkout.path(),
        &Listed::of(&[("GREETING", "hello"), ("LANG", "C")]),
        "^ready hello lang=C$",
    );

    let up = up.unwrap();
    assert_eq!(up.apps[0].outcome, AppOutcome::Started, "{up:?}");
}

#[test]
fn an_absent_optional_variable_is_unset_in_a_host_process_and_the_start_succeeds() {
    use crate::report::AppOutcome;
    let state = tempfile::tempdir().unwrap();
    let checkout = tempfile::tempdir().unwrap();

    let (up, _) = up_with_optional_lang(
        state.path(),
        checkout.path(),
        &Listed::of(&[("GREETING", "hello")]),
        "^ready hello lang=unset$",
    );

    let up = up.unwrap();
    assert_eq!(up.apps[0].outcome, AppOutcome::Started, "{up:?}");
}

#[test]
fn a_host_process_records_one_plan_hash_whether_or_not_the_shell_sets_an_optional_variable() {
    // Both starts use one plan, as a caller that declares LANG optional
    // builds whether or not its shell sets LANG.
    let state = tempfile::tempdir().unwrap();
    let checkout = tempfile::tempdir().unwrap();
    let (up, with_lang) = up_with_optional_lang(
        state.path(),
        checkout.path(),
        &Listed::of(&[("GREETING", "hello"), ("LANG", "C")]),
        "^ready hello lang=",
    );
    up.unwrap();

    let (up, without) = up_with_optional_lang(
        state.path(),
        checkout.path(),
        &Listed::of(&[("GREETING", "hello")]),
        "^ready hello lang=",
    );

    up.unwrap();
    assert!(with_lang.is_some());
    assert_eq!(with_lang, without);
}

#[test]
fn a_required_variable_that_the_source_cannot_supply_fails_a_host_start_as_before() {
    let state = tempfile::tempdir().unwrap();
    let checkout = tempfile::tempdir().unwrap();
    let mut source = Listed::of(&[("LANG", "C")]);
    source.refused = Some("GREETING");

    let (up, _) = up_with_optional_lang(state.path(), checkout.path(), &source, "^ready");

    let error = up.unwrap_err();
    assert_eq!(error.code(), "phase::environment");
    assert!(
        std::error::Error::source(&error)
            .unwrap()
            .to_string()
            .contains("GREETING"),
        "{error}"
    );
}

#[test]
fn a_source_that_leaves_out_a_required_variable_fails_a_host_start() {
    let state = tempfile::tempdir().unwrap();
    let checkout = tempfile::tempdir().unwrap();

    let (up, hash) = up_with_optional_lang(
        state.path(),
        checkout.path(),
        &Listed::of(&[("LANG", "C")]),
        "^ready",
    );

    let error = up.unwrap_err();
    assert_eq!(error.code(), "phase::environment");
    assert_eq!(
        std::error::Error::source(&error).unwrap().to_string(),
        "the environment source could not supply the variable GREETING"
    );
    assert_eq!(hash, None);
}

/// Starts a sandboxed app through a phase whose state lies inside a
/// directory that the host program protects, as mxv's does: mxv protects
/// its state directory and its mirrors, and phase's state is
/// `<mxv state>/phase`. The app must start under the sandbox and write its
/// own state directory.
#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn a_sandboxed_app_starts_when_the_host_program_protects_the_directory_that_holds_phases_state() {
    use crate::plan::Permissions;
    use crate::report::AppOutcome;
    use crate::sandbox::{Platform, platform};

    if !matches!(platform(), Platform::Available(_)) {
        return;
    }
    // The per-user temporary directory is protected, so the test's files
    // lie in the build's target directory.
    let target = std::env::current_exe()
        .unwrap()
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("sandbox-fixtures");
    std::fs::create_dir_all(&target).unwrap();
    let root = tempfile::Builder::new()
        .prefix("phase-")
        .tempdir_in(target)
        .unwrap();
    let root = root.path().canonicalize().unwrap();
    let mxv_state = root.join("state/mxv");
    let mirrors = root.join("data/mxv/mirrors");
    let workspace = root.join("data/mxv/workspaces/reading-list");
    let checkout = workspace.join("api");
    for dir in [&mxv_state, &mirrors, &checkout] {
        std::fs::create_dir_all(dir).unwrap();
    }
    let (phase, plan) = real_keeper_running(
        &mxv_state.join("phase"),
        &checkout,
        "echo state > \"$TMPDIR/../state/file\" && echo \"ready $GREETING\"; exec sleep 30",
        Some("^ready hello$"),
        &[],
    );
    let phase = phase.with_protected(vec![mxv_state.clone(), mirrors]);
    let mut apps = plan.apps().to_vec();
    apps[0].permissions = Some(Permissions::default());
    let plan = Plan::new(plan.workspace().clone(), id(), apps)
        .unwrap()
        .with_workspace_dir(workspace.clone(), vec![workspace.join("mxv.toml")]);
    let soon = Instant::now() + Duration::from_secs(30);

    let up = phase
        .up(
            &plan,
            &Selection::All,
            &Greeting,
            UpDeadlines::new(soon, soon),
            &Cancel::new(),
        )
        .unwrap();

    assert_eq!(up.apps[0].outcome, AppOutcome::Started, "{up:?}");
    let record = RunStore::new(&mxv_state.join("phase"))
        .read(&id())
        .unwrap()
        .unwrap();
    let Platform::Available(sandboxing) = platform() else {
        panic!("the test returned above when no sandbox is available");
    };
    assert_eq!(record.processes[0].sandbox, Some(sandboxing));
    let dirs =
        crate::sandbox::AppDirs::of(&mxv_state.join("phase"), &id(), &"api".parse().unwrap());
    assert_eq!(
        std::fs::read_to_string(dirs.state.join("file")).unwrap(),
        "state\n"
    );
    phase.down(&id(), &Selection::All, soon).unwrap();
}

#[test]
fn up_refuses_an_own_server_without_permissions_in_place_of_running_it_unsandboxed() {
    let state = tempfile::tempdir().unwrap();
    let checkout = tempfile::tempdir().unwrap();
    let (phase, plan) = real_keeper(state.path(), checkout.path());
    let mut apps = plan.apps().to_vec();
    apps[0].own_server = Some(crate::plan::OwnServer::new(false));
    let plan = Plan::new(plan.workspace().clone(), id(), apps).unwrap();
    let soon = Instant::now() + Duration::from_secs(30);

    let up = phase.up(
        &plan,
        &Selection::All,
        &Greeting,
        UpDeadlines::new(soon, soon),
        &Cancel::new(),
    );

    let shown = format!("{up:?}");
    assert!(shown.contains("runs only under the sandbox"), "{shown}");
}

/// Starts an unsandboxed app under a real keeper, adds `[permissions]` to
/// its plan, and runs `up` again. `up` must restart the running process
/// under Seatbelt, so `status` shows it sandboxed with a new pid.
#[cfg(target_os = "macos")]
#[test]
fn up_restarts_a_running_unsandboxed_process_under_seatbelt_once_its_app_declares_permissions() {
    use crate::plan::Permissions;
    use crate::record::Handle;
    use crate::report::{AppOutcome, Note};
    use crate::sandbox::{Platform, Sandboxing, platform};

    let Platform::Available(seatbelt) = platform() else {
        return;
    };
    // The per-user temporary directory is protected, so the test's files
    // lie in the build's target directory.
    let target = std::env::current_exe()
        .unwrap()
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("sandbox-fixtures");
    std::fs::create_dir_all(&target).unwrap();
    let root = tempfile::Builder::new()
        .prefix("phase-")
        .tempdir_in(target)
        .unwrap();
    let root = root.path().canonicalize().unwrap();
    let state = root.join("state");
    let workspace = root.join("workspaces/reading-list");
    let checkout = workspace.join("api");
    std::fs::create_dir_all(&checkout).unwrap();
    let (phase, plan) = real_keeper(&state, &checkout);
    let plan = Plan::new(plan.workspace().clone(), id(), plan.apps().to_vec())
        .unwrap()
        .with_workspace_dir(workspace.clone(), vec![workspace.join("mxv.toml")]);
    let mut apps = plan.apps().to_vec();
    apps[0].permissions = Some(Permissions::default());
    let sandboxed = Plan::new(plan.workspace().clone(), id(), apps)
        .unwrap()
        .with_workspace_dir(workspace.clone(), vec![workspace.join("mxv.toml")]);
    let soon = Instant::now() + Duration::from_secs(30);
    let up = |plan: &Plan| {
        phase
            .up(
                plan,
                &Selection::All,
                &Greeting,
                UpDeadlines::new(soon, soon),
                &Cancel::new(),
            )
            .unwrap()
    };
    let row = |plan: &Plan| phase.status(&id(), Some(plan)).unwrap().rows[0].clone();

    let first = up(&plan);
    let before = row(&plan);
    let second = up(&sandboxed);
    let after = row(&sandboxed);
    let third = up(&sandboxed);
    let last = row(&sandboxed);
    phase.down(&id(), &Selection::All, soon).unwrap();

    assert_eq!(first.apps[0].outcome, AppOutcome::Started, "{first:?}");
    assert!(
        matches!(before.sandbox, Some(Sandboxing::Unsandboxed { .. })),
        "{before:?}"
    );
    assert_eq!(second.apps[0].outcome, AppOutcome::Restarted, "{second:?}");
    assert_eq!(
        second.apps[0].notes,
        vec![Note::plan_changed(
            &"api".parse().unwrap(),
            "server".parse().unwrap()
        )]
    );
    assert_eq!(after.sandbox, Some(seatbelt), "{after:?}");
    let pid = |row: &crate::status::StatusRow| match row.handle {
        Some(Handle::Pid { pid, .. }) => pid,
        ref other => panic!("the row names no pid: {other:?}"),
    };
    assert_ne!(pid(&after), pid(&before));
    assert_eq!(
        third.apps[0].outcome,
        AppOutcome::AlreadyRunning,
        "{third:?}"
    );
    assert_eq!(pid(&last), pid(&after));
}

/// Writes a run record of [`id`] whose apps depend on each other as
/// `apps` says, under `state`.
fn record_with_apps(state: &Path, apps: &[(&str, &[&str])]) {
    use crate::record::testing::{app, empty_record};
    let store = RunStore::new(state);
    let mut record = empty_record();
    for (name, depends) in apps {
        let depends: Vec<AppName> = depends.iter().map(|name| app(name)).collect();
        record = record.app(&app(name), &depends);
    }
    let lock = store.lock(&id(), DEFAULT_LOCK_WAIT).unwrap();
    store.write(&record, &lock).unwrap();
}

#[test]
fn needed_by_follows_chains_to_the_running_apps_that_depend_on_each_app() {
    let state = tempfile::tempdir().unwrap();
    record_with_apps(
        state.path(),
        &[
            ("store", &[]),
            ("api", &["store"]),
            ("web", &["api"]),
            ("cron", &["store"]),
        ],
    );
    let phase = Phase::new(state.path().to_path_buf());
    let name = |name: &str| -> AppName { name.parse().unwrap() };
    let running = std::collections::BTreeSet::from([name("web"), name("cron"), name("store")]);

    let needed = phase.needed_by(&id(), &running).unwrap();

    assert_eq!(
        needed.get(&name("store")),
        Some(&vec![name("cron"), name("web")])
    );
    assert_eq!(needed.get(&name("api")), Some(&vec![name("web")]));
    assert_eq!(needed.get(&name("web")), None);
}

#[test]
fn needed_by_gives_no_dependants_for_a_record_without_apps_or_no_record() {
    let state = tempfile::tempdir().unwrap();
    let phase = Phase::new(state.path().to_path_buf());
    let running = std::collections::BTreeSet::from(["api".parse::<AppName>().unwrap()]);

    assert!(phase.needed_by(&id(), &running).unwrap().is_empty());
    record_with_apps(state.path(), &[]);
    assert!(phase.needed_by(&id(), &running).unwrap().is_empty());
}
