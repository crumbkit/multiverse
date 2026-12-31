//! `up` of apps that do not depend on each other, which it starts together,
//! with the fake host and container runners of the run tests.
//!
//! The launch of one app writes the ready line of another, so each test
//! fixes the order of events and depends on no timing.

use std::collections::BTreeSet;
use std::time::Duration;

use super::{
    Env, World, container_app, deadlines, host_app, name, notes, outcome, plan, soon, state_of,
};
use crate::cancel::Cancel;
use crate::clock::skip;
use crate::engine::wait_notice::{Notices, WaitNotice};
use crate::phase::UpDeadlines;
use crate::plan::probe::{Probe, ProbeCheck};
use crate::plan::{AppPlan, Plan, ProcessKind, ProcessPlan};
use crate::record::run::{EntryState, RunRecord};
use crate::report::{AppOutcome, Note, Report};
use crate::select::Selection;

/// A timeout that no test reaches on its own clock.
const PATIENT: Duration = Duration::from_secs(60);

/// Returns a host app whose process is ready once it writes `ready`, and
/// which depends on `depends`.
fn logging(app: &str, depends: &[&str]) -> AppPlan {
    let mut plan = host_app(app, None, depends);
    plan.processes[0].ready = Some(Probe::new(ProbeCheck::log("^ready$".to_owned())));
    plan.processes[0].ready_timeout = PATIENT;
    plan
}

/// Returns `app` with another command, so `up` replaces its running process.
fn changed(mut app: AppPlan) -> AppPlan {
    app.processes[0].run = vec!["./serve".into(), "--verbose".into()];
    app
}

/// Gives the log of `app` its ready line from the start.
fn ready_at_once(world: &World, app: &str) {
    world
        .host
        .state
        .borrow_mut()
        .logs
        .insert(format!("{app}.server.log"), vec!["ready".to_owned()]);
}

fn up(world: &World, plan: &Plan) -> Report {
    world.up(plan, &Selection::All, &Env::default()).unwrap()
}

/// Reports whether `record` holds the readiness of the process of `app`.
fn recorded_ready(record: &RunRecord, app: &str) -> bool {
    record
        .host_pair(&name(app), &name("server"))
        .1
        .is_some_and(|entry| entry.observed_ready())
}

/// Reports whether the process that the fake host last launched for `app`
/// runs.
fn runs(world: &World, app: &str) -> bool {
    let state = world.host.state.borrow();
    let (_, pid) = state.pids[&format!("{app}/server")];
    state.alive.contains(&pid)
}

#[test]
fn independent_apps_become_ready_together() {
    let world = World::new();
    world.host.launch_writes("b/server", "a/server", "ready");
    let plan = plan(vec![logging("a", &[]), host_app("b", None, &[])]);

    let report = up(&world, &plan);

    assert_eq!(outcome(&report, "a"), &AppOutcome::Started);
    assert_eq!(outcome(&report, "b"), &AppOutcome::Started);
    let record = world.record().unwrap();
    assert!(recorded_ready(&record, "a"));
    assert!(recorded_ready(&record, "b"));
}

#[test]
fn an_app_launches_once_its_dependency_is_recorded_ready_while_an_unrelated_app_still_waits() {
    let world = World::new();
    ready_at_once(&world, "db");
    world
        .host
        .launch_writes("web/server", "slow/server", "ready");
    let plan = plan(vec![
        logging("slow", &[]),
        logging("db", &[]),
        host_app("web", None, &["db"]),
    ]);

    let report = up(&world, &plan);

    assert_eq!(
        world.host.launches(),
        ["slow/server", "db/server", "web/server"]
    );
    let at_web = world.host.state.borrow().records_at_launch[2]
        .clone()
        .unwrap();
    assert!(recorded_ready(&at_web, "db"));
    assert!(!recorded_ready(&at_web, "slow"));
    assert_eq!(state_of(&at_web, "slow"), Some(EntryState::Running));
    assert_eq!(outcome(&report, "slow"), &AppOutcome::Started);
}

#[test]
fn a_failure_while_another_app_waits_launches_nothing_more_and_reports_the_waiting_app() {
    let world = World::new();
    world.host.ends("b/server");
    let plan = plan(vec![
        logging("a", &[]),
        host_app("b", None, &[]),
        host_app("c", None, &[]),
    ]);

    let report = up(&world, &plan);

    assert_eq!(world.host.launches(), ["a/server", "b/server"]);
    // The host program stops the apps that the report names as started.
    assert_eq!(outcome(&report, "a"), &AppOutcome::Started);
    assert!(
        matches!(outcome(&report, "b"), AppOutcome::Failed { .. }),
        "{report:?}"
    );
    assert_eq!(outcome(&report, "c"), &AppOutcome::NotStarted);
    assert_eq!(world.host.stops(), ["b/server"]);
    let record = world.record().unwrap();
    assert_eq!(state_of(&record, "a"), Some(EntryState::Running));
    assert!(!recorded_ready(&record, "a"));
}

#[test]
fn a_failed_app_stops_its_own_processes_and_none_of_an_app_launched_between_them() {
    let world = World::new();
    world.host.launch_writes("b/server", "a/server", "ready");
    world.host.ends("a/worker");
    let mut a = logging("a", &[]);
    let mut worker = ProcessPlan::new(name("worker"), vec!["./work".into()]);
    worker.depends = vec![name("server")];
    a.processes.push(worker);
    let plan = plan(vec![a, logging("b", &[])]);

    let report = up(&world, &plan);

    assert_eq!(
        world.host.launches(),
        ["a/server", "b/server", "a/worker"],
        "{report:?}"
    );
    assert_eq!(world.host.stops(), ["a/worker", "a/server"]);
    assert_eq!(outcome(&report, "b"), &AppOutcome::Started);
    assert!(runs(&world, "b"));
}

#[test]
fn a_cancel_while_two_apps_wait_stops_both_in_the_reverse_order_of_their_launches() {
    let world = World::new();
    let cancel = Cancel::new();
    world.host.cancels_at_launch("b/server", &cancel);
    let plan = plan(vec![
        logging("a", &[]),
        logging("b", &[]),
        logging("c", &[]),
    ]);

    let report = world
        .engine()
        .up(
            &plan,
            &Selection::All,
            &Env::default(),
            deadlines(),
            &cancel,
        )
        .unwrap();

    assert_eq!(world.host.stops(), ["b/server", "a/server"]);
    assert_eq!(outcome(&report, "a"), &AppOutcome::Stopped);
    assert_eq!(outcome(&report, "b"), &AppOutcome::Stopped);
    assert_eq!(outcome(&report, "c"), &AppOutcome::NotStarted);
    assert_eq!(world.host.running(), 0);
}

#[test]
fn the_report_keeps_the_order_of_the_plan_when_a_later_app_is_ready_first() {
    let world = World::new();
    ready_at_once(&world, "b");
    world.host.launch_writes("c/server", "a/server", "ready");
    let plan = plan(vec![
        logging("a", &[]),
        logging("b", &[]),
        host_app("c", None, &["b"]),
    ]);

    let report = up(&world, &plan);

    let order: Vec<&str> = report.apps.iter().map(|app| app.app.as_str()).collect();
    assert_eq!(order, ["a", "b", "c"]);
    assert!(
        report
            .apps
            .iter()
            .all(|app| app.outcome == AppOutcome::Started),
        "{report:?}"
    );
}

/// Returns a world in which `up` started `a`.
fn with_a_running() -> World {
    let world = World::new();
    ready_at_once(&world, "a");
    up(&world, &plan(vec![logging("a", &[])]));
    world
}

#[test]
fn a_replaced_app_that_still_waits_when_another_app_fails_keeps_running() {
    let world = with_a_running();
    world.host.ends("b/server");
    let plan = plan(vec![changed(logging("a", &[])), host_app("b", None, &[])]);

    let report = up(&world, &plan);

    assert_eq!(outcome(&report, "a"), &AppOutcome::Restarted);
    assert_eq!(
        notes(&report, "a"),
        [Note::plan_changed(&name("a"), name("server"))]
    );
    // The one stop of `a` is the replacement's.
    assert_eq!(world.host.stops(), ["a/server", "b/server"]);
    assert!(runs(&world, "a"));

    // The next `up` finishes the wait.
    ready_at_once(&world, "a");
    world.host.state.borrow_mut().ends.clear();
    let report = up(&world, &plan);
    assert_eq!(outcome(&report, "a"), &AppOutcome::AlreadyRunning);
    assert!(recorded_ready(&world.record().unwrap(), "a"));
}

/// Returns an environment source that fails for `app`.
fn failing_for(app: &str) -> Env {
    Env {
        failing: BTreeSet::from([app.to_owned()]),
        ..Env::default()
    }
}

#[test]
fn an_error_that_ends_up_stops_the_app_it_started_and_leaves_a_replaced_app_that_still_waits() {
    let world = with_a_running();
    let plan = plan(vec![
        changed(logging("a", &[])),
        logging("b", &[]),
        host_app("c", None, &[]),
    ]);

    let error = world
        .up(&plan, &Selection::All, &failing_for("c"))
        .unwrap_err();

    assert_eq!(error.code(), "phase::environment");
    assert_eq!(world.host.stops(), ["a/server", "b/server"]);
    assert!(runs(&world, "a"));
    assert!(!runs(&world, "b"));
}

#[test]
fn a_replaced_app_that_is_ready_after_a_later_launch_is_the_one_that_a_later_error_leaves() {
    let world = with_a_running();
    world.host.launch_writes("b/server", "a/server", "ready");
    let plan = plan(vec![
        changed(logging("a", &[])),
        logging("b", &[]),
        host_app("c", None, &["a"]),
    ]);

    world
        .up(&plan, &Selection::All, &failing_for("c"))
        .unwrap_err();

    assert_eq!(world.host.stops(), ["a/server", "b/server"]);
    assert!(runs(&world, "a"));
    assert!(!runs(&world, "b"));
}

#[test]
fn a_host_app_launches_before_a_container_app_that_could_start_too() {
    let world = World::new();
    let plan = plan(vec![container_app("db"), host_app("web", None, &[])]);
    super::events();

    up(&world, &plan);

    assert_eq!(
        super::events(),
        ["host start web/server", "container start db/server"]
    );
}

#[test]
fn a_container_start_that_outlasts_the_ready_timeout_of_a_waiting_app_does_not_fail_that_app() {
    let world = World::new();
    world.containers.start_takes.set(PATIENT * 10);
    // `a` can become ready only after the container has started.
    world.host.launch_writes("web/server", "a/server", "ready");
    let plan = plan(vec![
        logging("a", &[]),
        container_app("db"),
        host_app("web", None, &["db"]),
    ]);
    let late = soon() + PATIENT * 100;

    let report = world
        .engine()
        .up(
            &plan,
            &Selection::All,
            &Env::default(),
            UpDeadlines::new(late, late),
            &Cancel::new(),
        )
        .unwrap();

    for app in ["a", "db", "web"] {
        assert_eq!(outcome(&report, app), &AppOutcome::Started, "{report:?}");
    }
}

/// Returns the notice of a wait longer than `after`. It notes the wait as an
/// event and moves the clock on by `takes`.
fn noted(after: Duration, takes: Duration) -> Notices {
    Notices::new(WaitNotice::new(after, move |wait| {
        super::event(format!(
            "waits {}/{} {}",
            wait.app,
            wait.process,
            wait.limit.as_secs()
        ));
        skip(takes);
    }))
}

/// Runs `up` with `notices` and a deadline that no test reaches.
fn up_noted(world: &World, plan: &Plan, notices: &Notices) -> Report {
    let mut engine = world.engine();
    engine.settings.wait_notice = Some(notices);
    let late = soon() + PATIENT * 1000;
    super::events();
    engine
        .up(
            plan,
            &Selection::All,
            &Env::default(),
            UpDeadlines::new(late, late),
            &Cancel::new(),
        )
        .unwrap()
}

#[test]
fn up_tells_once_of_each_process_and_the_time_that_this_takes_fails_none_of_them() {
    let world = World::new();
    let mut seed = host_app("seed", None, &[]);
    seed.processes[0].kind = ProcessKind::oneshot(false);
    seed.processes[0].ready_timeout = PATIENT * 11;
    let mut a = logging("a", &[]);
    a.processes[0].ready_timeout = PATIENT * 10;
    // Each look moves the clock on, so the short limit of `last` ends the
    // test long before the limits of the others.
    let last = logging("last", &[]);
    world.host.state.borrow_mut().look_takes = PATIENT / 20;
    let plan = plan(vec![a, seed, last]);

    let report = up_noted(&world, &plan, &noted(PATIENT / 4, PATIENT * 100));

    assert_eq!(outcome(&report, "a"), &AppOutcome::Started, "{report:?}");
    assert_eq!(outcome(&report, "seed"), &AppOutcome::Started, "{report:?}");
    assert!(
        matches!(outcome(&report, "last"), AppOutcome::Failed { .. }),
        "{report:?}"
    );
    let mut told: Vec<String> = super::events()
        .into_iter()
        .filter(|event| event.starts_with("waits "))
        .collect();
    told.sort_unstable();
    assert_eq!(
        told,
        [
            "waits a/server 600",
            "waits last/server 60",
            "waits seed/server 660"
        ]
    );
}

#[test]
fn up_tells_nothing_of_a_process_that_its_first_look_finds_ready_or_ended() {
    let world = World::new();
    ready_at_once(&world, "a");
    world.host.ends("b/server");
    let plan = plan(vec![
        logging("a", &[]),
        host_app("unchecked", None, &["a"]),
        logging("b", &["unchecked"]),
    ]);

    let report = up_noted(&world, &plan, &noted(Duration::ZERO, Duration::ZERO));

    assert_eq!(outcome(&report, "a"), &AppOutcome::Started);
    assert_eq!(outcome(&report, "unchecked"), &AppOutcome::Started);
    assert!(
        matches!(outcome(&report, "b"), AppOutcome::Failed { .. }),
        "{report:?}"
    );
    let events = super::events();
    assert!(
        events.iter().all(|event| !event.starts_with("waits ")),
        "{events:?}"
    );
}
