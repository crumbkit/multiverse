use std::time::Duration;

use rustix::process::Signal;

use super::{Reach, Waits, sweep};
use crate::record::docker::{Docker, DockerKind};
use crate::record::process::{Processes, Start, System};
use crate::record::run::{
    Ended, EntryState, Exit, HostProcess, NetworkId, ObjectKey, PlanHash, RunRecord, Started,
    VolumeLifetime,
};
use crate::record::store::{Journal, RunStore};
use crate::record::testing::{
    FakeDocker, FakeProcesses, Spawned, Unreachable, alive, app, empty_record, host_at, process,
    recorded, workspace,
};
use crate::record::{ContainerId, DockerName, Handle, ObjectKind, Role, SweepOutcome, Swept};

mod creating;

const WAITS: Waits = Waits {
    lock: Duration::from_millis(50),
    kill: Duration::from_secs(5),
};

fn server() -> ObjectKey {
    ObjectKey::Process(app("api"), process("server"))
}

fn name(text: &str) -> DockerName {
    text.parse().unwrap()
}

fn container_id() -> String {
    "c0".repeat(32)
}

fn network_id() -> String {
    "4e".repeat(32)
}

/// Writes a record whose `api/server` process is `host`, and whose keeper
/// never started.
fn record_host(store: &RunStore, host: HostProcess) {
    let mut journal = Journal::open(store, &workspace(), WAITS.lock).unwrap();
    journal
        .plan(empty_record().host_process(&app("api"), &process("server")))
        .unwrap();
    journal.started(&server(), Started::Host(host)).unwrap();
}

/// Writes `planned`, and then marks each of `started` as started.
fn record(store: &RunStore, planned: RunRecord, started: Vec<(ObjectKey, Started)>) {
    let mut journal = Journal::open(store, &workspace(), WAITS.lock).unwrap();
    journal.plan(planned).unwrap();
    for (key, how) in started {
        journal.started(&key, how).unwrap();
    }
}

/// mxv's label prefix, which the tests' objects carry.
static MXV_LABELS: crate::engine::container::LabelPrefix =
    crate::engine::container::LabelPrefix::mxv();

/// Returns the real process table with `docker`.
fn real(docker: &dyn Docker) -> Reach<'_> {
    Reach {
        labels: &MXV_LABELS,
        docker,
        processes: &System,
        host: &System,
    }
}

/// Returns the fake process table `processes` with no Docker.
fn fake(processes: &FakeProcesses) -> Reach<'_> {
    Reach {
        labels: &MXV_LABELS,
        docker: &Unreachable,
        processes,
        host: processes,
    }
}

/// Waits that end quickly, for the fake process table.
const QUICK: Waits = Waits {
    lock: Duration::from_millis(50),
    kill: Duration::from_millis(20),
};

fn run(store: &RunStore, dry_run: bool, docker: &dyn Docker) -> Swept {
    sweep(store, &workspace(), dry_run, real(docker), WAITS).unwrap()
}

fn outcome_of(swept: &Swept, role: Role) -> SweepOutcome {
    swept
        .items
        .iter()
        .find(|item| item.role == role)
        .unwrap()
        .outcome
}

#[test]
fn sweep_stops_a_recorded_host_process_and_removes_the_record() {
    let state = tempfile::tempdir().unwrap();
    let store = RunStore::new(state.path());
    let mut sleeper = Spawned::sleeper();
    let host = sleeper.host();
    record_host(&store, host.clone());

    let swept = run(&store, false, &Unreachable);

    assert!(!System.group_exists(host.group));
    assert!(sleeper.ends_soon());
    assert_eq!(outcome_of(&swept, Role::Process), SweepOutcome::Stopped);
    assert_eq!(outcome_of(&swept, Role::Keeper), SweepOutcome::Gone);
    let item = swept
        .items
        .iter()
        .find(|item| item.role == Role::Process)
        .unwrap();
    assert_eq!(item.handle, Some(Handle::pid(host.pid, host.started_at_us)));
    assert_eq!(store.read(&workspace()).unwrap(), None);
}

#[test]
fn sweep_leaves_a_process_whose_start_time_differs_and_reports_the_pid_as_reused() {
    let state = tempfile::tempdir().unwrap();
    let store = RunStore::new(state.path());
    let mut sleeper = Spawned::sleeper();
    let real = sleeper.host();
    let fake = HostProcess {
        started_at_us: real.started_at_us - 1,
        ..real
    };
    record_host(&store, fake);

    let swept = run(&store, false, &Unreachable);

    assert!(sleeper.running());
    assert_eq!(outcome_of(&swept, Role::Process), SweepOutcome::PidReused);
    assert_eq!(store.read(&workspace()).unwrap(), None);
}

#[test]
fn sweep_kills_a_process_that_ignores_term_once_the_kill_wait_passes() {
    let state = tempfile::tempdir().unwrap();
    let store = RunStore::new(state.path());
    let mut stubborn = Spawned::shell("trap '' TERM; echo ready; while :; do sleep 1; done");
    record_host(&store, stubborn.host());
    let waits = Waits {
        kill: Duration::from_millis(200),
        ..WAITS
    };

    let swept = sweep(&store, &workspace(), false, real(&Unreachable), waits).unwrap();

    assert!(stubborn.ends_soon());
    assert_eq!(outcome_of(&swept, Role::Process), SweepOutcome::Stopped);
}

#[test]
fn sweep_reports_a_process_that_has_already_ended_as_gone() {
    let state = tempfile::tempdir().unwrap();
    let store = RunStore::new(state.path());
    let ended = {
        let sleeper = Spawned::sleeper();
        sleeper.host()
    };
    record_host(&store, ended);

    let swept = run(&store, false, &Unreachable);

    assert_eq!(outcome_of(&swept, Role::Process), SweepOutcome::Gone);
    assert_eq!(store.read(&workspace()).unwrap(), None);
}

#[test]
fn a_dry_run_reports_what_sweep_would_stop_and_changes_nothing() {
    let state = tempfile::tempdir().unwrap();
    let store = RunStore::new(state.path());
    let mut sleeper = Spawned::sleeper();
    record_host(&store, sleeper.host());
    let before = store.read(&workspace()).unwrap();

    let swept = run(&store, true, &Unreachable);

    assert!(sleeper.running());
    assert_eq!(outcome_of(&swept, Role::Process), SweepOutcome::WouldStop);
    assert_eq!(store.read(&workspace()).unwrap(), before);
}

#[test]
fn a_dry_run_works_while_another_operation_holds_the_lock() {
    let state = tempfile::tempdir().unwrap();
    let store = RunStore::new(state.path());
    let sleeper = Spawned::sleeper();
    record_host(&store, sleeper.host());
    let _held = store.lock(&workspace(), WAITS.lock).unwrap();

    let swept = run(&store, true, &Unreachable);

    assert_eq!(outcome_of(&swept, Role::Process), SweepOutcome::WouldStop);
}

#[test]
fn sweep_fails_as_busy_while_another_operation_holds_the_lock() {
    let state = tempfile::tempdir().unwrap();
    let store = RunStore::new(state.path());
    let mut sleeper = Spawned::sleeper();
    record_host(&store, sleeper.host());
    let _held = store.lock(&workspace(), WAITS.lock).unwrap();

    let error = sweep(&store, &workspace(), false, real(&Unreachable), WAITS).unwrap_err();

    assert_eq!(error.code(), "phase::lock::busy");
    assert!(sleeper.running());
}

fn docker_run() -> RunRecord {
    empty_record()
        .container(
            &app("db"),
            &process("server"),
            name("mxv-0b9f3c8e-db-server-1"),
        )
        .network(name("mxv-0b9f3c8e"))
        .volume(name("mxv-0b9f3c8e-cache"), VolumeLifetime::Run)
        .volume(name("mxv-0b9f3c8e-data"), VolumeLifetime::Workspace)
}

fn started_docker_objects() -> Vec<(ObjectKey, Started)> {
    vec![
        (
            ObjectKey::Container(app("db"), process("server")),
            Started::Container(
                ContainerId::try_from(container_id()).unwrap(),
                PlanHash::new([3; 32]),
            ),
        ),
        (
            ObjectKey::Network(name("mxv-0b9f3c8e")),
            Started::Network(NetworkId::try_from(network_id()).unwrap()),
        ),
        (
            ObjectKey::Volume(name("mxv-0b9f3c8e-cache")),
            Started::Volume(None),
        ),
        (
            ObjectKey::Volume(name("mxv-0b9f3c8e-data")),
            Started::Volume(None),
        ),
    ]
}

fn running_docker() -> FakeDocker {
    FakeDocker::default()
        .with(
            DockerKind::Container,
            "mxv-0b9f3c8e-db-server-1",
            &container_id(),
        )
        .with(DockerKind::Network, "mxv-0b9f3c8e", &network_id())
        .with(
            DockerKind::Volume,
            "mxv-0b9f3c8e-cache",
            "mxv-0b9f3c8e-cache",
        )
        .with(DockerKind::Volume, "mxv-0b9f3c8e-data", "mxv-0b9f3c8e-data")
}

#[test]
fn sweep_removes_the_recorded_container_network_and_run_volume_and_keeps_the_data_volume() {
    let state = tempfile::tempdir().unwrap();
    let store = RunStore::new(state.path());
    record(&store, docker_run(), started_docker_objects());
    let docker = running_docker();

    let swept = run(&store, false, &docker);

    assert_eq!(
        *docker.removed.borrow(),
        vec![
            container_id(),
            network_id(),
            "mxv-0b9f3c8e-cache".to_owned()
        ]
    );
    let left: Vec<String> = docker
        .objects
        .borrow()
        .iter()
        .map(|object| object.name.clone())
        .collect();
    assert_eq!(left, vec!["mxv-0b9f3c8e-data".to_owned()]);
    assert_eq!(swept.items[0].outcome, SweepOutcome::Stopped);
    let objects: Vec<(ObjectKind, SweepOutcome)> = swept
        .objects
        .iter()
        .map(|object| (object.kind, object.outcome))
        .collect();
    assert_eq!(
        objects,
        vec![
            (ObjectKind::Network, SweepOutcome::Stopped),
            (ObjectKind::Volume, SweepOutcome::Stopped),
            (ObjectKind::Volume, SweepOutcome::Kept),
        ]
    );
    assert_eq!(store.read(&workspace()).unwrap(), None);
}

#[test]
fn sweep_finds_a_container_that_started_before_its_id_was_recorded_by_its_name() {
    let state = tempfile::tempdir().unwrap();
    let store = RunStore::new(state.path());
    let planned = empty_record().container(
        &app("db"),
        &process("server"),
        name("mxv-0b9f3c8e-db-server-1"),
    );
    record(&store, planned, Vec::new());
    let docker = FakeDocker::default().with(
        DockerKind::Container,
        "mxv-0b9f3c8e-db-server-1",
        &container_id(),
    );

    let swept = run(&store, false, &docker);

    assert_eq!(swept.items[0].outcome, SweepOutcome::Stopped);
    let id = ContainerId::try_from(container_id()).unwrap();
    assert_eq!(swept.items[0].handle, Some(Handle::container(id)));
    assert!(docker.objects.borrow().is_empty());
}

#[test]
fn sweep_removes_a_container_whose_printed_id_is_no_container_id_and_reports_no_handle() {
    let state = tempfile::tempdir().unwrap();
    let store = RunStore::new(state.path());
    let planned = empty_record().container(
        &app("db"),
        &process("server"),
        name("mxv-0b9f3c8e-db-server-1"),
    );
    record(&store, planned, Vec::new());
    let docker = FakeDocker::default().with(
        DockerKind::Container,
        "mxv-0b9f3c8e-db-server-1",
        "sha256:c0ffee",
    );

    let swept = run(&store, false, &docker);

    assert_eq!(*docker.removed.borrow(), ["sha256:c0ffee"]);
    assert_eq!(swept.items[0].outcome, SweepOutcome::Stopped);
    assert_eq!(swept.items[0].handle, None);
    assert_eq!(store.read(&workspace()).unwrap(), None);
}

#[test]
fn sweep_fails_when_docker_does_not_answer_and_keeps_the_record() {
    let state = tempfile::tempdir().unwrap();
    let store = RunStore::new(state.path());
    record(&store, docker_run(), started_docker_objects());
    let docker = FakeDocker {
        down: true,
        ..running_docker()
    };

    let error = sweep(&store, &workspace(), false, real(&docker), WAITS).unwrap_err();

    assert_eq!(error.code(), "phase::docker::unavailable");
    let kept = store.read(&workspace()).unwrap().unwrap();
    assert_eq!(kept.containers[0].state, EntryState::Running);
    assert!(sweep(&store, &workspace(), true, real(&docker), WAITS).is_err());
}

#[test]
fn a_container_that_docker_fails_to_remove_is_unstoppable_and_stays_recorded() {
    let state = tempfile::tempdir().unwrap();
    let store = RunStore::new(state.path());
    let planned = empty_record().container(
        &app("db"),
        &process("server"),
        name("mxv-0b9f3c8e-db-server-1"),
    );
    record(&store, planned, Vec::new());
    let docker = FakeDocker {
        stubborn: true,
        ..FakeDocker::default().with(
            DockerKind::Container,
            "mxv-0b9f3c8e-db-server-1",
            &container_id(),
        )
    };

    let swept = run(&store, false, &docker);

    assert_eq!(swept.items[0].outcome, SweepOutcome::Unstoppable);
    let kept = store.read(&workspace()).unwrap().unwrap();
    assert_eq!(kept.containers[0].state, EntryState::Stopping);
}

#[test]
fn a_dry_run_reports_the_docker_objects_it_would_remove_and_removes_none() {
    let state = tempfile::tempdir().unwrap();
    let store = RunStore::new(state.path());
    record(&store, docker_run(), started_docker_objects());
    let docker = running_docker();

    let swept = run(&store, true, &docker);

    assert!(docker.removed.borrow().is_empty());
    assert_eq!(swept.items[0].outcome, SweepOutcome::WouldStop);
    assert!(store.read(&workspace()).unwrap().is_some());
}

/// Writes a record whose `api/server` keeper is `keeper` and whose process
/// is `server`.
fn record_both(store: &RunStore, keeper: HostProcess, server_host: HostProcess) {
    let keeper_key = ObjectKey::Keeper(app("api"), process("server"));
    record(
        store,
        empty_record().host_process(&app("api"), &process("server")),
        vec![
            (keeper_key, Started::Host(keeper)),
            (server(), Started::Host(server_host)),
        ],
    );
}

#[test]
fn sweep_stops_keepers_before_their_processes() {
    let state = tempfile::tempdir().unwrap();
    let store = RunStore::new(state.path());
    record_both(&store, host_at(100, 1), host_at(200, 2));
    let processes = FakeProcesses::default()
        .with(200, Start::At(2), Some(Signal::TERM))
        .with(100, Start::At(1), Some(Signal::TERM));

    let swept = sweep(&store, &workspace(), false, fake(&processes), QUICK).unwrap();

    assert_eq!(
        *processes.signals.borrow(),
        vec![(100, Signal::TERM), (200, Signal::TERM)]
    );
    assert_eq!(outcome_of(&swept, Role::Keeper), SweepOutcome::Stopped);
    assert_eq!(outcome_of(&swept, Role::Process), SweepOutcome::Stopped);
}

#[test]
fn a_keeper_that_is_phases_own_lets_sweep_stop_its_apps_group_after_the_leader_has_gone() {
    let state = tempfile::tempdir().unwrap();
    let store = RunStore::new(state.path());
    record_both(&store, host_at(100, 1), host_at(200, 2));
    let processes = FakeProcesses::default()
        .with(100, Start::At(1), Some(Signal::TERM))
        .with_leaderless(200, Some(Signal::TERM));

    let swept = sweep(&store, &workspace(), false, fake(&processes), QUICK).unwrap();

    assert_eq!(
        *processes.signals.borrow(),
        vec![(100, Signal::TERM), (200, Signal::TERM)]
    );
    assert_eq!(outcome_of(&swept, Role::Keeper), SweepOutcome::Stopped);
    assert_eq!(outcome_of(&swept, Role::Process), SweepOutcome::Stopped);
}

#[test]
fn a_group_whose_leader_has_gone_without_a_keeper_is_unknown_and_never_signalled() {
    let state = tempfile::tempdir().unwrap();
    let store = RunStore::new(state.path());
    record_host(&store, host_at(200, 2));
    let processes = FakeProcesses::default().with_leaderless(200, Some(Signal::TERM));

    let swept = sweep(&store, &workspace(), false, fake(&processes), QUICK).unwrap();

    assert_eq!(outcome_of(&swept, Role::Process), SweepOutcome::Unknown);
    assert!(processes.signals.borrow().is_empty());
    assert_eq!(
        store.read(&workspace()).unwrap().unwrap().state(&server()),
        Some(EntryState::Running)
    );
}

#[test]
fn a_kill_wait_too_long_for_an_instant_does_not_panic() {
    let state = tempfile::tempdir().unwrap();
    let store = RunStore::new(state.path());
    record_host(&store, host_at(200, 2));
    let processes = FakeProcesses::default().with(200, Start::At(2), Some(Signal::TERM));
    let endless = Waits {
        kill: Duration::MAX,
        ..QUICK
    };

    let swept = sweep(&store, &workspace(), false, fake(&processes), endless).unwrap();

    assert_eq!(outcome_of(&swept, Role::Process), SweepOutcome::Stopped);
}

#[test]
fn a_process_that_survives_kill_is_unstoppable_and_stays_recorded_as_stopping() {
    let state = tempfile::tempdir().unwrap();
    let store = RunStore::new(state.path());
    record_host(&store, host_at(200, 2));
    let processes = FakeProcesses::default().with(200, Start::At(2), None);

    let swept = sweep(&store, &workspace(), false, fake(&processes), QUICK).unwrap();

    assert_eq!(outcome_of(&swept, Role::Process), SweepOutcome::Unstoppable);
    assert_eq!(
        *processes.signals.borrow(),
        vec![(200, Signal::TERM), (200, Signal::KILL)]
    );
    let kept = store.read(&workspace()).unwrap().unwrap();
    assert_eq!(kept.state(&server()), Some(EntryState::Stopping));
}

#[test]
fn a_process_whose_start_time_phase_may_not_read_is_unknown_and_left_alone() {
    let state = tempfile::tempdir().unwrap();
    let store = RunStore::new(state.path());
    record_host(&store, host_at(200, 2));
    let processes = FakeProcesses::default().with(200, Start::Unreadable, Some(Signal::TERM));

    let swept = sweep(&store, &workspace(), false, fake(&processes), QUICK).unwrap();

    assert_eq!(outcome_of(&swept, Role::Process), SweepOutcome::Unknown);
    assert!(processes.signals.borrow().is_empty());
    let kept = store.read(&workspace()).unwrap().unwrap();
    assert_eq!(kept.state(&server()), Some(EntryState::Running));
}

#[test]
fn a_process_recorded_in_an_earlier_boot_is_gone_even_when_its_pid_and_start_match() {
    let state = tempfile::tempdir().unwrap();
    let store = RunStore::new(state.path());
    let earlier = HostProcess {
        boot_id: Some("earlier-boot".to_owned()),
        ..host_at(200, 2)
    };
    record_host(&store, earlier);
    let processes = FakeProcesses {
        boot_id: Some("this-boot".to_owned()),
        ..FakeProcesses::default().with(200, Start::At(2), Some(Signal::TERM))
    };

    let swept = sweep(&store, &workspace(), false, fake(&processes), QUICK).unwrap();

    assert_eq!(outcome_of(&swept, Role::Process), SweepOutcome::Gone);
    assert!(processes.signals.borrow().is_empty());
    assert_eq!(store.read(&workspace()).unwrap(), None);
}

#[test]
fn a_process_recorded_without_a_boot_id_on_a_system_that_has_one_is_unknown() {
    let state = tempfile::tempdir().unwrap();
    let store = RunStore::new(state.path());
    record_host(&store, host_at(200, 2));
    let processes = FakeProcesses {
        boot_id: Some("this-boot".to_owned()),
        ..FakeProcesses::default().with(200, Start::At(2), Some(Signal::TERM))
    };

    let swept = sweep(&store, &workspace(), false, fake(&processes), QUICK).unwrap();

    assert_eq!(outcome_of(&swept, Role::Process), SweepOutcome::Unknown);
    assert!(processes.signals.borrow().is_empty());
    assert_eq!(
        store.read(&workspace()).unwrap().unwrap().state(&server()),
        Some(EntryState::Running)
    );
}

// Nothing proves that the members left in a group whose leader has ended
// are the ones phase started, because the group may have emptied and its
// id passed to another program's group, so sweep signals none of them.
#[test]
fn sweep_leaves_the_members_of_a_group_whose_leader_has_already_ended_as_unknown() {
    let state = tempfile::tempdir().unwrap();
    let store = RunStore::new(state.path());
    let mut leader = Spawned::shell_lines("sleep 30 & echo $!; echo ready", 2);
    let orphan: u32 = leader.lines[0].parse().unwrap();
    let ended = HostProcess {
        boot_id: System.boot_id().unwrap(),
        ..host_at(leader.pid(), 0)
    };
    leader.wait_for_exit();
    assert!(alive(orphan));
    record_host(&store, ended);

    let swept = run(&store, false, &Unreachable);

    assert_eq!(outcome_of(&swept, Role::Process), SweepOutcome::Unknown);
    assert!(alive(orphan));
    assert_eq!(
        store.read(&workspace()).unwrap().unwrap().state(&server()),
        Some(EntryState::Running)
    );
    drop(leader);
}

#[test]
fn sweep_signals_only_the_process_when_it_does_not_lead_its_group() {
    let state = tempfile::tempdir().unwrap();
    let store = RunStore::new(state.path());
    let mut leader = Spawned::shell_lines(
        "sleep 30 & echo $!; echo ready; while :; do sleep 1; done",
        2,
    );
    let member: u32 = leader.lines[0].parse().unwrap();
    record_host(&store, recorded(member, leader.pid()));

    let swept = run(&store, false, &Unreachable);

    assert_eq!(outcome_of(&swept, Role::Process), SweepOutcome::Stopped);
    assert!(!alive(member));
    assert!(leader.running());
}

#[test]
fn a_dry_run_does_not_reap_an_ended_child() {
    let state = tempfile::tempdir().unwrap();
    let store = RunStore::new(state.path());
    let sleeper = Spawned::sleeper();
    record_host(&store, sleeper.host());
    let pid = rustix::process::Pid::from_raw(i32::try_from(sleeper.pid()).unwrap()).unwrap();
    System.signal(&sleeper.host(), Signal::KILL).unwrap();
    // `NOWAIT` waits for the child to end and leaves it unreaped.
    rustix::process::waitid(
        rustix::process::WaitId::Pid(pid),
        rustix::process::WaitIdOptions::EXITED | rustix::process::WaitIdOptions::NOWAIT,
    )
    .unwrap();

    run(&store, true, &Unreachable);

    let waited = rustix::process::waitpid(Some(pid), rustix::process::WaitOptions::NOHANG);
    assert!(matches!(waited, Ok(Some(_))), "{waited:?}");
}

#[test]
fn a_sweep_of_a_workspace_with_no_record_creates_no_lock_file() {
    let state = tempfile::tempdir().unwrap();
    let store = RunStore::new(state.path());

    let swept = run(&store, false, &Unreachable);

    assert_eq!(swept, Swept::default());
    assert!(!state.path().join("runs/0b9f3c8e.lock").exists());
}

#[test]
fn a_container_found_by_its_name_must_carry_this_workspaces_label() {
    let state = tempfile::tempdir().unwrap();
    let store = RunStore::new(state.path());
    let planned = empty_record().container(
        &app("db"),
        &process("server"),
        name("mxv-0b9f3c8e-db-server-1"),
    );
    record(&store, planned, Vec::new());
    let docker = FakeDocker::default().labelled(
        DockerKind::Container,
        "mxv-0b9f3c8e-db-server-1",
        &container_id(),
        Some("someone-else"),
    );

    let swept = run(&store, false, &docker);

    assert_eq!(swept.items[0].outcome, SweepOutcome::Gone);
    assert!(docker.removed.borrow().is_empty());
    assert_eq!(docker.objects.borrow().len(), 1);
}

#[test]
fn sweep_leaves_a_container_whose_run_record_label_names_another_state_directory_and_reports_it_gone()
 {
    let state = tempfile::tempdir().unwrap();
    let store = RunStore::new(state.path());
    let planned = empty_record().container(
        &app("db"),
        &process("server"),
        name("mxv-0b9f3c8e-db-server-1"),
    );
    record(&store, planned, Vec::new());
    let docker = FakeDocker::default()
        .with(
            DockerKind::Container,
            "mxv-0b9f3c8e-db-server-1",
            &container_id(),
        )
        .run_record(&container_id(), "/elsewhere/runs/0b9f3c8e.json");

    let swept = run(&store, false, &docker);

    assert_eq!(swept.items[0].outcome, SweepOutcome::Gone);
    assert!(docker.removed.borrow().is_empty());
    assert_eq!(docker.objects.borrow().len(), 1);
    assert_eq!(store.read(&workspace()).unwrap(), None);
}

#[test]
fn sweep_removes_a_container_whose_run_record_label_names_this_state_directory() {
    let state = tempfile::tempdir().unwrap();
    let store = RunStore::new(state.path());
    let planned = empty_record().container(
        &app("db"),
        &process("server"),
        name("mxv-0b9f3c8e-db-server-1"),
    );
    record(&store, planned, Vec::new());
    let own = store.path(&workspace()).to_string_lossy().into_owned();
    let docker = FakeDocker::default()
        .with(
            DockerKind::Container,
            "mxv-0b9f3c8e-db-server-1",
            &container_id(),
        )
        .run_record(&container_id(), &own);

    let swept = run(&store, false, &docker);

    assert_eq!(swept.items[0].outcome, SweepOutcome::Stopped);
    assert!(docker.objects.borrow().is_empty());
}

#[test]
fn a_removal_that_docker_refuses_fails_with_its_own_code_and_keeps_the_record() {
    let state = tempfile::tempdir().unwrap();
    let store = RunStore::new(state.path());
    record(&store, docker_run(), started_docker_objects());
    let docker = FakeDocker {
        refuses: true,
        ..running_docker()
    };

    let error = sweep(&store, &workspace(), false, real(&docker), WAITS).unwrap_err();

    assert_eq!(error.code(), "phase::docker::refused");
    assert!(error.to_string().contains("refused"), "{error}");
    let unavailable = FakeDocker {
        down: true,
        ..running_docker()
    };
    let down = sweep(&store, &workspace(), false, real(&unavailable), WAITS).unwrap_err();
    assert_eq!(down.code(), "phase::docker::unavailable");
    assert!(down.to_string().contains("did not answer"), "{down}");
    assert!(store.read(&workspace()).unwrap().is_some());
}

#[test]
fn sweep_leaves_a_process_recorded_in_group_1_as_unknown_and_signals_nothing() {
    let state = tempfile::tempdir().unwrap();
    let store = RunStore::new(state.path());
    let processes = FakeProcesses::default().with(4242, Start::At(1), Some(Signal::TERM));
    record_host(
        &store,
        HostProcess {
            group: 1,
            ..host_at(4242, 1)
        },
    );

    let swept = sweep(&store, &workspace(), false, fake(&processes), QUICK).unwrap();

    assert_eq!(outcome_of(&swept, Role::Process), SweepOutcome::Unknown);
    assert!(processes.signals.borrow().is_empty());
    assert!(store.read(&workspace()).unwrap().is_some());
}

#[test]
fn sweep_records_a_running_process_it_finds_gone_as_ended_without_a_known_exit() {
    let state = tempfile::tempdir().unwrap();
    let store = RunStore::new(state.path());
    let web = ObjectKey::Process(app("web"), process("server"));
    record(
        &store,
        empty_record()
            .host_process(&app("api"), &process("server"))
            .host_process(&app("web"), &process("server")),
        vec![
            (server(), Started::Host(host_at(200, 2))),
            (web, Started::Host(host_at(300, 3))),
        ],
    );
    {
        let mut journal = Journal::open(&store, &workspace(), WAITS.lock).unwrap();
        journal
            .stopped_after(&server(), Ended::by_itself(Some(Exit::Code(1))))
            .unwrap();
        journal.restarted(&server(), host_at(200, 2), 1, 0).unwrap();
    }
    // The process of web is one phase may not read, so the record stays.
    let processes = FakeProcesses::default().with(300, Start::Unreadable, None);

    sweep(&store, &workspace(), false, fake(&processes), QUICK).unwrap();

    let kept = store.read(&workspace()).unwrap().unwrap();
    assert_eq!(kept.state(&server()), Some(EntryState::Stopped));
    assert_eq!(kept.processes[0].ended, Some(Ended::by_itself(None)));
}

#[test]
fn sweep_removes_the_volume_owner_helpers_that_an_interrupted_up_left_behind() {
    let state = tempfile::tempdir().unwrap();
    let store = RunStore::new(state.path());
    record(&store, docker_run(), started_docker_objects());
    let docker = running_docker();

    run(&store, false, &docker);

    assert_eq!(
        *docker.helpers_removed.borrow(),
        vec![(
            workspace().as_str().to_owned(),
            store.path(&workspace()).to_string_lossy().into_owned()
        )]
    );
}

#[test]
fn a_dry_run_and_a_record_without_docker_objects_leave_volume_owner_helpers_alone() {
    let state = tempfile::tempdir().unwrap();
    let store = RunStore::new(state.path());
    record(&store, docker_run(), started_docker_objects());
    let docker = running_docker();

    run(&store, true, &docker);

    assert!(docker.helpers_removed.borrow().is_empty());

    let state = tempfile::tempdir().unwrap();
    let store = RunStore::new(state.path());
    record(
        &store,
        empty_record().host_process(&app("api"), &process("server")),
        Vec::new(),
    );
    let docker = FakeDocker {
        down: true,
        ..FakeDocker::default()
    };

    sweep(&store, &workspace(), false, real(&docker), WAITS).unwrap();

    assert!(docker.helpers_removed.borrow().is_empty());
}

/// Writes a record whose `db/server` container started and then stopped,
/// and whose only volume is the workspace volume `data`, which stopped too
/// when `volume_stopped` says so.
fn record_stopped_container(store: &RunStore, volume_stopped: bool) {
    let container = ObjectKey::Container(app("db"), process("server"));
    let volume = ObjectKey::Volume(name("mxv-0b9f3c8e-data"));
    let mut journal = Journal::open(store, &workspace(), WAITS.lock).unwrap();
    journal
        .plan(
            empty_record()
                .container(
                    &app("db"),
                    &process("server"),
                    name("mxv-0b9f3c8e-db-server-1"),
                )
                .volume(name("mxv-0b9f3c8e-data"), VolumeLifetime::Workspace),
        )
        .unwrap();
    journal
        .started(
            &container,
            Started::Container(
                ContainerId::try_from(container_id()).unwrap(),
                PlanHash::new([3; 32]),
            ),
        )
        .unwrap();
    journal.started(&volume, Started::Volume(None)).unwrap();
    journal.stopped(&container).unwrap();
    if volume_stopped {
        journal.stopped(&volume).unwrap();
    }
}

#[test]
fn a_record_with_stopped_containers_and_a_workspace_volume_sweeps_while_docker_is_down() {
    let state = tempfile::tempdir().unwrap();
    let store = RunStore::new(state.path());
    record_stopped_container(&store, false);
    let docker = FakeDocker {
        down: true,
        ..FakeDocker::default()
    };

    let swept = sweep(&store, &workspace(), false, real(&docker), WAITS).unwrap();

    assert_eq!(outcome_of(&swept, Role::Process), SweepOutcome::Gone);
    assert_eq!(swept.objects.len(), 1, "{swept:?}");
    assert_eq!(swept.objects[0].outcome, SweepOutcome::Kept);
}

#[test]
fn a_record_whose_containers_and_volumes_have_all_stopped_does_not_look_for_helpers() {
    let state = tempfile::tempdir().unwrap();
    let store = RunStore::new(state.path());
    record_stopped_container(&store, true);
    let docker = FakeDocker::default();

    sweep(&store, &workspace(), false, real(&docker), WAITS).unwrap();

    assert!(docker.helpers_removed.borrow().is_empty());
}
