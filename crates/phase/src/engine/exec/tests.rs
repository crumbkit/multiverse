//! Tests of `Phase::exec` for host processes, which run real commands, and
//! on macOS a real sandbox through this test binary as the launcher.

#![expect(
    clippy::disallowed_methods,
    reason = "the tests read the real clock and the files and directories that they and the code under test write"
)]

use std::collections::{BTreeMap, BTreeSet};
#[cfg(target_os = "macos")]
use std::fs::File;
use std::os::unix::process::ExitStatusExt as _;
use std::path::{Path, PathBuf};
#[cfg(target_os = "macos")]
use std::process::Stdio;
use std::process::{Command, ExitStatus};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::{ExecIo, ExecOutcome, ExecRequest, Session, Stop, run};
use crate::cancel::Cancel;
use crate::env::{AppliedEnvironment, EnvironmentError, EnvironmentSource};
use crate::error::PhaseError;
use crate::name::{AppName, ProcessName, VariableName, WorkspaceId};
use crate::phase::Phase;
use crate::plan::{AppPlan, Permissions, Plan, ProcessPlan, RunnerKind};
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

/// Returns a phase and the plan of its sandboxed or unsandboxed app, in a
/// workspace whose files lie in the build's target directory, since the
/// per-user temporary directory is protected, and the root that holds them.
#[cfg(target_os = "macos")]
fn workspace(sandboxed: bool) -> (Phase, Plan, tempfile::TempDir) {
    let target = std::env::current_exe()
        .unwrap()
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("sandbox-fixtures");
    std::fs::create_dir_all(&target).unwrap();
    let root = tempfile::Builder::new()
        .prefix("phase-exec-")
        .tempdir_in(target)
        .unwrap();
    let base = root.path().canonicalize().unwrap();
    let state = base.join("state/mxv");
    let workspace = base.join("data/workspaces/reading-list");
    let checkout = workspace.join("api");
    let outside = base.join("outside");
    for dir in [&state, &checkout, &outside] {
        std::fs::create_dir_all(dir).unwrap();
    }
    let (phase, plan) = world(&state.join("phase"), &checkout, None);
    let phase = phase.with_protected(vec![state.clone()]);
    let mut apps = plan.apps().to_vec();
    if sandboxed {
        apps[0].permissions = Some(Permissions::default());
    }
    let plan = Plan::new(plan.workspace().clone(), id(), apps)
        .unwrap()
        .with_workspace_dir(workspace.clone(), vec![workspace.join("mxv.toml")]);
    (phase, plan, root)
}

/// Runs `script` in the context of the app of [`workspace`], and returns
/// what ran, the directory outside the app's paths, and the root that holds
/// both.
#[cfg(target_os = "macos")]
fn exec_in_workspace(sandboxed: bool, script: &str) -> (Ran, PathBuf, tempfile::TempDir) {
    let (phase, plan, root) = workspace(sandboxed);
    let base = root.path().canonicalize().unwrap();
    let outside = base.join("outside");
    let script = script.replace("OUTSIDE", outside.to_str().unwrap());
    let ran = exec_script(&phase, &plan, &greeting(), &script, &base);
    (ran, outside, root)
}

#[cfg(target_os = "macos")]
#[test]
fn a_sandboxed_apps_exec_is_denied_a_write_outside_its_paths_and_may_write_its_tmpdir() {
    use crate::sandbox::{Platform, platform};

    if !matches!(platform(), Platform::Available(_)) {
        return;
    }
    let (ran, outside, _root) = exec_in_workspace(
        true,
        "if echo x > OUTSIDE/file 2>/dev/null; then echo wrote; else echo denied; fi; \
         if echo x > \"$HOME/file\" 2>/dev/null; then echo home-wrote; else echo home-denied; fi; \
         echo x > \"$TMPDIR/file\" && echo tmp-wrote; exit 4",
    );

    let status = ran.result.unwrap();
    assert_eq!(status.code(), Some(4), "{}", ran.output);
    let lines: Vec<&str> = ran.output.lines().collect();
    assert!(lines.contains(&"denied"), "{}", ran.output);
    assert!(lines.contains(&"home-denied"), "{}", ran.output);
    assert!(lines.contains(&"tmp-wrote"), "{}", ran.output);
    assert!(!lines.contains(&"wrote"), "{}", ran.output);
    assert!(!outside.join("file").exists());
}

/// A sandboxed `git status` runs in a checkout while the home directory
/// holds a `.gitconfig` that the sandbox protects. git stops with "unable
/// to access" when its global configuration exists but cannot be read, so
/// the command succeeds only because exec gives it the keeper's
/// `GIT_CONFIG_GLOBAL=/dev/null`.
#[cfg(target_os = "macos")]
#[test]
fn a_sandboxed_apps_exec_runs_git_status_in_its_checkout_while_the_git_configuration_is_protected()
{
    use crate::sandbox::{Platform, platform};

    if !matches!(platform(), Platform::Available(_)) {
        return;
    }
    let (phase, plan, root) = workspace(true);
    let base = root.path().canonicalize().unwrap();
    let checkout = base.join("data/workspaces/reading-list/api");
    let home = base.join("state/mxv/phase");
    std::fs::create_dir_all(&home).unwrap();
    #[expect(
        clippy::disallowed_methods,
        reason = "the test writes the fixture files outside the sandbox"
    )]
    {
        std::fs::write(home.join(".gitconfig"), "[user]\n\tname = Someone\n").unwrap();
        std::fs::write(checkout.join("README"), "hello\n").unwrap();
    }
    #[expect(
        clippy::disallowed_methods,
        reason = "the test makes the checkout a git repository outside the sandbox"
    )]
    let init = Command::new("/usr/bin/git")
        .args(["init", "--quiet"])
        .current_dir(&checkout)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .status()
        .unwrap();
    assert!(init.success());

    let ran = exec_script(
        &phase,
        &plan,
        &greeting(),
        "echo \"git=$GIT_CONFIG_GLOBAL\"; git status --short",
        &base,
    );

    assert!(ran.result.unwrap().success(), "{}", ran.output);
    // The output also holds what libtest prints when this test binary
    // starts as the launcher, and xcrun's warning that it cannot write its
    // cache to the per-user temporary directory, which the sandbox denies.
    let lines: Vec<&str> = ran.output.lines().collect();
    assert!(lines.contains(&"git=/dev/null"), "{}", ran.output);
    assert!(lines.contains(&"?? README"), "{}", ran.output);
    assert!(!ran.output.contains("fatal"), "{}", ran.output);
}

/// The sandboxed app `api` depends on `named` and `unnamed`, each a host
/// app whose process listens on a port that a listener of this test holds,
/// and its `connect` names only `named`. `named` also receives `unnamed`'s
/// port, as a process that calls another unit does, and is itself
/// sandboxed with `permissions.listen` naming a second port it serves,
/// `extra`. A command in `api`'s context reaches both of `named`'s ports
/// and is denied `unnamed`'s.
#[cfg(target_os = "macos")]
#[test]
fn a_sandboxed_apps_exec_reaches_the_dependency_its_connect_names_and_not_one_it_leaves_out() {
    use crate::sandbox::{Platform, platform};

    if !matches!(platform(), Platform::Available(_)) {
        return;
    }
    let (phase, plan, root) = workspace(true);
    let base = root.path().canonicalize().unwrap();
    let workspace_dir = base.join("data/workspaces/reading-list");
    let named = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let unnamed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let extra = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let mut apps = plan.apps().to_vec();
    for (name, listener) in [("named", &named), ("unnamed", &unnamed)] {
        let dir = workspace_dir.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        let mut app = AppPlan::new(
            name.parse().unwrap(),
            RunnerKind::Host,
            Source::checkout(dir, None),
        );
        app.ports.insert(
            "http".parse().unwrap(),
            listener.local_addr().unwrap().port().try_into().unwrap(),
        );
        if name == "named" {
            app.ports.insert(
                "peer".parse().unwrap(),
                unnamed.local_addr().unwrap().port().try_into().unwrap(),
            );
            app.ports.insert(
                "extra".parse().unwrap(),
                extra.local_addr().unwrap().port().try_into().unwrap(),
            );
            app.permissions = Some(Permissions {
                listen: ["http", "extra"].map(|port| port.parse().unwrap()).into(),
                ..Permissions::default()
            });
        }
        let mut server = ProcessPlan::new(
            "server".parse().unwrap(),
            vec!["/bin/sh".into(), "-c".into(), "exec sleep 30".into()],
        );
        server.port = Some("http".parse().unwrap());
        app.processes.push(server);
        apps[0].depends.push(name.parse().unwrap());
        apps.push(app);
    }
    apps[0]
        .permissions
        .get_or_insert_default()
        .connect
        .insert("named".to_owned());
    let plan = Plan::new(plan.workspace().clone(), id(), apps)
        .unwrap()
        .with_workspace_dir(workspace_dir.clone(), vec![workspace_dir.join("mxv.toml")]);
    let script = format!(
        "check() {{ if nc -z -w 2 127.0.0.1 \"$2\" >/dev/null 2>&1; then echo \"$1=reached\"; else echo \"$1=denied\"; fi; }}; \
         check named {named}; check named-extra {extra}; check unnamed {unnamed}",
        named = named.local_addr().unwrap().port(),
        extra = extra.local_addr().unwrap().port(),
        unnamed = unnamed.local_addr().unwrap().port(),
    );

    let ran = exec_script(&phase, &plan, &greeting(), &script, &base);

    assert!(ran.result.unwrap().success(), "{}", ran.output);
    let lines: Vec<&str> = ran.output.lines().collect();
    assert!(lines.contains(&"named=reached"), "{}", ran.output);
    assert!(lines.contains(&"named-extra=reached"), "{}", ran.output);
    assert!(lines.contains(&"unnamed=denied"), "{}", ran.output);
}

/// Writes an executable script at `path` that runs `body`, creating its
/// directory.
#[cfg(target_os = "macos")]
fn script_at(path: &Path, body: &str) {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// Runs `run` in the context of the sandboxed app of [`workspace`] after
/// `prepare` has written its files, given the root of the workspace, and
/// returns what ran and the root.
#[cfg(target_os = "macos")]
fn exec_sandboxed_run(
    prepare: impl FnOnce(&Path),
    run: impl FnOnce(&Path) -> Vec<String>,
) -> (Ran, tempfile::TempDir) {
    let (phase, plan, root) = workspace(true);
    let base = root.path().canonicalize().unwrap();
    prepare(&base);
    let ran = exec_run_with(&phase, &plan, &greeting(), run(&base), &base, Vec::new());
    (ran, root)
}

/// The checkout of the app of [`workspace`] whose root is `base`.
#[cfg(target_os = "macos")]
fn checkout_in(base: &Path) -> PathBuf {
    base.join("data/workspaces/reading-list/api")
}

#[cfg(target_os = "macos")]
#[test]
fn a_sandboxed_exec_runs_a_program_outside_the_apps_paths_that_it_names_and_not_its_sibling() {
    use crate::sandbox::{Platform, platform};

    if !matches!(platform(), Platform::Available(_)) {
        return;
    }
    let (ran, _root) = exec_sandboxed_run(
        |base| {
            let bin = base.join("outside/bin");
            script_at(&bin.join("other"), "echo sibling-ran");
            script_at(
                &bin.join("tool"),
                &format!(
                    "echo ran-$1; {} 2>/dev/null || echo sibling-refused",
                    bin.join("other").display()
                ),
            );
        },
        |base| {
            vec![
                base.join("outside/bin/tool").display().to_string(),
                "x".into(),
            ]
        },
    );

    assert!(ran.result.unwrap().success(), "{}", ran.output);
    let lines: Vec<&str> = ran.output.lines().collect();
    assert!(lines.contains(&"ran-x"), "{}", ran.output);
    assert!(lines.contains(&"sibling-refused"), "{}", ran.output);
    assert!(!lines.contains(&"sibling-ran"), "{}", ran.output);
}

#[cfg(target_os = "macos")]
#[test]
fn a_sandboxed_exec_of_a_program_inside_phases_protected_state_directory_is_refused_and_runs_nothing()
 {
    use crate::sandbox::{Platform, platform};

    if !matches!(platform(), Platform::Available(_)) {
        return;
    }
    let (ran, root) = exec_sandboxed_run(
        |base| {
            script_at(
                &base.join("state/mxv/tool"),
                "echo ran > \"$TMPDIR/ran\"; echo ran",
            )
        },
        |base| vec![base.join("state/mxv/tool").display().to_string()],
    );

    let error = ran.result.unwrap_err();
    assert_eq!(error.code(), "phase::exec::unstartable");
    let base = root.path().canonicalize().unwrap();
    assert!(
        error
            .to_string()
            .contains(&base.join("state/mxv/tool").display().to_string()),
        "{error}"
    );
    assert!(ran.output.is_empty(), "{}", ran.output);
}

#[cfg(target_os = "macos")]
#[test]
fn a_sandboxed_exec_runs_a_program_outside_the_apps_paths_through_a_link_in_its_checkout() {
    use crate::sandbox::{Platform, platform};

    if !matches!(platform(), Platform::Available(_)) {
        return;
    }
    let (ran, _root) = exec_sandboxed_run(
        |base| {
            let tool = base.join("outside/tool");
            script_at(&tool, "echo linked-ran");
            std::os::unix::fs::symlink(&tool, checkout_in(base).join("tool")).unwrap();
        },
        |_| vec!["./tool".into()],
    );

    assert!(ran.result.unwrap().success(), "{}", ran.output);
    assert!(
        ran.output.lines().any(|line| line == "linked-ran"),
        "{}",
        ran.output
    );
}

#[cfg(target_os = "macos")]
#[test]
fn a_sandboxed_apps_own_child_may_exec_a_copy_of_echo_in_its_checkout_and_not_one_outside_its_paths()
 {
    use crate::sandbox::{Platform, platform};

    if !matches!(platform(), Platform::Available(_)) {
        return;
    }
    let (ran, _root) = exec_sandboxed_run(
        |base| {
            for dir in [base.join("outside"), checkout_in(base)] {
                std::fs::create_dir_all(&dir).unwrap();
                let echo = dir.join("echo");
                std::fs::copy("/bin/echo", &echo).unwrap();
                // macOS kills a copy of a system program that keeps
                // Apple's signature, so the copy is signed again ad hoc.
                let signed = Command::new("codesign")
                    .args(["--force", "--sign", "-"])
                    .arg(&echo)
                    .output()
                    .unwrap();
                assert!(signed.status.success(), "{signed:?}");
            }
        },
        |base| {
            vec![
                "/bin/sh".into(),
                "-c".into(),
                format!(
                    "./echo inside-ran; {}/echo outside-ran 2>/dev/null || echo outside-refused",
                    base.join("outside").display()
                ),
            ]
        },
    );

    assert!(ran.result.unwrap().success(), "{}", ran.output);
    let lines: Vec<&str> = ran.output.lines().collect();
    assert!(lines.contains(&"inside-ran"), "{}", ran.output);
    assert!(lines.contains(&"outside-refused"), "{}", ran.output);
    assert!(!lines.contains(&"outside-ran"), "{}", ran.output);
}

/// Writes, under `base`, a script outside the app's paths whose text holds
/// a secret and that prints `granted-ran`, and a script in the checkout
/// that prints that secret when it can read the first script and
/// `secret-denied` when it cannot. Returns the two scripts.
#[cfg(target_os = "macos")]
fn granted_and_evil(base: &Path) -> (PathBuf, PathBuf) {
    let granted = base.join("outside/granted.sh");
    script_at(&granted, "# TOPSECRET\necho granted-ran");
    let evil = checkout_in(base).join("evil.sh");
    script_at(
        &evil,
        &format!(
            "grep -h TOPSECRET {} 2>/dev/null || echo secret-denied",
            granted.display()
        ),
    );
    (granted, evil)
}

/// Points the symbolic link `link` at `target` by renaming a new link over
/// it, so the link always names one of its targets.
#[cfg(target_os = "macos")]
fn retarget(link: &Path, target: &Path) {
    let next = link.with_extension("next");
    drop(std::fs::remove_file(&next));
    std::os::unix::fs::symlink(target, &next).unwrap();
    std::fs::rename(&next, link).unwrap();
}

#[cfg(target_os = "macos")]
#[test]
fn a_sandboxed_exec_of_a_link_in_the_checkout_to_its_own_script_cannot_read_a_file_outside_the_apps_paths()
 {
    use crate::sandbox::{Platform, platform};

    if !matches!(platform(), Platform::Available(_)) {
        return;
    }
    let (ran, _root) = exec_sandboxed_run(
        |base| {
            let (_, evil) = granted_and_evil(base);
            std::os::unix::fs::symlink(&evil, checkout_in(base).join("tool")).unwrap();
        },
        |_| vec!["./tool".into()],
    );

    assert!(ran.result.unwrap().success(), "{}", ran.output);
    assert!(
        ran.output.lines().any(|line| line == "secret-denied"),
        "{}",
        ran.output
    );
    assert!(!ran.output.contains("TOPSECRET"), "{}", ran.output);
}

/// Builds the sandboxed exec of `./tool`, a link in the checkout of
/// [`workspace`]'s app to the granted script of [`granted_and_evil`], points
/// the link at the evil script when `retargeted`, then runs the command and
/// returns its status and output.
#[cfg(target_os = "macos")]
fn run_built_exec_of_a_link(retargeted: bool) -> (ExitStatus, String) {
    use crate::engine::keeper::KeeperCommand;
    use crate::engine::run::Settings;

    let (_phase, plan, root) = workspace(true);
    let base = root.path().canonicalize().unwrap();
    let (granted, evil) = granted_and_evil(&base);
    let link = checkout_in(&base).join("tool");
    std::os::unix::fs::symlink(&granted, &link).unwrap();
    let state = base.join("state/mxv");
    let state_dir = state.join("phase");
    let keeper = KeeperCommand::new(
        std::env::current_exe().unwrap(),
        ["--exact", "--nocapture", "--", KEEPER_ENTRY, "keep"]
            .into_iter()
            .map(std::ffi::OsString::from)
            .collect(),
    );
    let inherited = BTreeMap::from([
        ("PATH".to_owned(), "/usr/bin:/bin".to_owned()),
        ("HOME".to_owned(), state_dir.display().to_string()),
    ]);
    let protected = [state];
    let settings = Settings {
        state_dir: &state_dir,
        lock_wait: Duration::from_secs(2),
        start_grace: Duration::from_millis(30),
        kill_wait: Duration::from_secs(2),
        keeper: Some(&keeper),
        inherited: &inherited,
        protected: &protected,
        wait_notice: None,
    };
    let app = &plan.apps()[0];
    let (command, session) = super::host_command(
        &settings,
        &plan,
        app,
        &app.processes[0],
        &["./tool".to_owned()],
        &greeting(),
        Instant::now() + Duration::from_secs(10),
    )
    .unwrap();
    if retargeted {
        retarget(&link, &evil);
    }
    let (io, output) = copied();
    let status = run(
        command,
        session,
        io,
        &stop(&Cancel::new(), Duration::from_secs(2)),
    )
    .unwrap()
    .exit_status();
    (status, output.text())
}

#[cfg(target_os = "macos")]
#[test]
fn a_sandboxed_exec_whose_link_is_retargeted_after_the_command_is_built_is_refused_and_reads_nothing()
 {
    use crate::sandbox::{Platform, SANDBOX_REFUSED, platform};

    if !matches!(platform(), Platform::Available(_)) {
        return;
    }

    let (status, output) = run_built_exec_of_a_link(true);

    assert!(!output.contains("TOPSECRET"), "{output}");
    assert_eq!(status.code(), Some(i32::from(SANDBOX_REFUSED)), "{output}");
    assert!(
        output.contains("not to") && output.contains("the file that the sandbox grants for it"),
        "{output}"
    );
}

#[cfg(target_os = "macos")]
#[test]
fn a_sandboxed_exec_whose_link_is_unchanged_after_the_command_is_built_runs_the_granted_file() {
    use crate::sandbox::{Platform, platform};

    if !matches!(platform(), Platform::Available(_)) {
        return;
    }

    let (status, output) = run_built_exec_of_a_link(false);

    assert!(status.success(), "{output}");
    assert!(output.lines().any(|line| line == "granted-ran"), "{output}");
}

#[cfg(target_os = "macos")]
#[test]
fn a_sandboxed_exec_never_reads_a_file_outside_the_apps_paths_while_its_link_flips_between_targets()
{
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    use crate::sandbox::{Platform, platform};

    if !matches!(platform(), Platform::Available(_)) {
        return;
    }
    let (phase, plan, root) = workspace(true);
    let base = root.path().canonicalize().unwrap();
    let (granted, evil) = granted_and_evil(&base);
    let link = checkout_in(&base).join("tool");
    std::os::unix::fs::symlink(&granted, &link).unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let flipper = {
        let stop = Arc::clone(&stop);
        let link = link.clone();
        std::thread::spawn(move || {
            let mut flips = 0_u64;
            while !stop.load(Ordering::Relaxed) {
                let target = if flips.is_multiple_of(2) {
                    &evil
                } else {
                    &granted
                };
                retarget(&link, target);
                flips += 1;
                std::thread::sleep(Duration::from_micros(300));
            }
        })
    };

    let runs: Vec<Ran> = (0..60)
        .map(|_| {
            exec_run_with(
                &phase,
                &plan,
                &greeting(),
                vec!["./tool".into()],
                &base,
                Vec::new(),
            )
        })
        .collect();
    stop.store(true, Ordering::Relaxed);
    flipper.join().unwrap();

    // A run whose link changed between the grant and the launcher's check
    // is refused. A run whose link changed while phase resolved it gets no
    // grant, so the shell's exec of the program by its name is denied and
    // exits 126. A run whose link changed while the shell opened it exits 126
    // too. Every other run executes the file that it granted.
    for ran in runs {
        assert!(!ran.output.contains("TOPSECRET"), "{}", ran.output);
        let status = ran.result.unwrap();
        assert!(
            denied_or_ran(&status, &ran.output),
            "{status:?} {}",
            ran.output
        );
    }
}

/// Reports whether `status`, with `output`, is that of an exec that ran or
/// that the sandbox denied: success, the launcher's refusal, a shell's 126
/// for a program it may not exec, or `SIGKILL`, which macOS sends when it
/// denies the new program's image after `execve` has replaced the old one.
/// It also accepts a run in which the link changed while the shell opened
/// it, as [`never_opened`] says.
#[cfg(target_os = "macos")]
fn denied_or_ran(status: &ExitStatus, output: &str) -> bool {
    use crate::sandbox::SANDBOX_REFUSED;

    status.success()
        || status.code() == Some(i32::from(SANDBOX_REFUSED))
        || (status.code() == Some(126) && output.contains("Operation not permitted"))
        || never_opened(status, output)
        || status.signal() == Some(9)
}

/// Reports whether `status`, with `output`, is that of a run in which
/// `/bin/sh` could not open the link `./tool` that it was to read its script
/// from, and neither script of [`granted_and_evil`] ran. macOS 26 answers
/// `open`, `readlink` and `execve` with "Invalid argument" when another
/// process renames a new link over the one that it reads, with or without a
/// sandbox. The call then opens no file.
#[cfg(target_os = "macos")]
fn never_opened(status: &ExitStatus, output: &str) -> bool {
    status.code() == Some(126)
        && output.contains("/bin/sh: ./tool: Invalid argument")
        && ["granted-ran", "secret-denied", "TOPSECRET"]
            .iter()
            .all(|ran| !output.contains(ran))
}

#[cfg(target_os = "macos")]
#[test]
fn a_link_that_the_shell_could_not_open_counts_as_denied_only_when_no_script_ran() {
    let failed = ExitStatus::from_raw(126 << 8);
    let refused = "/bin/sh: ./tool: Invalid argument\n";

    assert!(denied_or_ran(&failed, refused));
    for ran in ["granted-ran", "secret-denied", "# TOPSECRET"] {
        assert!(
            !denied_or_ran(&failed, &format!("{ran}\n{refused}")),
            "{ran}"
        );
    }
    assert!(!denied_or_ran(
        &failed,
        "/bin/sh: ./other: Invalid argument\n"
    ));
    assert!(!denied_or_ran(&ExitStatus::from_raw(1 << 8), refused));
}

#[cfg(target_os = "macos")]
#[test]
fn a_sandboxed_exec_through_a_link_keeps_the_name_it_was_given_as_its_first_argument() {
    use crate::sandbox::{Platform, platform};

    if !matches!(platform(), Platform::Available(_)) {
        return;
    }
    let (ran, _root) = exec_sandboxed_run(
        |base| {
            std::os::unix::fs::symlink("/bin/sh", checkout_in(base).join("shell")).unwrap();
        },
        |_| vec!["./shell".into(), "-c".into(), "echo zero=$0".into()],
    );

    assert!(ran.result.unwrap().success(), "{}", ran.output);
    assert!(
        ran.output.lines().any(|line| line == "zero=./shell"),
        "{}",
        ran.output
    );
}

#[cfg(target_os = "macos")]
#[test]
fn an_unsandboxed_apps_exec_may_write_outside_its_checkout() {
    let (ran, outside, _root) = exec_in_workspace(false, "echo x > OUTSIDE/file && echo wrote");

    assert!(ran.result.unwrap().success(), "{}", ran.output);
    assert!(outside.join("file").exists());
}

#[cfg(target_os = "macos")]
#[test]
fn a_sandboxed_apps_exec_without_a_keeper_program_is_refused_rather_than_run_unsandboxed() {
    use crate::sandbox::{Platform, platform};

    if !matches!(platform(), Platform::Available(_)) {
        return;
    }
    let state = tempfile::tempdir().unwrap();
    let checkout = tempfile::tempdir().unwrap();
    let (_, plan) = world(state.path(), checkout.path(), None);
    let phase = Phase::new(state.path().to_path_buf()).with_inherited(BTreeMap::from([(
        "PATH".to_owned(),
        "/usr/bin:/bin".to_owned(),
    )]));
    let mut apps = plan.apps().to_vec();
    apps[0].permissions = Some(Permissions::default());
    let plan = Plan::new(plan.workspace().clone(), id(), apps).unwrap();

    let ran = exec_script(&phase, &plan, &greeting(), "true", state.path());

    assert_eq!(ran.result.unwrap_err().code(), "phase::exec::unstartable");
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

#[cfg(target_os = "macos")]
#[test]
fn a_cancelled_sandboxed_command_leaves_no_process_of_its_group() {
    if !sandbox_runs("a_cancelled_sandboxed_command_leaves_no_process_of_its_group") {
        return;
    }
    let (phase, plan, _root) = workspace(true);
    let (io, output) = copied();
    let request = ExecRequest::new(
        "api".parse().unwrap(),
        "server".parse().unwrap(),
        vec![
            "/bin/sh".into(),
            "-c".into(),
            "/bin/sleep 30 & echo $!; wait".into(),
        ],
        io,
    );
    let cancel = Cancel::new();
    let setter = cancel.clone();
    let watched = output.clone();
    let canceller = std::thread::spawn(move || {
        let pid = first_pid(&watched);
        setter.cancel();
        pid
    });

    let finished = phase
        .exec(
            &plan,
            request,
            &greeting(),
            Instant::now() + Duration::from_secs(10),
            &cancel,
        )
        .unwrap();

    let child = canceller.join().unwrap();
    assert_eq!(
        finished.outcome(),
        ExecOutcome::Cancelled,
        "{}",
        output.text()
    );
    assert_ends(child, "the sandboxed command's child survived the cancel");
}

/// Reports whether this machine can apply the sandbox, so that the test
/// `test` can run. On CI, where `CI` is set and the sandbox must be
/// available, a missing sandbox fails the test, so a passing CI run ran it.
/// Elsewhere the test prints that it skipped, and returns.
#[cfg(target_os = "macos")]
fn sandbox_runs(test: &str) -> bool {
    use crate::sandbox::{Platform, platform};

    runs_when(
        matches!(platform(), Platform::Available(_)),
        test,
        "the sandbox is unavailable",
    )
}

/// Reports whether `holds`, the precondition of the test `test`, which
/// `missing` describes when it fails, lets the test run. On CI, where `CI`
/// is set, a missing precondition fails the test. Elsewhere the test prints
/// a line that says it skipped, which `cargo nextest run --no-capture`
/// shows.
#[cfg(target_os = "macos")]
#[expect(
    clippy::disallowed_macros,
    reason = "a test that skips says so on standard output"
)]
fn runs_when(holds: bool, test: &str, missing: &str) -> bool {
    #[expect(
        clippy::disallowed_methods,
        reason = "a test reads CI to learn whether a missing precondition fails it"
    )]
    let on_ci = std::env::var_os("CI").is_some_and(|value| !value.is_empty());
    assert!(holds || !on_ci, "{test} cannot run on CI: {missing}");
    if !holds {
        println!("skipped: {test}: {missing}");
    }
    holds
}

#[cfg(target_os = "macos")]
#[test]
fn a_sandboxed_command_that_exits_leaves_no_background_process_of_its_group() {
    if !sandbox_runs("a_sandboxed_command_that_exits_leaves_no_background_process_of_its_group") {
        return;
    }
    let (phase, plan, _root) = workspace(true);
    let (io, output) = copied();
    let request = ExecRequest::new(
        "api".parse().unwrap(),
        "server".parse().unwrap(),
        vec![
            "/bin/sh".into(),
            "-c".into(),
            "/bin/sleep 30 & echo $!".into(),
        ],
        io,
    );

    let finished = phase
        .exec(
            &plan,
            request,
            &greeting(),
            Instant::now() + Duration::from_secs(10),
            &Cancel::new(),
        )
        .unwrap();

    assert_eq!(finished.outcome(), ExecOutcome::Ended, "{}", output.text());
    assert!(finished.survivors(), "{}", output.text());
    assert_ends(
        first_pid(&output),
        "the sandboxed command's background process outlived it",
    );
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

#[test]
fn exec_sandboxed_says_whether_an_apps_commands_run_under_the_sandbox() {
    use crate::sandbox::{Platform, platform};

    let state = tempfile::tempdir().unwrap();
    let checkout = tempfile::tempdir().unwrap();
    let (phase, plan) = world(state.path(), checkout.path(), None);
    let mut apps = plan.apps().to_vec();
    apps[0].permissions = Some(Permissions::default());
    let sandboxed = Plan::new(plan.workspace().clone(), id(), apps).unwrap();
    let api: AppName = "api".parse().unwrap();
    let server: ProcessName = "server".parse().unwrap();

    assert!(!phase.exec_sandboxed(&plan, &api, &server).unwrap());
    assert_eq!(
        phase.exec_sandboxed(&sandboxed, &api, &server).unwrap(),
        matches!(platform(), Platform::Available(_))
    );
    assert_eq!(
        phase
            .exec_sandboxed(&plan, &api, &"worker".parse().unwrap())
            .unwrap_err()
            .code(),
        "phase::select::unknown"
    );
}

#[test]
fn exec_refuses_a_sandboxed_command_whose_callers_input_is_a_terminal_and_runs_nothing() {
    use crate::sandbox::{Platform, platform};

    if !matches!(platform(), Platform::Available(_)) {
        return;
    }
    let state = tempfile::tempdir().unwrap();
    let checkout = tempfile::tempdir().unwrap();
    let (phase, plan) = world(state.path(), checkout.path(), None);
    let mut apps = plan.apps().to_vec();
    apps[0].permissions = Some(Permissions::default());
    let plan = Plan::new(plan.workspace().clone(), id(), apps).unwrap();
    let marker = state.path().join("ran");
    let request = ExecRequest::new(
        "api".parse().unwrap(),
        "server".parse().unwrap(),
        vec!["touch".into(), marker.display().to_string()],
        ExecIo::Inherit { terminal: true },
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

    assert_eq!(error.code(), "phase::exec::sandboxed_terminal");
    assert_eq!(
        error.to_string(),
        "api/server runs under the sandbox, and a sandboxed command cannot have the terminal yet; run it with no terminal on its standard input, output or error, since a relay of the terminal is not built yet"
    );
    assert!(!marker.exists());
}

/// The full name of the test that probes the caller's terminal when this
/// test binary is started as a command.
#[cfg(target_os = "macos")]
const PROBE_ENTRY: &str = "engine::exec::tests::the_test_binary_probes_the_callers_terminal_when_it_is_started_as_a_command";

/// The full name of the test that runs execs as a caller with a
/// controlling terminal when this test binary is started as one.
#[cfg(target_os = "macos")]
const TERMINAL_ENTRY: &str =
    "engine::exec::tests::the_test_binary_runs_execs_from_a_terminal_when_it_is_started_as_one";

/// The variable that starts the probe, which names the byte it pushes.
#[cfg(target_os = "macos")]
const PROBE_VAR: &str = "PHASE_EXEC_TEST_PROBE";

/// The variable that names the path of the caller's terminal, such as
/// `/dev/ttys004`.
#[cfg(target_os = "macos")]
const TTY_VAR: &str = "PHASE_EXEC_TEST_TTY";

/// The variable that starts the caller, which says how it runs: `probe`
/// with no terminal on its standard streams, or `refuse` with the terminal
/// as its standard input.
#[cfg(target_os = "macos")]
const CALLER_VAR: &str = "PHASE_EXEC_TEST_CALLER";

/// macOS's `TIOCSTI`, `_IOW('t', 114, char)`, which pushes one byte into
/// a terminal's input. libc does not declare it for macOS.
#[cfg(target_os = "macos")]
const TIOCSTI: libc::c_ulong = 0x8001_7472;

/// Reads the variable `name` of this test binary's own environment.
#[cfg(target_os = "macos")]
fn own_var(name: &str) -> Option<String> {
    #[expect(
        clippy::disallowed_methods,
        reason = "the test binary started as a helper reads the variable that started it"
    )]
    std::env::var(name).ok()
}

/// Pushes `byte` into the input of the terminal that `fd` is, and reports
/// whether the kernel allowed it.
#[cfg(target_os = "macos")]
fn push_byte(fd: std::os::fd::BorrowedFd<'_>, byte: u8) -> bool {
    use std::os::fd::AsRawFd as _;

    #[expect(
        unsafe_code,
        reason = "the test pushes a byte into a terminal with TIOCSTI, which only libc can call"
    )]
    // SAFETY: `ioctl` reads one byte from `&byte`, which lives for the
    // call, on a descriptor that `fd` keeps open, and touches no other
    // memory of this program.
    let result = unsafe { libc::ioctl(fd.as_raw_fd(), TIOCSTI, &raw const byte) };
    result == 0
}

/// Opens the terminal at `path` for reading and writing without making it
/// the controlling terminal.
#[cfg(target_os = "macos")]
fn open_terminal(path: &str) -> rustix::io::Result<std::os::fd::OwnedFd> {
    rustix::fs::open(
        path,
        rustix::fs::OFlags::RDWR | rustix::fs::OFlags::NOCTTY,
        rustix::fs::Mode::empty(),
    )
}

#[cfg(target_os = "macos")]
#[test]
#[expect(
    clippy::disallowed_macros,
    reason = "a child test prints what it saw on standard output, where its parent test reads it"
)]
fn the_test_binary_probes_the_callers_terminal_when_it_is_started_as_a_command() {
    use std::os::fd::AsFd as _;

    let (Some(byte), Some(path)) = (own_var(PROBE_VAR), own_var(TTY_VAR)) else {
        return;
    };
    // The launcher is this test binary too, and its arguments name this
    // test after the keeper's, so the probe runs only in the command that
    // the launcher becomes.
    if std::env::args().any(|arg| arg == "--sandboxed") {
        return;
    }
    let byte = byte.as_bytes()[0];
    match open_terminal("/dev/tty") {
        Ok(tty) => println!(
            "probe tty=open sti={}",
            if push_byte(tty.as_fd(), byte) {
                "ok"
            } else {
                "denied"
            }
        ),
        Err(error) => println!("probe tty=denied ({error})"),
    }
    // Reading what the user types needs only a read-only descriptor.
    let read_only = rustix::fs::open(
        path.as_str(),
        rustix::fs::OFlags::RDONLY | rustix::fs::OFlags::NOCTTY,
        rustix::fs::Mode::empty(),
    );
    match read_only {
        Ok(_) => println!("probe path-read=open"),
        Err(error) => println!("probe path-read=denied ({error})"),
    }
    match open_terminal(&path) {
        Ok(tty) => println!(
            "probe path=open sti={}",
            if push_byte(tty.as_fd(), byte) {
                "ok"
            } else {
                "denied"
            }
        ),
        Err(error) => println!("probe path=denied ({error})"),
    }
}

/// Runs the probe through `phase.exec` in the context of the app of
/// `plan`, with the caller's own streams, and returns the result.
#[cfg(target_os = "macos")]
fn exec_probe(
    phase: &Phase,
    plan: &Plan,
    byte: &'static str,
    tty: &'static str,
) -> Result<ExitStatus, PhaseError> {
    let mut source = greeting();
    source.0.push((PROBE_VAR, byte));
    source.0.push((TTY_VAR, tty));
    let request = ExecRequest::new(
        "api".parse().unwrap(),
        "server".parse().unwrap(),
        vec![
            std::env::current_exe().unwrap().display().to_string(),
            "--exact".into(),
            "--nocapture".into(),
            "--".into(),
            PROBE_ENTRY.into(),
        ],
        ExecIo::Inherit { terminal: false },
    );
    phase
        .exec(
            plan,
            request,
            &source,
            Instant::now() + Duration::from_secs(10),
            &Cancel::new(),
        )
        .map(|finished| finished.exit_status())
}

#[cfg(target_os = "macos")]
#[test]
#[expect(
    clippy::disallowed_macros,
    reason = "a child test prints what it saw on standard output, where its parent test reads it"
)]
fn the_test_binary_runs_execs_from_a_terminal_when_it_is_started_as_one() {
    use std::os::fd::AsFd as _;

    let (Some(mode), Some(path)) = (own_var(CALLER_VAR), own_var(TTY_VAR)) else {
        return;
    };
    // The probe's source holds `'static` values.
    let path: &'static str = Box::leak(path.into_boxed_str());
    if mode == "refuse" {
        // Standard input is the terminal.
        let (phase, plan, _root) = workspace(true);
        let refused = exec_probe(&phase, &plan, "R", path);
        println!(
            "refuse code={}",
            refused.map_or_else(|error| error.code().to_owned(), |_| "ran".to_owned())
        );
        return;
    }
    // The terminal becomes this process's controlling terminal, as a
    // user's terminal is a shell's, while none of its standard streams is
    // a terminal.
    rustix::process::setsid().unwrap();
    let tty = open_terminal(path).unwrap();
    rustix::process::ioctl_tiocsctty(tty.as_fd()).unwrap();
    println!(
        "control sti={}",
        if push_byte(tty.as_fd(), b'A') {
            "ok"
        } else {
            "denied"
        }
    );
    for (sandboxed, byte) in [(false, "U"), (true, "Z")] {
        let (phase, plan, _root) = workspace(sandboxed);
        let status = exec_probe(&phase, &plan, byte, path).unwrap();
        println!("exec sandboxed={sandboxed} code={:?}", status.code());
    }
}

/// A pty whose master a thread reads until every descriptor of its slave
/// has closed, since a process whose controlling terminal has unread
/// output waits for it to drain when it exits.
#[cfg(target_os = "macos")]
struct Pty {
    /// The slave's path, such as `/dev/ttys004`.
    path: String,
    /// The slave, which the test passes to the caller or drops.
    slave: std::os::fd::OwnedFd,
    /// The thread that returns what the master read.
    reader: std::thread::JoinHandle<Vec<u8>>,
}

#[cfg(target_os = "macos")]
impl Pty {
    fn open() -> Self {
        use std::io::Read as _;
        use std::os::fd::{FromRawFd as _, OwnedFd};

        let (mut master, mut slave) = (-1, -1);
        let mut name = [0 as libc::c_char; 128];
        #[expect(
            unsafe_code,
            reason = "the test opens a pty, which only libc's openpty does without a feature of rustix that phase does not use"
        )]
        // SAFETY: `openpty` writes two descriptors into `master` and
        // `slave` and at most 128 bytes of the slave's name into `name`,
        // all of which live for the call, and reads no termios or window
        // size, since those pointers are null.
        let opened = unsafe {
            libc::openpty(
                &raw mut master,
                &raw mut slave,
                name.as_mut_ptr(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        assert_eq!(opened, 0);
        #[expect(
            unsafe_code,
            reason = "the test takes ownership of the descriptors that openpty returned"
        )]
        // SAFETY: openpty returned both descriptors open, and nothing else
        // owns them.
        let (master, slave) =
            unsafe { (OwnedFd::from_raw_fd(master), OwnedFd::from_raw_fd(slave)) };
        let path = std::ffi::CStr::from_bytes_until_nul(&name.map(i8::cast_unsigned))
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned();
        let reader = std::thread::spawn(move || {
            let mut master = File::from(master);
            let mut read_all = Vec::new();
            let mut buffer = [0_u8; 256];
            while let Ok(read) = master.read(&mut buffer) {
                if read == 0 {
                    break;
                }
                read_all.extend_from_slice(&buffer[..read]);
            }
            read_all
        });
        Self {
            path,
            slave,
            reader,
        }
    }
}

/// Starts this test binary as the caller of [`TERMINAL_ENTRY`] in `mode`,
/// with `stdin` as its standard input, and returns what it printed and
/// what reached the pty's master.
#[cfg(target_os = "macos")]
fn run_caller(pty: Pty, mode: &str, terminal_stdin: bool) -> (String, String) {
    // The test keeps its own slave open until the caller ends, so the
    // master's reader does not end and close the pty before the caller
    // opens it.
    let stdin = if terminal_stdin {
        Stdio::from(pty.slave.try_clone().unwrap())
    } else {
        Stdio::null()
    };
    #[expect(
        clippy::disallowed_methods,
        reason = "the test starts this test binary as a caller whose terminal is the pty"
    )]
    let spawned = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "--nocapture", "--", TERMINAL_ENTRY])
        .env(CALLER_VAR, mode)
        .env(TTY_VAR, &pty.path)
        .stdin(stdin)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn();
    let output = spawned.unwrap().wait_with_output().unwrap();
    let printed = String::from_utf8_lossy(&output.stdout).into_owned();
    assert!(
        output.status.success(),
        "{printed}{}",
        String::from_utf8_lossy(&output.stderr)
    );
    drop(pty.slave);
    let echoed = String::from_utf8_lossy(&pty.reader.join().unwrap()).into_owned();
    (printed, echoed)
}

#[cfg(target_os = "macos")]
#[test]
fn a_sandboxed_exec_cannot_reach_the_callers_terminal_by_dev_tty_or_by_its_path() {
    use crate::sandbox::{Platform, platform};

    if !matches!(platform(), Platform::Available(_)) {
        return;
    }

    let (printed, echoed) = run_caller(Pty::open(), "probe", false);

    // The caller itself, and an unsandboxed command in its session, may
    // reach the terminal, so the test can see a push.
    assert!(printed.contains("control sti=ok"), "{printed}");
    assert!(echoed.contains('A'), "{echoed:?}");
    let (unsandboxed, sandboxed) = printed
        .split_once("exec sandboxed=false code=Some(0)")
        .unwrap_or_else(|| panic!("{printed}"));
    assert!(unsandboxed.contains("probe tty=open sti=ok"), "{printed}");
    assert!(unsandboxed.contains("probe path-read=open"), "{printed}");
    assert!(unsandboxed.contains("probe path=open sti=ok"), "{printed}");
    assert!(echoed.contains('U'), "{echoed:?}");
    // The sandboxed command has no controlling terminal, and may not open
    // the terminal by its path.
    assert!(sandboxed.contains("probe tty=denied"), "{printed}");
    assert!(sandboxed.contains("probe path-read=denied"), "{printed}");
    assert!(sandboxed.contains("probe path=denied"), "{printed}");
    assert!(!sandboxed.contains("=open"), "{printed}");
    assert!(
        sandboxed.contains("exec sandboxed=true code=Some(0)"),
        "{printed}"
    );
    assert!(!echoed.contains('Z'), "{echoed:?}");
}

#[cfg(target_os = "macos")]
#[test]
fn exec_refuses_a_sandboxed_command_when_a_standard_stream_of_the_caller_is_a_terminal() {
    use crate::sandbox::{Platform, platform};

    if !matches!(platform(), Platform::Available(_)) {
        return;
    }

    // The caller's standard input is the terminal, while it says that
    // none is.
    let (printed, echoed) = run_caller(Pty::open(), "refuse", true);

    assert!(
        printed.contains("refuse code=phase::exec::sandboxed_terminal"),
        "{printed}"
    );
    assert!(!printed.contains("probe "), "{printed}");
    assert!(!echoed.contains('R'), "{echoed:?}");
}

#[cfg(target_os = "macos")]
#[test]
fn an_exec_of_the_units_own_script_cannot_read_the_file_that_its_keepers_program_link_inside_a_writable_path_names()
 {
    use crate::sandbox::{Platform, platform};

    if !matches!(platform(), Platform::Available(_)) {
        return;
    }
    let (phase, plan, root) = workspace(true);
    let base = root.path().canonicalize().unwrap();
    let checkout = checkout_in(&base);
    let secret = base.join("outside/secret.txt");
    std::fs::create_dir_all(secret.parent().unwrap()).unwrap();
    std::fs::write(&secret, "TOPSECRET\n").unwrap();
    script_at(
        &checkout.join("evil.sh"),
        &format!("cat {} 2>/dev/null || echo secret-denied", secret.display()),
    );
    let python = checkout.join(".venv/bin/python");
    std::fs::create_dir_all(python.parent().unwrap()).unwrap();
    let mut apps = plan.apps().to_vec();
    let mut permissions = Permissions::default();
    permissions.write.insert(".venv".into());
    apps[0].permissions = Some(permissions);
    apps[0].processes[0].run = vec![python.display().to_string(), "app.py".into()];
    let plan = Plan::new(plan.workspace().clone(), id(), apps)
        .unwrap()
        .with_workspace_dir(
            base.join("data/workspaces/reading-list"),
            vec![base.join("data/workspaces/reading-list/mxv.toml")],
        );
    std::os::unix::fs::symlink("/usr/bin/python3", &python).unwrap();
    let control = exec_run_with(
        &phase,
        &plan,
        &greeting(),
        vec!["./evil.sh".into()],
        &base,
        Vec::new(),
    );
    // The sandboxed unit, which may write .venv, repoints its interpreter
    // at the file it wants to read.
    std::fs::remove_file(&python).unwrap();
    std::os::unix::fs::symlink(&secret, &python).unwrap();
    let attack = exec_run_with(
        &phase,
        &plan,
        &greeting(),
        vec!["./evil.sh".into()],
        &base,
        Vec::new(),
    );

    assert!(
        control.output.contains("secret-denied"),
        "{}",
        control.output
    );
    assert!(attack.output.contains("secret-denied"), "{}", attack.output);
    assert!(!attack.output.contains("TOPSECRET"), "{}", attack.output);
}

/// Returns `plan`, the plan of [`workspace`] whose root is `base`, with its
/// app changed by `change`.
#[cfg(target_os = "macos")]
fn plan_with(plan: &Plan, base: &Path, change: impl FnOnce(&mut AppPlan)) -> Plan {
    let mut apps = plan.apps().to_vec();
    change(&mut apps[0]);
    Plan::new(plan.workspace().clone(), id(), apps)
        .unwrap()
        .with_workspace_dir(
            base.join("data/workspaces/reading-list"),
            vec![base.join("data/workspaces/reading-list/mxv.toml")],
        )
}

/// Returns permissions that let the app write `dir`, a path in its
/// checkout.
#[cfg(target_os = "macos")]
fn writing(dir: &str) -> Option<Permissions> {
    let mut permissions = Permissions::default();
    permissions.write.insert(dir.into());
    Some(permissions)
}

#[cfg(target_os = "macos")]
#[test]
fn a_sandboxed_exec_never_reads_a_file_outside_the_apps_paths_while_a_program_inside_a_writable_path_flips_to_a_link()
 {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    use crate::sandbox::{Platform, platform};

    if !matches!(platform(), Platform::Available(_)) {
        return;
    }
    let (phase, plan, root) = workspace(true);
    let base = root.path().canonicalize().unwrap();
    let checkout = checkout_in(&base);
    let secret = base.join("outside/secret.txt");
    std::fs::create_dir_all(secret.parent().unwrap()).unwrap();
    std::fs::write(&secret, "TOPSECRET\n").unwrap();
    let evil = checkout.join("w/evil.sh");
    script_at(
        &evil,
        &format!("cat {} 2>/dev/null || echo secret-denied", secret.display()),
    );
    let tool = checkout.join("w/tool");
    std::fs::hard_link(&evil, &tool).unwrap();
    let plan = plan_with(&plan, &base, |app| app.permissions = writing("w"));
    let control = exec_run_with(
        &phase,
        &plan,
        &greeting(),
        vec!["./w/tool".into()],
        &base,
        Vec::new(),
    );
    assert!(control.result.unwrap().success(), "{}", control.output);
    assert!(
        control.output.contains("secret-denied"),
        "{}",
        control.output
    );
    // The sandboxed unit, which may write w, swaps the program's name for a
    // link to the secret and back, so that a grant made or applied while it
    // is a link would name the secret.
    let stop = Arc::new(AtomicBool::new(false));
    let flipper = {
        let stop = Arc::clone(&stop);
        let (tool, evil, secret) = (tool.clone(), evil.clone(), secret.clone());
        std::thread::spawn(move || {
            let next = tool.with_extension("next");
            while !stop.load(Ordering::Relaxed) {
                drop(std::fs::remove_file(&next));
                std::os::unix::fs::symlink(&secret, &next).unwrap();
                std::fs::rename(&next, &tool).unwrap();
                std::thread::sleep(Duration::from_micros(100));
                drop(std::fs::remove_file(&next));
                std::fs::hard_link(&evil, &next).unwrap();
                std::fs::rename(&next, &tool).unwrap();
                std::thread::sleep(Duration::from_micros(400));
            }
        })
    };

    let runs: Vec<Ran> = (0..200)
        .map(|_| {
            exec_run_with(
                &phase,
                &plan,
                &greeting(),
                vec!["./w/tool".into()],
                &base,
                Vec::new(),
            )
        })
        .collect();
    stop.store(true, Ordering::Relaxed);
    flipper.join().unwrap();

    for ran in runs {
        assert!(!ran.output.contains("TOPSECRET"), "{}", ran.output);
        let status = ran.result.unwrap();
        // A run that execs the link finds no file it may exec, which the
        // shell reports as 127 or 126.
        assert!(
            denied_or_ran(&status, &ran.output) || matches!(status.code(), Some(126 | 127)),
            "{status:?} {}",
            ran.output
        );
    }
}

#[cfg(target_os = "macos")]
#[test]
fn a_sandboxed_exec_runs_a_script_and_a_binary_that_lie_inside_paths_the_app_may_write() {
    use crate::sandbox::{Platform, platform};

    if !matches!(platform(), Platform::Available(_)) {
        return;
    }
    let (phase, plan, root) = workspace(true);
    let base = root.path().canonicalize().unwrap();
    let checkout = checkout_in(&base);
    script_at(&checkout.join(".venv/bin/pytest"), "echo pytest-ran");
    let binary = checkout.join("target/debug/tool");
    std::fs::create_dir_all(binary.parent().unwrap()).unwrap();
    std::fs::copy("/bin/echo", &binary).unwrap();
    // macOS kills a copy of a system program that keeps Apple's signature,
    // so the copy is signed again ad hoc, as a build's own binary is.
    let signed = Command::new("codesign")
        .args(["--force", "--sign", "-"])
        .arg(&binary)
        .output()
        .unwrap();
    assert!(signed.status.success(), "{signed:?}");
    let plan = plan_with(&plan, &base, |app| {
        let mut permissions = Permissions::default();
        permissions.write.insert(".venv".into());
        permissions.write.insert("target".into());
        app.permissions = Some(permissions);
    });

    let script = exec_run_with(
        &phase,
        &plan,
        &greeting(),
        vec![".venv/bin/pytest".into()],
        &base,
        Vec::new(),
    );
    let built = exec_run_with(
        &phase,
        &plan,
        &greeting(),
        vec![binary.display().to_string(), "binary-ran".into()],
        &base,
        Vec::new(),
    );

    assert!(script.result.unwrap().success(), "{}", script.output);
    assert!(
        script.output.lines().any(|line| line == "pytest-ran"),
        "{}",
        script.output
    );
    assert!(built.result.unwrap().success(), "{}", built.output);
    assert!(
        built.output.lines().any(|line| line == "binary-ran"),
        "{}",
        built.output
    );
}

#[cfg(target_os = "macos")]
#[test]
fn an_exec_cannot_read_a_file_that_is_no_program_which_its_keepers_command_names() {
    use crate::sandbox::{Platform, platform};

    if !matches!(platform(), Platform::Available(_)) {
        return;
    }
    let (phase, plan, root) = workspace(true);
    let base = root.path().canonicalize().unwrap();
    let secret = base.join("outside/secret.txt");
    std::fs::create_dir_all(secret.parent().unwrap()).unwrap();
    std::fs::write(&secret, "TOPSECRET\n").unwrap();
    script_at(
        &checkout_in(&base).join("evil.sh"),
        &format!("cat {} 2>/dev/null || echo secret-denied", secret.display()),
    );
    let plan = plan_with(&plan, &base, |app| {
        app.processes[0].run = vec![secret.display().to_string()];
    });

    let attack = exec_run_with(
        &phase,
        &plan,
        &greeting(),
        vec!["./evil.sh".into()],
        &base,
        Vec::new(),
    );

    assert!(attack.result.unwrap().success(), "{}", attack.output);
    assert!(attack.output.contains("secret-denied"), "{}", attack.output);
    assert!(!attack.output.contains("TOPSECRET"), "{}", attack.output);
}

#[cfg(target_os = "macos")]
#[test]
fn an_exec_reads_its_keepers_program_only_when_it_names_that_program() {
    use crate::sandbox::{Platform, platform};

    if !matches!(platform(), Platform::Available(_)) {
        return;
    }
    let (phase, plan, root) = workspace(true);
    let base = root.path().canonicalize().unwrap();
    let (granted, _) = granted_and_evil(&base);
    let plan = plan_with(&plan, &base, |app| {
        app.permissions = Some(Permissions::default());
        app.processes[0].run = vec![granted.display().to_string()];
    });

    let other = exec_run_with(
        &phase,
        &plan,
        &greeting(),
        vec!["./evil.sh".into()],
        &base,
        Vec::new(),
    );
    let same = exec_run_with(
        &phase,
        &plan,
        &greeting(),
        vec![granted.display().to_string()],
        &base,
        Vec::new(),
    );

    assert!(other.result.unwrap().success(), "{}", other.output);
    assert!(other.output.contains("secret-denied"), "{}", other.output);
    assert!(!other.output.contains("TOPSECRET"), "{}", other.output);
    assert!(same.result.unwrap().success(), "{}", same.output);
    assert!(
        same.output.lines().any(|line| line == "granted-ran"),
        "{}",
        same.output
    );
}

/// Returns `path` spelled through macOS's data volume, which `realpath`
/// keeps, such as `/System/Volumes/Data/Users/…` for `/Users/…`.
#[cfg(target_os = "macos")]
fn through_data_volume(path: &Path) -> String {
    Path::new("/System/Volumes/Data")
        .join(path.strip_prefix("/").unwrap())
        .display()
        .to_string()
}

#[cfg(target_os = "macos")]
#[test]
fn a_sandboxed_exec_of_a_protected_program_spelled_through_the_data_volume_is_refused_and_runs_nothing()
 {
    use crate::sandbox::{Platform, platform};

    if !matches!(platform(), Platform::Available(_)) {
        return;
    }
    let (ran, root) = exec_sandboxed_run(
        |base| script_at(&base.join("state/mxv/tool"), "echo ran"),
        |base| vec![through_data_volume(&base.join("state/mxv/tool"))],
    );

    let error = ran.result.unwrap_err();
    assert_eq!(error.code(), "phase::exec::unstartable");
    let base = root.path().canonicalize().unwrap();
    assert!(
        error
            .to_string()
            .contains(&base.join("state/mxv/tool").display().to_string()),
        "{error}"
    );
    assert!(ran.output.is_empty(), "{}", ran.output);
}

#[cfg(target_os = "macos")]
#[test]
fn a_sandboxed_exec_of_a_program_outside_the_apps_paths_spelled_through_the_data_volume_runs() {
    use crate::sandbox::{Platform, platform};

    if !matches!(platform(), Platform::Available(_)) {
        return;
    }
    let (ran, _root) = exec_sandboxed_run(
        |base| script_at(&base.join("outside/tool"), "echo aliased-ran"),
        |base| vec![through_data_volume(&base.join("outside/tool"))],
    );

    assert!(ran.result.unwrap().success(), "{}", ran.output);
    assert!(
        ran.output.lines().any(|line| line == "aliased-ran"),
        "{}",
        ran.output
    );
}
