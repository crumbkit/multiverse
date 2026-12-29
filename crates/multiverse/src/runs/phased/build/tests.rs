//! Tests of [`Runs::build`] with an admission that records what it is asked
//! and real `sh` builds.

#![expect(
    clippy::disallowed_methods,
    reason = "the tests read the real clock and the files and directories that they and the code under test write"
)]

use std::cell::RefCell;
use std::ffi::OsString;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use phase::{Cancel, VariableName, WorkspaceId};

use super::{Admission, Asked, BuildEnd, BuildStop, Place, Starting};
use crate::Error;
use crate::manifest::Manifest;
use crate::name::WorkspaceName;
use crate::phase_plan::CallerEnvironment;
use crate::record::{Checkout, Workspace};
use crate::runs::{Granting, Runs};
use crate::store::{Created, Store};
use crate::testing::{git, unmade_clone, write};

/// What a [`Recording`] admission saw.
#[derive(Default)]
struct Log {
    /// The command text of each admission.
    admitted: Vec<String>,
    /// The directory and the label of each admission.
    asked: Vec<(PathBuf, String)>,
    /// The workspace name of each admission.
    workspaces: Vec<String>,
    /// Whether each admission was told that the builds need a place.
    needs_place: Vec<bool>,
    /// The exit code of each end of a place.
    ended: Vec<Option<i32>>,
}

/// An admission that grants at once, and gives each build `JOB=7`.
#[derive(Default)]
struct Recording {
    /// What it saw.
    log: Rc<RefCell<Log>>,
    /// Whether it cancels the builds once it grants the place.
    interrupt: bool,
    /// Whether it cancels the builds as the place ends.
    interrupt_at_end: bool,
    /// What the builds wrote.
    written: Arc<Mutex<Vec<u8>>>,
    /// Whether writing a build's output blocks until the test releases it.
    stuck: Option<Arc<Mutex<mpsc::Receiver<()>>>>,
}

/// A stream that keeps what it is given.
struct Kept(Arc<Mutex<Vec<u8>>>);

impl Write for Kept {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// A stream whose first write blocks until the sender of its receiver
/// closes.
struct Stuck(Arc<Mutex<mpsc::Receiver<()>>>);

impl Write for Stuck {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let _ = self.0.lock().unwrap().recv();
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// A place that records its end.
struct Recorded {
    /// What the admission saw.
    log: Rc<RefCell<Log>>,
    /// The flag that the place sets as it ends.
    cancel_at_end: Option<Cancel>,
}

impl Place for Recorded {
    fn variables(&self) -> Vec<(VariableName, String)> {
        vec![("JOB".parse().unwrap(), "7".to_owned())]
    }

    fn end(self: Box<Self>, exit_code: Option<i32>) {
        self.log.borrow_mut().ended.push(exit_code);
        if let Some(cancel) = &self.cancel_at_end {
            cancel.cancel();
        }
    }
}

impl Admission for Recording {
    fn admit(&mut self, asked: &Asked<'_>) -> Box<dyn Place> {
        let mut log = self.log.borrow_mut();
        log.admitted.push(asked.command.to_owned());
        log.asked
            .push((asked.cwd.to_path_buf(), asked.label.to_owned()));
        log.workspaces.push(asked.workspace.to_string());
        log.needs_place.push(asked.needs_place);
        if self.interrupt {
            asked.cancel.cancel();
        }
        Box::new(Recorded {
            log: Rc::clone(&self.log),
            cancel_at_end: self.interrupt_at_end.then(|| asked.cancel.clone()),
        })
    }

    fn output(&self) -> Box<dyn Write + Send> {
        match &self.stuck {
            Some(receiver) => Box::new(Stuck(Arc::clone(receiver))),
            None => Box::new(Kept(Arc::clone(&self.written))),
        }
    }
}

/// A store, run files and a workspace of one checkout.
struct World {
    /// The temporary directory.
    dir: tempfile::TempDir,
    /// The workspace.
    workspace: Workspace,
    /// Whether [`World::build`] leaves the units' permissions ungranted,
    /// as when no person answered.
    ungranted: bool,
}

impl World {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let name: WorkspaceName = "triage".parse().unwrap();
        let path = dir.path().join("triage");
        fs::create_dir_all(path.join("app")).unwrap();
        let checkout = Checkout::new(
            "app".to_owned(),
            Path::new("/nowhere/app"),
            path.join("app"),
            name.to_string(),
            "origin/main".to_owned(),
            unmade_clone(),
        );
        let mut workspace = Workspace::new(name, path, vec![checkout]);
        let store = Store::new(dir.path().join("workspaces"));
        assert_eq!(store.create(&mut workspace).unwrap(), Created::Written);
        Self {
            dir,
            workspace,
            ungranted: false,
        }
    }

    fn runs(&self) -> Runs {
        Runs::new(self.dir.path())
    }

    fn checkout(&self) -> PathBuf {
        self.workspace.path.join("app")
    }

    /// Runs the builds of `manifest` with `runs` and `admission`, and
    /// returns a word for how they ended, as the tests compare it.
    fn build(&mut self, runs: &Runs, manifest: &str, admission: &mut Recording) -> BuildEnded {
        let manifest = Manifest::parse(manifest, Path::new("mxv.toml")).unwrap();
        let store = Store::new(self.dir.path().join("workspaces"));
        // A person at a terminal grants the units' permissions, as `mxv up`
        // asks before it takes the lock.
        let lock = runs.lock(&self.workspace.name).unwrap();
        let id = runs.stable_id(&lock, &store, &self.workspace.name).unwrap();
        if !self.ungranted
            && let Granting::Asks(asks) =
                runs.granting(&id, &self.workspace, &manifest, &[]).unwrap()
        {
            runs.grant(&asks[0]).unwrap();
        }
        let end = runs
            .build(
                &lock,
                &store,
                &mut self.workspace,
                &manifest,
                &Starting::up(&[]),
                admission,
            )
            .unwrap();
        match end {
            BuildEnd::Passed(_) => BuildEnded::Passed,
            BuildEnd::Stopped { process, why } => match why {
                BuildStop::Failed { code, .. } => BuildEnded::Failed(process, code),
                BuildStop::Unstartable { .. } => BuildEnded::Unstartable(process),
                BuildStop::TimedOut { .. } => BuildEnded::TimedOut(process),
                BuildStop::Interrupted => BuildEnded::Interrupted(process),
            },
            BuildEnd::UnknownProcess(_) | BuildEnd::Unrunnable(_) | BuildEnd::Refused { .. } => {
                BuildEnded::Refused
            }
            BuildEnd::NotGranted { .. } => BuildEnded::NotGranted,
        }
    }
}

/// How [`World::build`] ended, without its proof of the lock.
#[derive(Debug, PartialEq, Eq)]
enum BuildEnded {
    Passed,
    Failed(String, Option<i32>),
    Unstartable(String),
    TimedOut(String),
    Interrupted(String),
    Refused,
    NotGranted,
}

fn process(name: &str, script: &str, more: &str) -> String {
    format!("[processes.{name}]\nargv = [\"true\"]\nbuild = [\"sh\", \"-c\", {script:?}]\n{more}")
}

#[test]
fn a_manifest_without_a_build_passes_without_asking_for_a_place() {
    let mut world = World::new();
    let mut admission = Recording::default();
    let runs = world.runs();

    let ended = world.build(&runs, "[processes.a]\nargv = [\"true\"]\n", &mut admission);

    assert_eq!(ended, BuildEnded::Passed);
    assert!(admission.log.borrow().admitted.is_empty());
    assert!(admission.log.borrow().ended.is_empty());
}

#[test]
fn every_build_runs_under_one_place_in_start_order_with_the_places_variables() {
    let mut world = World::new();
    let mut admission = Recording::default();
    let runs = world.runs();
    let manifest = format!(
        "{}\n{}",
        process("web", "echo web=$JOB >> built", "depends_on = [\"api\"]\n"),
        process("api", "echo api=$JOB >> built", ""),
    );

    let ended = world.build(&runs, &manifest, &mut admission);

    assert_eq!(ended, BuildEnded::Passed);
    assert_eq!(
        fs::read_to_string(world.checkout().join("built")).unwrap(),
        "api=7\nweb=7\n"
    );
    let log = admission.log.borrow();
    assert_eq!(log.admitted.len(), 1);
    assert!(log.admitted[0].starts_with("api: sh -c"));
    assert_eq!(log.asked, [(world.checkout(), "triage".to_owned())]);
    assert_eq!(log.ended, [Some(0)]);
}

#[test]
fn builds_that_all_need_no_place_ask_for_none() {
    let mut world = World::new();
    let mut admission = Recording::default();
    let runs = world.runs();
    let manifest = format!(
        "{}\n{}",
        process("api", "echo api >> built", "gate = false\n"),
        process("web", "echo web >> built", "gate = false\n"),
    );

    let ended = world.build(&runs, &manifest, &mut admission);

    assert_eq!(ended, BuildEnded::Passed);
    assert_eq!(
        fs::read_to_string(world.checkout().join("built")).unwrap(),
        "api\nweb\n"
    );
    assert_eq!(admission.log.borrow().needs_place, [false]);
}

#[test]
fn one_build_that_needs_a_place_puts_every_build_of_the_command_under_it() {
    let mut world = World::new();
    let mut admission = Recording::default();
    let runs = world.runs();
    let manifest = format!(
        "{}\n{}",
        process("api", "echo api=$JOB >> built", "gate = false\n"),
        process("web", "echo web=$JOB >> built", ""),
    );

    let ended = world.build(&runs, &manifest, &mut admission);

    assert_eq!(ended, BuildEnded::Passed);
    assert_eq!(
        fs::read_to_string(world.checkout().join("built")).unwrap(),
        "api=7\nweb=7\n"
    );
    assert_eq!(admission.log.borrow().needs_place, [true]);
}

#[test]
fn a_unit_whose_permissions_no_person_granted_runs_no_build_and_asks_for_no_place() {
    let mut world = World::new();
    world.ungranted = true;
    let mut admission = Recording::default();
    let runs = world.runs();
    let manifest = process("api", "touch built", "");

    let ended = world.build(&runs, &manifest, &mut admission);

    assert_eq!(ended, BuildEnded::NotGranted);
    assert!(!world.checkout().join("built").exists());
    assert!(admission.log.borrow().admitted.is_empty());
}

#[test]
fn a_selection_without_build_steps_is_still_checked_against_the_grant() {
    let mut world = World::new();
    world.ungranted = true;
    let mut admission = Recording::default();
    let runs = world.runs();

    let ended = world.build(
        &runs,
        "[processes.api]\nargv = [\"true\"]\n",
        &mut admission,
    );

    assert_eq!(ended, BuildEnded::NotGranted);
}

#[test]
fn routine_access_is_judged_again_under_the_lock() {
    let mut world = World::new();
    world.ungranted = true;
    let runs = world.runs();
    let checkout = world.checkout();
    fs::create_dir_all(&checkout).unwrap();
    git(&checkout, &["init", "--quiet"]);
    write(checkout.join(".gitignore"), "target/\n");
    let manifest = "[processes.api]\nargv = [\"true\"]\npermissions = { write = [\"target\"] }\n";

    let first = world.build(&runs, manifest, &mut Recording::default());
    let grants = world.dir.path().join("phase/grants");
    let written = grants.exists();
    // The question before the lock found nothing to ask, and the checkout
    // changes before the next command holds the lock.
    write(checkout.join(".gitignore"), "\n");
    let second = world.build(&runs, manifest, &mut Recording::default());

    assert_eq!(first, BuildEnded::Passed);
    assert!(!written);
    assert_eq!(second, BuildEnded::NotGranted);
}

#[test]
fn a_selection_of_containers_alone_asks_for_nothing() {
    let mut world = World::new();
    world.ungranted = true;
    let mut admission = Recording::default();
    let runs = world.runs();

    let ended = world.build(
        &runs,
        "[containers.db]\nimage = \"postgres:17.2\"\n",
        &mut admission,
    );

    assert_eq!(ended, BuildEnded::Passed);
    assert!(!world.dir.path().join("phase").join("grants").exists());
}

#[test]
fn a_build_asks_the_admission_with_the_workspaces_name() {
    let mut world = World::new();
    let mut admission = Recording::default();
    let runs = world.runs();

    let ended = world.build(&runs, &process("api", "true", ""), &mut admission);

    assert_eq!(ended, BuildEnded::Passed);
    assert_eq!(admission.log.borrow().workspaces, ["triage"]);
}

#[test]
fn a_failing_build_ends_the_place_with_its_code_and_the_later_builds_do_not_run() {
    let mut world = World::new();
    let mut admission = Recording::default();
    let runs = world.runs();
    let manifest = format!(
        "{}\n{}",
        process("web", "touch web-built", "depends_on = [\"api\"]\n"),
        process("api", "exit 3", ""),
    );

    let ended = world.build(&runs, &manifest, &mut admission);

    assert_eq!(ended, BuildEnded::Failed("api".to_owned(), Some(3)));
    assert!(!world.checkout().join("web-built").exists());
    assert_eq!(admission.log.borrow().ended, [Some(3)]);
}

#[test]
fn a_build_that_cannot_start_names_its_process_and_ends_the_place_without_a_code() {
    let mut world = World::new();
    let mut admission = Recording::default();
    let runs = world.runs();
    let manifest = "[processes.api]\nargv = [\"true\"]\nbuild = [\"/no/such/program\"]\n";

    let ended = world.build(&runs, manifest, &mut admission);

    assert_eq!(ended, BuildEnded::Unstartable("api".to_owned()));
    assert_eq!(admission.log.borrow().ended, [None]);
}

#[test]
fn a_build_that_outlives_the_deadline_ends_with_its_group() {
    let mut world = World::new();
    let mut admission = Recording::default();
    let runs = world.runs().with_build_wait(Duration::from_millis(300));
    let script = "sleep 60 & echo $$ > group; wait";

    let ended = world.build(&runs, &process("api", script, ""), &mut admission);

    assert_eq!(ended, BuildEnded::TimedOut("api".to_owned()));
    assert_eq!(admission.log.borrow().ended, [None]);
    let group: i32 = fs::read_to_string(world.checkout().join("group"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let group = rustix::process::Pid::from_raw(group).unwrap();
    assert!(rustix::process::test_kill_process_group(group).is_err());
}

#[test]
fn a_cancel_after_the_grant_stops_the_builds_as_an_interruption() {
    let mut world = World::new();
    let mut admission = Recording {
        interrupt: true,
        ..Recording::default()
    };
    let runs = world.runs();

    let ended = world.build(&runs, &process("api", "touch built", ""), &mut admission);

    assert_eq!(ended, BuildEnded::Interrupted("api".to_owned()));
    assert!(!world.checkout().join("built").exists());
    assert_eq!(admission.log.borrow().ended, [None]);
}

#[test]
fn runs_with_another_environment_look_up_the_programs_of_its_path() {
    use std::os::unix::fs::PermissionsExt as _;
    let world = World::new();
    let caller = |version: &str| {
        let bin = world.dir.path().join(version);
        fs::create_dir_all(&bin).unwrap();
        let redis = bin.join("redis-server");
        let line = format!("Redis server v={version} sha=00000000:0 malloc=libc bits=64");
        fs::write(&redis, format!("#!/bin/sh\necho '{line}'\n")).unwrap();
        fs::set_permissions(&redis, fs::Permissions::from_mode(0o755)).unwrap();
        CallerEnvironment::from_vars([(OsString::from("PATH"), bin.into_os_string())])
    };
    let service = "[service.cache]\nkind = \"redis\"\nenv = { CACHE_URL = \"{url}\" }\n";
    let manifest = Manifest::parse(service, Path::new("mxv.toml")).unwrap();
    let id = WorkspaceId::try_from("ws-1".to_owned()).unwrap();
    let version = |runs: &Runs| {
        let native = runs.inputs(&world.workspace, &id, &manifest).native;
        native.redis.unwrap().unwrap().version.to_string()
    };

    let first = world.runs().with_caller(caller("7.2.4"));
    assert_eq!(version(&first), "7.2.4");
    let second = first.clone().with_caller(caller("7.4.1"));
    assert_eq!(version(&second), "7.4.1");
    assert_eq!(version(&first), "7.2.4");
}

#[test]
fn a_build_makes_the_next_plan_look_up_the_services_programs_again() {
    use std::os::unix::fs::PermissionsExt as _;
    let mut world = World::new();
    let bin = world.dir.path().join("bin");
    let reads = world.dir.path().join("reads");
    fs::create_dir_all(&bin).unwrap();
    let redis = bin.join("redis-server");
    let script = format!(
        "#!/bin/sh\necho read >> '{}'\necho 'Redis server v=7.2.4 sha=00000000:0 malloc=libc bits=64'\n",
        reads.display()
    );
    fs::write(&redis, script).unwrap();
    fs::set_permissions(&redis, fs::Permissions::from_mode(0o755)).unwrap();
    let caller = CallerEnvironment::from_vars([(
        OsString::from("PATH"),
        OsString::from(format!("{}:/usr/bin:/bin", bin.display())),
    )]);
    let runs = world
        .runs()
        .with_caller(caller)
        .with_own_command(Path::new("/nowhere/mxv"), &[]);
    let service = "[service.cache]\nkind = \"redis\"\nenv = { CACHE_URL = \"{url}\" }\n";
    let text = format!("{service}\n{}", process("api", "true", ""));
    let count = || fs::read_to_string(&reads).unwrap().lines().count();

    let ended = world.build(&runs, &text, &mut Recording::default());

    assert_eq!(ended, BuildEnded::Passed);
    assert_eq!(
        count(),
        1,
        "the plans before the build looked more than once"
    );
    let manifest = Manifest::parse(&text, Path::new("mxv.toml")).unwrap();
    for _ in 0..2 {
        runs.status(&world.workspace, Some(&manifest)).unwrap();
        assert_eq!(count(), 2);
    }
}

#[test]
fn a_build_runs_in_its_processs_directory() {
    let mut world = World::new();
    let mut admission = Recording::default();
    let runs = world.runs();
    fs::create_dir_all(world.checkout().join("server")).unwrap();
    write(world.checkout().join("server/seen"), "");

    let ended = world.build(
        &runs,
        &process("api", "test -e seen", "cwd = \"server\"\n"),
        &mut admission,
    );

    assert_eq!(ended, BuildEnded::Passed);
    assert_eq!(
        admission.log.borrow().asked[0].0,
        world.checkout().join("server")
    );
}

#[test]
fn a_cancel_as_the_place_ends_stops_the_command_after_the_builds_passed() {
    let mut world = World::new();
    let mut admission = Recording {
        interrupt_at_end: true,
        ..Recording::default()
    };
    let runs = world.runs();

    let ended = world.build(&runs, &process("api", "touch built", ""), &mut admission);

    assert_eq!(ended, BuildEnded::Interrupted("api".to_owned()));
    assert!(world.checkout().join("built").exists());
    assert_eq!(admission.log.borrow().ended, [Some(0)]);
}

#[test]
fn a_builds_output_and_errors_reach_the_admissions_stream_as_whole_lines() {
    let mut world = World::new();
    let mut admission = Recording::default();
    let runs = world.runs();
    let script = "echo first; echo second >&2; echo third";

    let ended = world.build(&runs, &process("api", script, ""), &mut admission);

    assert_eq!(ended, BuildEnded::Passed);
    let written = String::from_utf8_lossy(&admission.written.lock().unwrap()).into_owned();
    let mut lines: Vec<&str> = written.lines().collect();
    lines.sort_unstable();
    assert_eq!(lines, ["first", "second", "third"], "{written}");
    assert!(written.find("first") < written.find("third"), "{written}");
}

/// Sends `SIGKILL` to the process whose id the file at `path` holds.
fn kill(path: &Path) {
    let pid: i32 = fs::read_to_string(path).unwrap().trim().parse().unwrap();
    let pid = rustix::process::Pid::from_raw(pid).unwrap();
    let _ = rustix::process::kill_process(pid, rustix::process::Signal::KILL);
}

/// Reports whether the process whose id the file at `path` holds still
/// runs.
fn runs_still(path: &Path) -> bool {
    let pid: i32 = fs::read_to_string(path).unwrap().trim().parse().unwrap();
    let pid = rustix::process::Pid::from_raw(pid).unwrap();
    rustix::process::test_kill_process(pid).is_ok()
}

#[test]
fn a_build_that_leaves_a_process_in_its_group_passes_and_mxv_says_it_stopped_it() {
    let mut world = World::new();
    let mut admission = Recording::default();
    let runs = world.runs();
    let script = "sleep 40 & echo $! > left; echo the-last-line";
    let started = Instant::now();

    let ended = world.build(&runs, &process("api", script, ""), &mut admission);

    let took = started.elapsed();
    let left = world.checkout().join("left");
    let still = runs_still(&left);
    kill(&left);
    assert_eq!(ended, BuildEnded::Passed);
    assert!(!still, "the process that the build left kept running");
    assert!(took < Duration::from_secs(20), "{took:?}");
    assert_eq!(
        String::from_utf8_lossy(&admission.written.lock().unwrap()),
        "the-last-line\nmxv stopped processes that the build of api left running.\n"
    );
}

#[test]
fn a_build_past_its_deadline_stops_timed_out() {
    let mut world = World::new();
    let mut admission = Recording::default();
    let runs = world.runs().with_build_wait(Duration::from_millis(300));
    let script = "while :; do echo the-build-runs; sleep 0.05; done";
    let started = Instant::now();

    let ended = world.build(&runs, &process("api", script, ""), &mut admission);

    let took = started.elapsed();
    assert_eq!(ended, BuildEnded::TimedOut("api".to_owned()));
    assert!(took < Duration::from_secs(20), "{took:?}");
    assert_eq!(admission.log.borrow().ended, [None]);
}

#[test]
fn the_deadline_ends_a_build_whose_output_nobody_reads() {
    let mut world = World::new();
    let (keep, receiver) = mpsc::channel::<()>();
    let mut admission = Recording {
        stuck: Some(Arc::new(Mutex::new(receiver))),
        ..Recording::default()
    };
    // The stream is released once the build returns, or after 15 seconds,
    // so a build that waits for it fails this test rather than hanging it.
    let (returned, wait) = mpsc::channel::<()>();
    let release = std::thread::spawn(move || {
        let _ = wait.recv_timeout(Duration::from_secs(15));
        drop(keep);
    });
    let runs = world.runs().with_build_wait(Duration::from_millis(300));
    let script = "while :; do echo the-pipe-fills; done";
    let started = Instant::now();

    let ended = world.build(&runs, &process("api", script, ""), &mut admission);

    let took = started.elapsed();
    drop(returned);
    release.join().unwrap();
    assert_eq!(ended, BuildEnded::TimedOut("api".to_owned()));
    assert!(
        took < Duration::from_secs(10),
        "the 300 ms deadline took {took:?}"
    );
    assert_eq!(admission.log.borrow().ended, [None]);
}

/// A manifest whose one unit declares no permissions, so it runs outside
/// the sandbox and asks for a grant.
const UNSANDBOXED: &str = "[processes.api]\nargv = [\"true\"]\n";

/// Rewrites the record of `world`'s workspace as an earlier mxv wrote it,
/// without a stable id, and returns the store that holds it.
fn without_stable_id(world: &mut World) -> Store {
    let store = Store::new(world.dir.path().join("workspaces"));
    let path = store.path(&world.workspace.name);
    let mut record: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    record.as_object_mut().unwrap().remove("id");
    record["version"] = 2.into();
    write(&path, record.to_string());
    world.workspace.id = None;
    assert_eq!(store.read(&world.workspace.name).unwrap().unwrap().id, None);
    store
}

#[test]
fn granting_leaves_the_record_of_a_workspace_without_a_stable_id_unchanged() {
    let mut world = World::new();
    let runs = world.runs();
    let manifest = Manifest::parse(UNSANDBOXED, Path::new("mxv.toml")).unwrap();
    let store = without_stable_id(&mut world);
    let record = store.path(&world.workspace.name);
    let before = fs::read(&record).unwrap();

    let granting = runs
        .granting(
            &WorkspaceId::mint().unwrap(),
            &world.workspace,
            &manifest,
            &[],
        )
        .unwrap();

    assert!(matches!(granting, Granting::Asks(_)));
    assert_eq!(fs::read(&record).unwrap(), before);
    assert_eq!(store.read(&world.workspace.name).unwrap().unwrap().id, None);
}

#[test]
fn the_stable_id_is_saved_under_the_workspaces_lock_and_read_back_after() {
    let mut world = World::new();
    let runs = world.runs();
    let store = without_stable_id(&mut world);
    let lock = runs.lock(&world.workspace.name).unwrap();

    let id = runs
        .stable_id(&lock, &store, &world.workspace.name)
        .unwrap();

    let saved = store.read(&world.workspace.name).unwrap().unwrap().id;
    assert_eq!(saved.as_ref(), Some(&id));
    assert_eq!(
        runs.stable_id(&lock, &store, &world.workspace.name)
            .unwrap(),
        id
    );
}

#[test]
fn the_stable_id_refuses_the_lock_of_another_workspace_and_writes_nothing() {
    let mut world = World::new();
    let runs = world.runs();
    let store = without_stable_id(&mut world);
    let other: WorkspaceName = "other".parse().unwrap();
    let lock = runs.lock(&other).unwrap();
    let record = store.path(&world.workspace.name);
    let before = fs::read(&record).unwrap();

    let refused = runs.stable_id(&lock, &store, &world.workspace.name);

    assert!(
        matches!(refused, Err(Error::WrongLock { .. })),
        "{refused:?}"
    );
    assert_eq!(fs::read(&record).unwrap(), before);
}

/// Returns every lock file of a grant under `dir`.
fn grant_locks(dir: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut left = vec![dir.to_path_buf()];
    while let Some(next) = left.pop() {
        for entry in fs::read_dir(&next).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                left.push(path);
            } else if path
                .extension()
                .is_some_and(|extension| extension == "lock")
                && path.parent().and_then(Path::file_name) == Some("grants".as_ref())
            {
                found.push(path);
            }
        }
    }
    found
}

#[test]
fn a_grant_that_another_grant_holds_the_lock_of_is_grants_busy_with_the_lock_file() {
    let world = World::new();
    let runs = world.runs().with_lock_wait(Duration::from_millis(50));
    let manifest = Manifest::parse(UNSANDBOXED, Path::new("mxv.toml")).unwrap();
    let Granting::Asks(asks) = runs
        .granting(
            &WorkspaceId::mint().unwrap(),
            &world.workspace,
            &manifest,
            &[],
        )
        .unwrap()
    else {
        panic!("the unsandboxed unit asks for nothing");
    };
    runs.grant(&asks[0]).unwrap();
    let locks = grant_locks(world.dir.path());
    assert_eq!(locks.len(), 1, "{locks:?}");
    let _held = crate::store::lock(&locks[0], Duration::ZERO).unwrap();

    let busy = runs.grant(&asks[0]);

    assert!(
        matches!(&busy, Err(Error::GrantsBusy { path }) if path == &locks[0]),
        "{busy:?}"
    );
}

#[test]
fn the_stable_id_of_a_record_that_cannot_be_written_is_the_stores_error_and_the_record_keeps_no_id()
{
    use std::os::unix::fs::PermissionsExt as _;

    let mut world = World::new();
    let runs = world.runs();
    let store = without_stable_id(&mut world);
    let lock = runs.lock(&world.workspace.name).unwrap();
    let records = world.dir.path().join("workspaces");
    let before = fs::read(store.path(&world.workspace.name)).unwrap();
    fs::set_permissions(&records, fs::Permissions::from_mode(0o555)).unwrap();

    let refused = runs.stable_id(&lock, &store, &world.workspace.name);

    fs::set_permissions(&records, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(
        matches!(refused, Err(Error::Unwritable { .. })),
        "{refused:?}"
    );
    assert_eq!(fs::read(store.path(&world.workspace.name)).unwrap(), before);
    assert_eq!(store.read(&world.workspace.name).unwrap().unwrap().id, None);
}

#[test]
fn the_stable_id_beside_an_older_retiring_archive_without_an_id_is_archive_unfinished_and_writes_nothing()
 {
    let mut world = World::new();
    let runs = world.runs();
    let store = without_stable_id(&mut world);
    let archive = world.dir.path().join("archives/triage");
    fs::create_dir_all(&archive).unwrap();
    let record = serde_json::json!({
        "version": 2,
        "id": "a".repeat(32),
        "state": "retiring",
        "time": 0,
        "name": "triage",
        "kind": "clone",
        "path": "/nowhere/triage",
        "checkouts": [],
    });
    write(archive.join("archive.json"), record.to_string());
    let lock = runs.lock(&world.workspace.name).unwrap();
    let before = fs::read(store.path(&world.workspace.name)).unwrap();

    let refused = runs.stable_id(&lock, &store, &world.workspace.name);

    assert!(
        matches!(
            refused,
            Err(Error::ArchiveUnfinished { ref name, readable: true }) if name == &world.workspace.name
        ),
        "{refused:?}"
    );
    assert_eq!(fs::read(store.path(&world.workspace.name)).unwrap(), before);
}

#[test]
fn the_stable_id_of_a_record_deleted_while_the_caller_waited_for_the_lock_is_record_missing() {
    let mut world = World::new();
    let runs = world.runs();
    let store = without_stable_id(&mut world);
    let held = runs.lock(&world.workspace.name).unwrap();
    let waiter = {
        let runs = runs.clone();
        let store = Store::new(world.dir.path().join("workspaces"));
        let name = world.workspace.name.clone();
        std::thread::spawn(move || {
            let lock = runs.lock(&name).unwrap();
            runs.stable_id(&lock, &store, &name)
        })
    };
    // An `mxv archive` or `mxv remove` that holds the lock deletes the
    // record before it releases the lock.
    fs::remove_file(store.path(&world.workspace.name)).unwrap();
    drop(held);

    let gone = waiter.join().unwrap();

    assert!(
        matches!(gone, Err(Error::RecordMissing { ref name }) if name == &world.workspace.name),
        "{gone:?}"
    );
    assert!(!store.path(&world.workspace.name).exists());
}
