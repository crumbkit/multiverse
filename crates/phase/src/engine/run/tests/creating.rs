//! Tests of the containers that Docker may still be creating for an `up`
//! that ended before Docker answered.

#![expect(
    clippy::disallowed_methods,
    reason = "the tests set the time at which the run record was last written"
)]

use std::time::{Duration, SystemTime};

use super::{
    AppOutcome, ContainerEntry, EntryState, Env, PlanHash, Selection, World, container_app,
    fake_plan_hash, host_app, name, outcome, plan, two_container_app, workspace,
};
use crate::plan::AppPlan;
use crate::record::open::CREATION_WAIT;
use crate::record::store::RunStore;

/// The code of a stop that found a container open.
const CREATING: &str = "phase::stop::creating";

impl World {
    /// Runs an `up` of `apps` whose containers Docker made none of, and
    /// says so when it `answered`.
    fn up_without_containers(&self, apps: Vec<AppPlan>, answered: bool) {
        *self.containers.start_unmade.borrow_mut() = Some(answered);
        self.up(&plan(apps), &Selection::All, &Env::default())
            .unwrap();
        *self.containers.start_unmade.borrow_mut() = None;
    }

    /// Returns the container entry of `process` of `db`.
    fn container(&self, process: &str) -> ContainerEntry {
        self.record()
            .unwrap()
            .containers
            .iter()
            .find(|entry| entry.process.as_str() == process)
            .unwrap()
            .clone()
    }

    /// Sets the time at which the run record was last written to `age` ago.
    fn written_ago(&self, age: Duration) {
        let path = RunStore::new(self.state.path()).path(&workspace());
        let file = std::fs::OpenOptions::new().write(true).open(path).unwrap();
        file.set_modified(SystemTime::now() - age).unwrap();
    }
}

/// Returns the code of `outcome` when it is an error.
fn code(outcome: &AppOutcome) -> Option<&str> {
    if let AppOutcome::Errored { code, .. } = outcome {
        Some(code)
    } else {
        None
    }
}

#[test]
fn an_up_that_ends_before_docker_answers_leaves_an_entry_that_down_keeps_until_the_wait_is_over() {
    let world = World::new();
    world.up_without_containers(vec![container_app("db")], false);
    assert_eq!(world.container("server").state, EntryState::Planned);
    assert_eq!(world.container("server").plan_hash, Some(fake_plan_hash()));

    let report = world.down(&Selection::All);
    assert_eq!(code(outcome(&report, "db")), Some(CREATING));
    assert_eq!(world.container("server").state, EntryState::Stopping);

    world.written_ago(CREATION_WAIT + Duration::from_secs(5));
    let report = world.down(&Selection::All);
    assert_eq!(outcome(&report, "db"), &AppOutcome::Stopped);
    assert_eq!(world.record(), None);
}

#[test]
fn an_up_that_docker_answered_without_a_container_leaves_nothing_open() {
    let world = World::new();
    world.up_without_containers(vec![container_app("db")], true);
    assert_eq!(world.container("server").plan_hash, None);

    let report = world.down(&Selection::All);
    assert_eq!(outcome(&report, "db"), &AppOutcome::Stopped);
}

#[test]
fn an_answer_to_a_later_up_does_not_settle_the_container_of_an_earlier_one() {
    let world = World::new();
    world.up_without_containers(vec![container_app("db")], false);
    world.up_without_containers(vec![container_app("db")], true);

    let report = world.down(&Selection::All);
    assert_eq!(code(outcome(&report, "db")), Some(CREATING));
}

#[test]
fn an_up_that_is_killed_before_it_asks_docker_again_keeps_an_open_entry_open() {
    let world = World::new();
    world.up_without_containers(vec![container_app("db")], false);
    let store = RunStore::new(world.state.path());
    let mut journal =
        crate::record::store::Journal::open(&store, &workspace(), Duration::from_secs(1)).unwrap();

    assert!(
        journal
            .container_launching(&name("db"), &name("server"))
            .unwrap()
    );
    drop(journal);

    let report = world.down(&Selection::All);
    assert_eq!(code(outcome(&report, "db")), Some(CREATING));
}

#[test]
fn an_up_that_does_not_reach_an_app_keeps_its_open_entry() {
    let world = World::new();
    world.up_without_containers(vec![container_app("db")], false);
    let mut env = Env::default();
    env.failing.insert("api".to_owned());
    let mut db = container_app("db");
    db.depends.push(name("api"));

    // The failure of `api` ends the `up` before it reaches `db`.
    let _ = world.up(
        &plan(vec![host_app("api", None, &[]), db]),
        &Selection::All,
        &env,
    );

    assert_eq!(world.container("server").plan_hash, Some(fake_plan_hash()));
}

#[test]
fn an_open_entry_never_counts_as_running_and_the_next_up_starts_the_container() {
    let world = World::new();
    world.up_without_containers(vec![container_app("db")], false);
    world
        .containers
        .running
        .borrow_mut()
        .insert("db/server".to_owned());

    let report = world
        .up(
            &plan(vec![container_app("db")]),
            &Selection::All,
            &Env::default(),
        )
        .unwrap();

    assert_eq!(outcome(&report, "db"), &AppOutcome::Started);
    assert!(world.container("server").id.is_some());
}

#[test]
fn down_reports_the_container_docker_may_be_creating_and_still_stops_the_other() {
    let world = World::new();
    world
        .up(
            &plan(vec![two_container_app("db")]),
            &Selection::All,
            &Env::default(),
        )
        .unwrap();
    world.edit(|record| {
        for entry in &mut record.containers {
            if entry.process.as_str() == "worker" {
                entry.id = None;
                entry.state = EntryState::Planned;
                entry.plan_hash = Some(PlanHash::new([7; 32]));
            }
        }
    });

    let report = world.down(&Selection::All);

    assert_eq!(code(outcome(&report, "db")), Some(CREATING));
    assert_eq!(world.container("worker").state, EntryState::Stopping);
    assert_eq!(world.container("server").state, EntryState::Stopped);
}

#[test]
fn a_failure_of_docker_is_reported_before_a_container_that_docker_may_be_creating() {
    let mut world = World::new();
    world.up_without_containers(vec![two_container_app("db")], false);
    world.containers.stop_failing = Some("server");

    let report = world.down(&Selection::All);

    assert_eq!(code(outcome(&report, "db")), Some("phase::docker::refused"));
}

#[test]
fn a_down_that_first_stops_a_host_process_closes_an_entry_whose_wait_was_over_when_it_began() {
    let world = World::new();
    let api = host_app("api", None, &["db"]);
    world
        .up(
            &plan(vec![container_app("db"), api]),
            &Selection::All,
            &Env::default(),
        )
        .unwrap();
    world.edit(|record| {
        let entry = &mut record.containers[0];
        entry.id = None;
        entry.state = EntryState::Stopping;
    });
    world.written_ago(CREATION_WAIT + Duration::from_secs(5));

    let report = world.down(&Selection::All);

    assert_eq!(outcome(&report, "api"), &AppOutcome::Stopped);
    assert_eq!(outcome(&report, "db"), &AppOutcome::Stopped);
    assert_eq!(world.record(), None);
}
