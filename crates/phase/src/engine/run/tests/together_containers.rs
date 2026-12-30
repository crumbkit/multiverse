//! `up` of container apps that do not depend on each other, which it
//! launches one after another and then waits for together, with the fake
//! runners of the run tests.
//!
//! A fake container waits until a fake runner has noted a certain event,
//! such as the launch of another app, so each test fixes the order of
//! events and depends on no timing.

use std::time::Duration;

use super::stopping::recorded_depends;
use super::{
    Env, World, container_app, deadlines, events, fake_plan_hash, host_app, name, outcome, plan,
    soon,
};
use crate::cancel::Cancel;
use crate::phase::UpDeadlines;
use crate::plan::probe::{Probe, ProbeCheck};
use crate::plan::{AppPlan, Plan};
use crate::record::run::{ContainerEntry, EntryState};
use crate::report::{AppOutcome, Report, StartProblem};
use crate::select::Selection;

/// An event that no fake runner notes.
const NEVER: &str = "never";

/// Returns a container app that depends on `depends`.
fn container(app: &str, depends: &[&str]) -> AppPlan {
    let mut plan = container_app(app);
    plan.depends = depends.iter().map(|depend| name(depend)).collect();
    plan
}

impl World {
    /// Keeps the container of `app` waiting until a fake runner has noted
    /// `event`.
    fn container_waits(&self, app: &str, event: &str) {
        self.containers
            .waits_for
            .borrow_mut()
            .insert(app.to_owned(), event.to_owned());
    }

    /// Returns the container entry of `app`.
    fn container_of(&self, app: &str) -> ContainerEntry {
        self.record()
            .unwrap()
            .containers
            .iter()
            .find(|entry| entry.app.as_str() == app)
            .unwrap()
            .clone()
    }

    /// Asserts that at the first stop the record named the container of
    /// each of `apps` by its id, with no plan hash and no readiness.
    fn assert_unready_at_stop(&self, apps: &[&str]) {
        let entries = self.containers.entries_at_stop.borrow();
        let entries = entries.as_ref().unwrap();
        for app in apps {
            let entry = entries
                .iter()
                .find(|entry| entry.app.as_str() == *app)
                .unwrap();
            assert!(entry.id.is_some(), "{entry:?}");
            assert_eq!(entry.plan_hash, None, "{entry:?}");
            assert_eq!(entry.ready, None, "{entry:?}");
        }
    }

    /// Returns the apps whose containers the runner stopped, in order.
    fn stopped_containers(&self) -> Vec<String> {
        self.containers.stopped.borrow().clone()
    }
}

fn up(world: &World, plan: &Plan) -> Report {
    world.up(plan, &Selection::All, &Env::default()).unwrap()
}

/// Runs `up` of `plan` with the flag `cancel`.
fn up_with(world: &World, plan: &Plan, cancel: &Cancel) -> Report {
    world
        .engine()
        .up(plan, &Selection::All, &Env::default(), deadlines(), cancel)
        .unwrap()
}

#[test]
fn containers_that_each_need_the_other_launched_become_ready_together() {
    let world = World::new();
    world.container_waits("db", "container start cache/server");
    world.container_waits("cache", "container start db/server");

    let report = up(
        &world,
        &plan(vec![container("db", &[]), container("cache", &[])]),
    );

    for app in ["db", "cache"] {
        assert_eq!(outcome(&report, app), &AppOutcome::Started, "{report:?}");
        let entry = world.container_of(app);
        assert_eq!(entry.plan_hash, Some(fake_plan_hash()));
        assert!(entry.ready.is_some());
    }
}

#[test]
fn an_app_starts_once_its_container_is_ready_while_another_container_still_waits() {
    let world = World::new();
    // `slow` is ready only after `web`, which needs `db` alone.
    world.container_waits("slow", "host start web/server");
    world.container_waits("db", "container start db/server");

    let report = up(
        &world,
        &plan(vec![
            container("slow", &[]),
            container("db", &[]),
            host_app("web", None, &["db"]),
        ]),
    );

    for app in ["slow", "db", "web"] {
        assert_eq!(outcome(&report, app), &AppOutcome::Started, "{report:?}");
    }
    assert_eq!(
        events(),
        [
            "container start slow/server",
            "container start db/server",
            "host start web/server"
        ]
    );
}

#[test]
fn a_container_that_depends_on_another_launches_only_once_that_one_is_ready() {
    let world = World::new();
    world.container_waits("db", "container start cache/server");

    up(
        &world,
        &plan(vec![
            container("db", &[]),
            container("api", &["db"]),
            container("cache", &[]),
        ]),
    );

    assert_eq!(
        events(),
        [
            "container start db/server",
            "container start cache/server",
            "container start api/server"
        ]
    );
}

#[test]
fn a_cancel_while_two_containers_wait_stops_both_in_the_reverse_order_of_their_launches() {
    let world = World::new();
    let cancel = Cancel::new();
    for app in ["a", "b"] {
        world.container_waits(app, NEVER);
    }
    *world.containers.cancels_at_start.borrow_mut() = Some(("b".to_owned(), cancel.clone()));

    let report = up_with(
        &world,
        &plan(vec![
            container("a", &[]),
            container("b", &[]),
            container("c", &[]),
        ]),
        &cancel,
    );

    assert_eq!(world.stopped_containers(), ["b", "a"]);
    // When mxv ends during the first stop, the record names both containers
    // for `down`, and the next `up` accepts neither as ready.
    world.assert_unready_at_stop(&["a", "b"]);
    assert_eq!(outcome(&report, "a"), &AppOutcome::Stopped);
    assert_eq!(outcome(&report, "b"), &AppOutcome::Stopped);
    assert_eq!(outcome(&report, "c"), &AppOutcome::NotStarted);
    assert_eq!(world.record(), None);
}

// `web` was launched first, so it would stop last if the stops came one after
// another. Docker blocks the thread, so `web` is asked to stop before it.
#[test]
fn a_cancel_while_containers_and_a_host_app_wait_asks_the_host_app_to_stop_first() {
    let world = World::new();
    let cancel = Cancel::new();
    let mut web = host_app("web", None, &[]);
    web.processes[0].ready = Some(Probe::new(ProbeCheck::log("^never$".to_owned())));
    for app in ["a", "b"] {
        world.container_waits(app, NEVER);
    }
    *world.containers.cancels_at_start.borrow_mut() = Some(("b".to_owned(), cancel.clone()));

    let report = up_with(
        &world,
        &plan(vec![container("a", &[]), container("b", &[]), web]),
        &cancel,
    );

    assert_eq!(
        events(),
        [
            "host start web/server",
            "container start a/server",
            "container start b/server",
            "host stop web/server",
            "host stopped web/server",
            "container stop b/server",
            "container stop a/server"
        ]
    );
    world.assert_unready_at_stop(&["a", "b"]);
    for app in ["a", "b", "web"] {
        assert_eq!(outcome(&report, app), &AppOutcome::Stopped, "{report:?}");
    }
    assert_eq!(world.record(), None);
}

/// Runs the container app `web`, which uses `db`, and then an `up` of
/// `after` in which the container of `bad` exits.
fn up_with_a_failure(after: Vec<AppPlan>) -> World {
    let world = World::new();
    let db = || host_app("db", None, &[]);
    up(&world, &plan(vec![db(), container("web", &["db"])]));
    world.container_waits("web", NEVER);
    world.container_waits("bad", "container start bad/server");
    world
        .containers
        .exits_after_wait
        .borrow_mut()
        .insert("bad".to_owned(), 3);
    let mut apps = vec![db()];
    apps.extend(after);

    let report = up(&world, &plan(apps));

    assert!(
        matches!(outcome(&report, "bad"), AppOutcome::Failed { .. }),
        "{report:?}"
    );
    events();
    world
}

#[test]
fn a_replaced_container_that_still_waits_records_only_its_new_dependencies() {
    let world = up_with_a_failure(vec![container("web", &[]), container("bad", &[])]);

    assert_eq!(recorded_depends(&world, "web"), Vec::<String>::new());
}

#[test]
fn a_container_that_up_did_not_reach_keeps_its_old_dependencies_and_stops_before_them() {
    let world = up_with_a_failure(vec![container("bad", &[]), container("web", &["bad"])]);

    assert_eq!(recorded_depends(&world, "web"), ["db", "bad"]);
    world.down(&Selection::All);
    let events = events();
    let at = |event: &str| events.iter().position(|found| found == event).unwrap();
    assert!(
        at("container stop web/server") < at("host stop db/server"),
        "{events:?}"
    );
}

#[test]
fn a_cancel_during_the_launch_of_a_container_records_it_as_not_ready_and_stops_it() {
    let world = World::new();
    let cancel = Cancel::new();
    // The runner's start of `a` ends in the turn that launched it.
    *world.containers.cancels_at_start.borrow_mut() = Some(("a".to_owned(), cancel.clone()));

    let report = up_with(
        &world,
        &plan(vec![container("a", &[]), container("b", &[])]),
        &cancel,
    );

    assert_eq!(world.stopped_containers(), ["a"]);
    world.assert_unready_at_stop(&["a"]);
    assert_eq!(outcome(&report, "a"), &AppOutcome::Stopped);
    assert_eq!(outcome(&report, "b"), &AppOutcome::NotStarted);
    assert_eq!(world.record(), None);
}

#[test]
fn a_container_that_exits_while_another_waits_fails_with_its_code_and_stops_alone() {
    let world = World::new();
    world.container_waits("a", NEVER);
    world.container_waits("b", "container start b/server");
    world
        .containers
        .exits_after_wait
        .borrow_mut()
        .insert("b".to_owned(), 3);

    let report = up(
        &world,
        &plan(vec![
            container("a", &[]),
            container("b", &[]),
            container("c", &[]),
        ]),
    );

    assert_eq!(
        outcome(&report, "b"),
        &AppOutcome::failed(name("server"), StartProblem::exited(Some(3), None))
    );
    assert_eq!(world.stopped_containers(), ["b"]);
    // The host program stops the apps that the report names as started.
    assert_eq!(outcome(&report, "a"), &AppOutcome::Started);
    assert_eq!(outcome(&report, "c"), &AppOutcome::NotStarted);
    // `down` finds the waiting container by its id.
    let waiting = world.container_of("a");
    assert_eq!(waiting.state, EntryState::Running);
    assert!(waiting.id.is_some());
    world.down(&Selection::All);
    assert_eq!(world.record(), None);
}

#[test]
fn the_next_up_replaces_each_container_whose_wait_no_operation_saw_end() {
    let world = World::new();
    for app in ["a", "b"] {
        world.container_waits(app, NEVER);
        world
            .containers
            .running
            .borrow_mut()
            .insert(format!("{app}/server"));
    }
    world.host.ends("web/server");
    let web = |depends: &[&str]| host_app("web", None, depends);
    world.container_waits("c", "container start c/server");
    let plan = plan(vec![
        container("a", &[]),
        container("b", &[]),
        container("c", &[]),
        web(&["c"]),
    ]);

    // The failure of `web` ends the `up` while `a` and `b` wait.
    up(&world, &plan);
    for app in ["a", "b"] {
        let entry = world.container_of(app);
        assert!(entry.id.is_some());
        assert_eq!(entry.plan_hash, None, "{app} was not seen ready");
        assert_eq!(entry.ready, None);
    }

    world.host.state.borrow_mut().ends.clear();
    world.containers.waits_for.borrow_mut().clear();
    let report = up(&world, &plan);

    assert_eq!(outcome(&report, "a"), &AppOutcome::Restarted, "{report:?}");
    assert_eq!(outcome(&report, "b"), &AppOutcome::Restarted, "{report:?}");
}

#[test]
fn an_error_that_ends_up_stops_a_waiting_container_and_leaves_one_that_replaced_another() {
    let world = World::new();
    up(&world, &plan(vec![container("a", &[])]));
    // The runner does not report `a` as running as planned, so `up`
    // replaces it.
    for app in ["a", "b"] {
        world.container_waits(app, NEVER);
    }
    world.container_waits("db", "container start db/server");
    let failing = Env {
        failing: ["c".to_owned()].into(),
        ..Env::default()
    };

    let error = world
        .up(
            &plan(vec![
                container("a", &[]),
                container("b", &[]),
                container("db", &[]),
                host_app("c", None, &["db"]),
            ]),
            &Selection::All,
            &failing,
        )
        .unwrap_err();

    assert_eq!(error.code(), "phase::environment");
    assert_eq!(world.stopped_containers(), ["db", "b"]);
    assert_eq!(world.container_of("a").state, EntryState::Running);
}

#[test]
fn the_launch_of_a_container_does_not_count_towards_the_wait_of_another() {
    let launch = Duration::from_secs(600);
    let world = World::new();
    world.containers.start_takes.set(launch);
    world.container_waits("a", "container start b/server");
    let late = soon() + launch * 10;

    world
        .engine()
        .up(
            &plan(vec![container("a", &[]), container("b", &[])]),
            &Selection::All,
            &Env::default(),
            UpDeadlines::new(late, late),
            &Cancel::new(),
        )
        .unwrap();

    let put_off = world.containers.put_off.borrow()["a"];
    assert!(put_off >= launch, "{put_off:?}");
    assert!(put_off < launch * 2, "{put_off:?}");
}
