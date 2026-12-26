//! Tests of the sweep of a container that Docker may still be creating for
//! an interrupted `up`.

#![expect(
    clippy::disallowed_methods,
    reason = "the tests set the time at which the run record was last written"
)]

use std::time::{Duration, SystemTime};

use super::{WAITS, container_id, name, run};
use crate::record::SweepOutcome;
use crate::record::docker::DockerKind;
use crate::record::open::CREATION_WAIT;
use crate::record::run::{EntryState, PlanHash, RunRecord, VolumeLifetime};
use crate::record::store::RunStore;
use crate::record::testing::{FakeDocker, app, empty_record, process, workspace};

/// Writes a record whose container `db/server` phase asked Docker for and
/// has no id of, in `state`, with a network and a volume of the run.
fn asked(store: &RunStore, state: EntryState) -> RunRecord {
    let mut record = empty_record()
        .container(&app("db"), &process("server"), name("mxv-db-server"))
        .network(name("mxv-net"))
        .volume(name("mxv-cache"), VolumeLifetime::Run);
    let entry = &mut record.containers[0];
    entry.state = state;
    entry.plan_hash = Some(PlanHash::new([7; 32]));
    let lock = store.lock(&workspace(), WAITS.lock).unwrap();
    store.write(&record, &lock).unwrap();
    record
}

/// Sets the time at which the run record was last written to `age` ago.
fn written_ago(store: &RunStore, age: Duration) {
    let file = std::fs::OpenOptions::new()
        .write(true)
        .open(store.path(&workspace()))
        .unwrap();
    file.set_modified(SystemTime::now() - age).unwrap();
}

/// A Docker that holds the network and the volume of [`asked`].
fn docker() -> FakeDocker {
    FakeDocker::default()
        .with(DockerKind::Network, "mxv-net", &"4e".repeat(32))
        .with(DockerKind::Volume, "mxv-cache", "mxv-cache")
}

#[test]
fn a_sweep_keeps_a_container_that_docker_may_still_be_creating() {
    let state = tempfile::tempdir().unwrap();
    let store = RunStore::new(state.path());
    asked(&store, EntryState::Planned);

    let docker = docker();
    let swept = run(&store, false, &docker);

    assert_eq!(swept.items[0].outcome, SweepOutcome::Creating);
    let record = store.read(&workspace()).unwrap().unwrap();
    assert_eq!(record.containers[0].state, EntryState::Stopping);
    // The container may use the network and the volume once it exists.
    assert!(docker.removed.borrow().is_empty());
    assert!(
        swept
            .objects
            .iter()
            .all(|object| object.outcome == SweepOutcome::Kept)
    );
}

#[test]
fn a_dry_run_reports_a_container_that_docker_may_be_creating_and_writes_nothing() {
    let state = tempfile::tempdir().unwrap();
    let store = RunStore::new(state.path());
    let record = asked(&store, EntryState::Planned);

    let swept = run(&store, true, &docker());

    assert_eq!(swept.items[0].outcome, SweepOutcome::Creating);
    assert_eq!(store.read(&workspace()).unwrap(), Some(record));
}

#[test]
fn a_sweep_after_the_creation_wait_counts_the_container_as_gone() {
    let state = tempfile::tempdir().unwrap();
    let store = RunStore::new(state.path());
    asked(&store, EntryState::Stopping);
    written_ago(&store, CREATION_WAIT - Duration::from_secs(5));
    let swept = run(&store, false, &docker());
    assert_eq!(swept.items[0].outcome, SweepOutcome::Creating);

    written_ago(&store, CREATION_WAIT + Duration::from_secs(5));
    let swept = run(&store, false, &docker());

    assert_eq!(swept.items[0].outcome, SweepOutcome::Gone);
    assert_eq!(store.read(&workspace()).unwrap(), None);
}

#[test]
fn a_sweep_removes_the_container_once_docker_has_created_it() {
    let state = tempfile::tempdir().unwrap();
    let store = RunStore::new(state.path());
    asked(&store, EntryState::Stopping);

    let docker = docker().with(DockerKind::Container, "mxv-db-server", &container_id());
    let swept = run(&store, false, &docker);

    assert_eq!(swept.items[0].outcome, SweepOutcome::Stopped);
    assert_eq!(store.read(&workspace()).unwrap(), None);
}

#[test]
fn a_sweep_forgets_the_container_when_another_programs_container_has_its_name() {
    let state = tempfile::tempdir().unwrap();
    let store = RunStore::new(state.path());
    asked(&store, EntryState::Planned);

    let docker = docker().labelled(
        DockerKind::Container,
        "mxv-db-server",
        &container_id(),
        None,
    );
    let swept = run(&store, false, &docker);

    assert_eq!(swept.items[0].outcome, SweepOutcome::Gone);
    assert!(!docker.removed.borrow().contains(&container_id()));
}

#[test]
fn a_record_written_in_the_future_is_written_once_more_so_the_wait_starts_now() {
    let state = tempfile::tempdir().unwrap();
    let store = RunStore::new(state.path());
    asked(&store, EntryState::Stopping);
    let later = SystemTime::now() + Duration::from_secs(3_600);
    let path = store.path(&workspace());
    let file = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
    file.set_modified(later).unwrap();
    let written = || std::fs::metadata(&path).unwrap().modified().unwrap();

    let swept = run(&store, false, &docker());
    assert_eq!(swept.items[0].outcome, SweepOutcome::Creating);
    let first = written();
    assert!(first <= SystemTime::now());

    run(&store, false, &docker());
    assert_eq!(written(), first);
}
