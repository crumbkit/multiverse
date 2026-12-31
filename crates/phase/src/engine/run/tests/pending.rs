//! What `pending` says an `up` would do, with the fake host and container
//! runners of the run tests. Each test also runs the `up`, so an answer that
//! `up` contradicts fails.

#![expect(clippy::disallowed_methods, reason = "the tests read the real clock")]

use std::sync::mpsc;
use std::time::{Duration, Instant};

use super::oneshot::provisioning_app;
use super::{Env, World, container_app, host_app, name, outcome, plan};
use crate::cancel::Cancel;
use crate::engine::run::recorded_end::MOST_WAIT;
use crate::engine::run::{Pending, PendingWhy};
use crate::error::PhaseError;
use crate::name::AppName;
use crate::phase::UpDeadlines;
use crate::plan::probe::{Probe, ProbeCheck};
use crate::plan::{AppPlan, Plan};
use crate::record::run::{Ended, EntryState, Exit, ObjectKey};
use crate::record::store::{Journal, RunStore};
use crate::record::testing::workspace;
use crate::report::{AppOutcome, StartProblem};
use crate::select::Selection;
use crate::source::Source;

/// Returns a plan of the server `db` and the oneshot `tables`, which depends
/// on it. `tables` comes first, as an app may stand before one it needs.
fn served(db: AppPlan) -> Plan {
    plan(vec![provisioning_app("tables", false, &["db"]), db])
}

/// Returns a world in which `up` has started `served` and the oneshot
/// completed.
fn started() -> World {
    let world = World::new();
    world.host.ends_as("tables/provision", Exit::Code(0));
    let plan = served(host_app("db", None, &[]));
    world.up(&plan, &Selection::All, &Env::default()).unwrap();
    world
}

/// Returns `host_app` of `app` with another command.
fn changed(app: &str) -> AppPlan {
    let mut plan = host_app(app, None, &[]);
    plan.processes[0].run = vec!["./serve".into(), "--verbose".into()];
    plan
}

/// Returns the names `apps`.
fn names(apps: &[&str]) -> Vec<AppName> {
    apps.iter().map(|app| name(app)).collect()
}

/// Returns what `pending` says of `apps` in `plan`, after it checked that
/// the read launched and stopped nothing and left the record as it was.
fn pending(world: &World, plan: &Plan, apps: &[&str]) -> Vec<(String, PendingWhy)> {
    let (launches, stops) = (world.host.launches(), world.host.stops());
    let record = world.record().map(|record| format!("{record:?}"));
    let pending = world
        .engine()
        .pending(plan, &names(apps), &Env::default())
        .unwrap();
    assert_eq!(world.host.launches(), launches);
    assert_eq!(world.host.stops(), stops);
    assert_eq!(world.record().map(|record| format!("{record:?}")), record);
    pending
        .into_iter()
        .map(|Pending { app, why }| (app.to_string(), why))
        .collect()
}

#[test]
fn pending_names_every_app_of_a_workspace_that_never_ran_in_the_order_up_starts_them() {
    let world = World::new();
    let plan = served(host_app("db", None, &[]));

    assert_eq!(
        pending(&world, &plan, &["tables", "db"]),
        [
            ("db".to_owned(), PendingWhy::Start),
            ("tables".to_owned(), PendingWhy::Start)
        ]
    );
}

#[test]
fn pending_is_empty_when_up_would_change_nothing() {
    let world = started();
    let plan = served(host_app("db", None, &[]));

    assert!(pending(&world, &plan, &["db", "tables"]).is_empty());

    let report = world.up(&plan, &Selection::All, &Env::default()).unwrap();
    assert_eq!(outcome(&report, "db"), &AppOutcome::AlreadyRunning);
    assert_eq!(outcome(&report, "tables"), &AppOutcome::AlreadyRunning);
}

#[test]
fn a_forgotten_completion_makes_pending_name_the_oneshot_and_up_run_it_once() {
    let world = started();
    let plan = served(host_app("db", None, &[]));
    let forget = |app: &str| {
        world
            .engine()
            .forget_completion(&workspace(), &name(app))
            .unwrap()
    };

    // Only an app with a completion has one to forget.
    assert!(!forget("db"));
    assert!(!forget("web"));
    assert!(pending(&world, &plan, &["db", "tables"]).is_empty());
    assert!(forget("tables"));
    assert!(!forget("tables"));

    assert_eq!(
        pending(&world, &plan, &["db", "tables"]),
        [("tables".to_owned(), PendingWhy::Start)]
    );
    let report = world.up(&plan, &Selection::All, &Env::default()).unwrap();
    assert_eq!(outcome(&report, "db"), &AppOutcome::AlreadyRunning);
    assert_eq!(outcome(&report, "tables"), &AppOutcome::Started);
    let report = world.up(&plan, &Selection::All, &Env::default()).unwrap();
    assert_eq!(outcome(&report, "tables"), &AppOutcome::AlreadyRunning);
}

#[test]
fn forgetting_a_completion_in_a_workspace_without_a_run_record_writes_none() {
    let world = World::new();
    let forgot = world
        .engine()
        .forget_completion(&workspace(), &name("tables"));
    assert!(!forgot.unwrap());
    assert!(world.record().is_none());
}

#[test]
fn pending_names_a_stopped_app_and_the_oneshot_that_depends_on_it() {
    let world = started();
    world.host.state.borrow_mut().alive.clear();
    let plan = served(host_app("db", None, &[]));

    assert_eq!(
        pending(&world, &plan, &["db", "tables"]),
        [
            ("db".to_owned(), PendingWhy::Start),
            ("tables".to_owned(), PendingWhy::Start)
        ]
    );
}

#[test]
fn pending_names_a_drifted_app_as_a_restart_and_the_completed_oneshot_behind_it_as_a_start() {
    let world = started();
    let plan = served(changed("db"));

    assert_eq!(
        pending(&world, &plan, &["db", "tables"]),
        [
            ("db".to_owned(), PendingWhy::Restart),
            ("tables".to_owned(), PendingWhy::Start)
        ]
    );

    let report = world.up(&plan, &Selection::All, &Env::default()).unwrap();
    assert_eq!(outcome(&report, "db"), &AppOutcome::Restarted);
    assert_eq!(outcome(&report, "tables"), &AppOutcome::Started);
}

#[test]
fn pending_leaves_out_a_oneshot_that_runs_once_when_its_dependency_restarts() {
    let world = World::new();
    world.host.ends_as("tables/provision", Exit::Code(0));
    let once = |db: AppPlan| plan(vec![db, provisioning_app("tables", true, &["db"])]);
    let first = once(host_app("db", None, &[]));
    world.up(&first, &Selection::All, &Env::default()).unwrap();
    let plan = once(changed("db"));

    assert_eq!(
        pending(&world, &plan, &["db", "tables"]),
        [("db".to_owned(), PendingWhy::Restart)]
    );

    let report = world.up(&plan, &Selection::All, &Env::default()).unwrap();
    assert_eq!(outcome(&report, "tables"), &AppOutcome::AlreadyRunning);
}

#[test]
fn pending_names_only_the_apps_it_is_asked_about_and_none_for_no_name() {
    let world = World::new();
    let plan = plan(vec![
        host_app("db", None, &[]),
        host_app("web", None, &["db"]),
        container_app("cache"),
    ]);

    assert!(pending(&world, &plan, &[]).is_empty());
    assert_eq!(
        pending(&world, &plan, &["web"]),
        [("web".to_owned(), PendingWhy::Start)]
    );
    assert_eq!(
        pending(&world, &plan, &["cache"]),
        [("cache".to_owned(), PendingWhy::Start)]
    );
}

#[test]
fn pending_of_an_app_that_the_plan_lacks_is_an_unknown_target() {
    let world = World::new();
    let plan = plan(vec![host_app("db", None, &[])]);

    let error = world
        .engine()
        .pending(&plan, &names(&["web"]), &Env::default())
        .unwrap_err();

    assert!(
        matches!(error, PhaseError::UnknownTarget { .. }),
        "{error:?}"
    );
}

/// Returns the server `db`, which is ready once it logs `ready`.
fn logging_db() -> AppPlan {
    let mut db = host_app("db", None, &[]);
    db.processes[0].ready = Some(Probe::new(ProbeCheck::log("^ready$".to_owned())));
    db.processes[0].ready_timeout = Duration::from_millis(200);
    db
}

/// Has the next follower of the log of `db` hand over `line`.
fn logs(world: &World, line: &str) {
    world
        .host
        .state
        .borrow_mut()
        .logs
        .insert("db.server.log".to_owned(), vec![line.to_owned()]);
}

/// Returns a world whose record is the one that a start of `logging_db` that
/// died during the readiness wait leaves.
fn cut_off() -> World {
    cut_off_start_of(&plan(vec![logging_db()]))
}

/// Returns a world whose record is the one that a start of `plan`, which holds
/// a `logging_db`, leaves when it dies during the readiness wait.
fn cut_off_start_of(plan: &Plan) -> World {
    let world = World::new();
    logs(&world, "ready");
    world.up(plan, &Selection::All, &Env::default()).unwrap();
    world.edit(|record| {
        record.processes[0].ready = None;
        record.processes[0].log_start = Some(7);
    });
    world
}

#[test]
fn up_waits_for_a_running_process_that_no_operation_saw_ready_and_then_leaves_it_alone() {
    let world = cut_off();
    let plan = plan(vec![logging_db()]);
    assert_eq!(
        pending(&world, &plan, &["db"]),
        [("db".to_owned(), PendingWhy::Wait)]
    );
    logs(&world, "ready");

    let report = world.up(&plan, &Selection::All, &Env::default()).unwrap();

    assert_eq!(outcome(&report, "db"), &AppOutcome::AlreadyRunning);
    assert_eq!(world.host.launches(), ["db/server"]);
    assert!(world.host.stops().is_empty());
    // The wait reads the lines of this start alone.
    assert_eq!(world.host.state.borrow().followed_after, [0, 7]);
    assert!(pending(&world, &plan, &["db"]).is_empty());
}

#[test]
fn up_fails_on_a_running_process_that_does_not_become_ready_and_leaves_it_running() {
    let world = cut_off();
    let plan = plan(vec![logging_db()]);

    let report = world.up(&plan, &Selection::All, &Env::default()).unwrap();

    assert!(
        matches!(
            outcome(&report, "db"),
            AppOutcome::Failed {
                problem: StartProblem::NotReady { .. },
                ..
            }
        ),
        "{report:?}"
    );
    assert!(world.host.stops().is_empty());
    assert_eq!(world.host.running(), 2);
    assert_eq!(
        pending(&world, &plan, &["db"]),
        [("db".to_owned(), PendingWhy::Wait)]
    );
}

#[test]
fn up_waits_when_the_record_names_only_the_keeper_of_a_start_that_was_cut_off() {
    let world = cut_off();
    world.edit(|record| {
        record.processes[0].host = None;
        record.processes[0].state = EntryState::Planned;
    });
    let plan = plan(vec![logging_db()]);
    assert_eq!(
        pending(&world, &plan, &["db"]),
        [("db".to_owned(), PendingWhy::Wait)]
    );

    let report = world.up(&plan, &Selection::All, &Env::default()).unwrap();

    assert_ne!(outcome(&report, "db"), &AppOutcome::AlreadyRunning);
    assert_eq!(world.host.launches(), ["db/server"]);
}

#[test]
fn a_process_that_a_version_6_record_names_as_ready_is_left_alone_and_one_without_waits_from_the_logs_start()
 {
    let world = cut_off();
    let plan = plan(vec![logging_db()]);
    world.edit(|record| record.processes[0].log_start = None);
    logs(&world, "ready");
    world.up(&plan, &Selection::All, &Env::default()).unwrap();
    assert_eq!(world.host.state.borrow().followed_after, [0, 0]);

    // The record holds the readiness, as 0.17.0 writes it.
    world.edit(|record| record.processes[0].log_start = None);
    assert!(pending(&world, &plan, &["db"]).is_empty());
    let report = world.up(&plan, &Selection::All, &Env::default()).unwrap();
    assert_eq!(outcome(&report, "db"), &AppOutcome::AlreadyRunning);
    assert_eq!(world.host.state.borrow().followed_after.len(), 2);
}

#[test]
fn left_alone_leaves_out_an_unready_process_only_when_its_probe_runs_a_command() {
    let world = cut_off();
    assert_eq!(
        world
            .engine()
            .left_alone(&plan(vec![logging_db()]), &Env::default())
            .unwrap(),
        [name("db")].into()
    );

    let mut db = logging_db();
    // The probe's command runs in the app's directory.
    db.source = Source::checkout("/".into(), None);
    db.processes[0].ready = Some(Probe::new(ProbeCheck::command(vec![
        "/usr/bin/true".into(),
    ])));
    let plan = plan(vec![db]);
    let world = World::new();
    world.up(&plan, &Selection::All, &Env::default()).unwrap();
    assert_eq!(
        world.engine().left_alone(&plan, &Env::default()).unwrap(),
        [name("db")].into()
    );
    world.edit(|record| record.processes[0].ready = None);

    assert!(
        world
            .engine()
            .left_alone(&plan, &Env::default())
            .unwrap()
            .is_empty()
    );
}

#[test]
fn up_starts_a_process_again_when_the_keeper_that_the_record_names_ends_without_starting_it() {
    let world = cut_off();
    world.edit(|record| {
        record.processes[0].host = None;
        record.processes[0].state = EntryState::Planned;
    });
    // The keeper still runs when `up` reads the record and is gone at the
    // next look, as one that was never told to go.
    world.host.ends_after_looks("db/server", 2, false);
    let plan = plan(vec![logging_db()]);

    let report = world.up(&plan, &Selection::All, &Env::default()).unwrap();

    assert_eq!(world.host.launches(), ["db/server", "db/server"]);
    assert_ne!(outcome(&report, "db"), &AppOutcome::AlreadyRunning);
}

/// Returns `logging_db` with a timeout that no test reaches.
fn patient_db() -> Plan {
    let mut db = logging_db();
    db.processes[0].ready_timeout = Duration::from_secs(60);
    plan(vec![db])
}

#[test]
fn up_returns_the_failure_of_a_process_that_ended_once_its_keeper_has_recorded_the_end() {
    let world = cut_off_start_of(&patient_db());
    world.host.ends_after_looks("db/server", 10, true);
    let state = world.state.path().to_path_buf();
    let (follows, followed) = mpsc::channel();
    world.host.state.borrow_mut().follows = Some(follows);
    // The keeper's writer waits for the lock that `up` holds, and is slow. It
    // asks for the lock only once `up` has it, and ends when `up` returned
    // without following the log.
    let keeper = std::thread::spawn(move || {
        if followed.recv().is_err() {
            return;
        }
        let store = RunStore::new(&state);
        let mut journal = Journal::open(&store, &workspace(), Duration::from_secs(60)).unwrap();
        std::thread::sleep(Duration::from_millis(300));
        let key = ObjectKey::Process(name("db"), name("server"));
        let ended = Ended::by_itself(Some(Exit::Code(7)));
        journal.stopped_after(&key, ended).unwrap();
    });
    let mut engine = world.engine();
    engine.settings.lock_wait = Duration::from_secs(60);
    let late = Instant::now() + Duration::from_secs(60);

    let report = engine
        .up(
            &patient_db(),
            &Selection::All,
            &Env::default(),
            UpDeadlines::new(late, late),
            &Cancel::new(),
        )
        .unwrap();
    let record = world.record().unwrap();

    world.host.state.borrow_mut().follows = None;
    keeper.join().unwrap();
    assert_eq!(
        outcome(&report, "db"),
        &AppOutcome::failed_earlier(name("server"), StartProblem::exited(None, None))
    );
    let ended = record.host_pair(&name("db"), &name("server")).1.unwrap();
    assert_eq!(ended.ended, Some(Ended::by_itself(Some(Exit::Code(7)))));
}

#[test]
fn up_returns_the_same_failure_when_the_keeper_records_no_end_in_time() {
    let world = cut_off_start_of(&patient_db());
    world.host.ends_after_looks("db/server", 10, true);
    let begun = Instant::now();

    let report = world
        .up(&patient_db(), &Selection::All, &Env::default())
        .unwrap();

    assert_eq!(
        outcome(&report, "db"),
        &AppOutcome::failed_earlier(name("server"), StartProblem::exited(None, None))
    );
    // The process belongs to an earlier start, whose secrets this one may not
    // know.
    assert!(report.apps.iter().all(|app| app.log_start.is_none()));
    assert!(begun.elapsed() < Duration::from_secs(30));
}

#[test]
fn up_waits_for_no_keeper_when_the_process_still_runs_or_the_keeper_is_gone() {
    let world = cut_off();
    let begun = Instant::now();
    // The process keeps running, and `up` gives up after its 200 ms.
    world
        .up(&plan(vec![logging_db()]), &Selection::All, &Env::default())
        .unwrap();
    assert!(begun.elapsed() < MOST_WAIT, "{:?}", begun.elapsed());

    let world = cut_off_start_of(&patient_db());
    world.host.ends_after_looks("db/server", 10, false);
    let begun = Instant::now();
    let report = world
        .up(&patient_db(), &Selection::All, &Env::default())
        .unwrap();
    assert!(
        matches!(outcome(&report, "db"), AppOutcome::Failed { .. }),
        "{report:?}"
    );
    assert!(begun.elapsed() < MOST_WAIT, "{:?}", begun.elapsed());
}
