use std::time::Duration;

use rustix::process::Signal;

use super::{Reach, Waits, sweep};
use crate::record::process::{Processes, Start, System};
use crate::record::run::{Ended, EntryState, Exit, HostProcess, ObjectKey, RunRecord, Started};
use crate::record::store::{Journal, RunStore};
use crate::record::testing::{
    FakeProcesses, Spawned, alive, app, empty_record, host_at, process, recorded, workspace,
};
use crate::record::{Handle, Role, SweepOutcome, Swept};

const WAITS: Waits = Waits {
    lock: Duration::from_millis(50),
    kill: Duration::from_secs(5),
};

fn server() -> ObjectKey {
    ObjectKey::Process(app("api"), process("server"))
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

/// Returns the real process table.
fn real() -> Reach<'static> {
    Reach {
        processes: &System,
        host: &System,
    }
}

/// Returns the fake process table `processes`.
fn fake(processes: &FakeProcesses) -> Reach<'_> {
    Reach {
        processes,
        host: processes,
    }
}

/// Waits that end quickly, for the fake process table.
const QUICK: Waits = Waits {
    lock: Duration::from_millis(50),
    kill: Duration::from_millis(20),
};

fn run(store: &RunStore, dry_run: bool) -> Swept {
    sweep(store, &workspace(), dry_run, real(), WAITS).unwrap()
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

    let swept = run(&store, false);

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

    let swept = run(&store, false);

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

    let swept = sweep(&store, &workspace(), false, real(), waits).unwrap();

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

    let swept = run(&store, false);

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

    let swept = run(&store, true);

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

    let swept = run(&store, true);

    assert_eq!(outcome_of(&swept, Role::Process), SweepOutcome::WouldStop);
}

#[test]
fn sweep_fails_as_busy_while_another_operation_holds_the_lock() {
    let state = tempfile::tempdir().unwrap();
    let store = RunStore::new(state.path());
    let mut sleeper = Spawned::sleeper();
    record_host(&store, sleeper.host());
    let _held = store.lock(&workspace(), WAITS.lock).unwrap();

    let error = sweep(&store, &workspace(), false, real(), WAITS).unwrap_err();

    assert_eq!(error.code(), "phase::lock::busy");
    assert!(sleeper.running());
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

    let swept = run(&store, false);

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

    let swept = run(&store, false);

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

    run(&store, true);

    let waited = rustix::process::waitpid(Some(pid), rustix::process::WaitOptions::NOHANG);
    assert!(matches!(waited, Ok(Some(_))), "{waited:?}");
}

#[test]
fn a_sweep_of_a_workspace_with_no_record_creates_no_lock_file() {
    let state = tempfile::tempdir().unwrap();
    let store = RunStore::new(state.path());

    let swept = run(&store, false);

    assert_eq!(swept, Swept::default());
    assert!(!state.path().join("runs/0b9f3c8e.lock").exists());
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
