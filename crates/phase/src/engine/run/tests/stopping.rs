//! The stops of apps that do not depend on each other, which overlap, with
//! the fake host and container runners of the run tests.
//!
//! The stop of one app ends only once the stop of another has begun, so each
//! test fixes the order of events and depends on no timing.

use super::{Env, World, container_app, deadlines, host_app, name, notes, outcome, plan, state_of};
use crate::cancel::Cancel;
use crate::error::PhaseError;
use crate::plan::{AppPlan, Plan, ProcessPlan};
use crate::record::run::{AppEntry, EntryState, ObjectKey, RunRecord};
use crate::record::store::WRITES;
use crate::report::{AppOutcome, Note, Report};
use crate::select::{Selection, Target};

/// Returns a world in which `up` started every app of `plan`.
fn running(plan: &Plan) -> World {
    let world = World::new();
    world.up(plan, &Selection::All, &Env::default()).unwrap();
    super::events();
    world
}

/// Has the stop of each `app/process` end only once the stop of the other
/// one has begun.
fn overlap(world: &World, one: &str, other: &str) {
    let mut state = world.host.state.borrow_mut();
    state
        .stop_held_until
        .insert(one.to_owned(), other.to_owned());
    state
        .stop_held_until
        .insert(other.to_owned(), one.to_owned());
}

/// Returns the states that `record` holds for the keeper and the process of
/// `app`.
fn pair(record: &RunRecord, app: &str) -> [Option<EntryState>; 2] {
    [
        record.state(&ObjectKey::Keeper(name(app), name("server"))),
        record.state(&ObjectKey::Process(name(app), name("server"))),
    ]
}

/// Returns the record as it was when the stop at position `at` began.
fn record_at_stop(world: &World, at: usize) -> RunRecord {
    world.host.state.borrow().records_at_stop[at]
        .clone()
        .unwrap()
}

fn order(report: &Report) -> Vec<&str> {
    report.apps.iter().map(|app| app.app.as_str()).collect()
}

#[test]
fn independent_apps_stop_at_the_same_time_and_the_report_keeps_its_order() {
    let world = running(&plan(vec![
        host_app("a", None, &[]),
        host_app("b", None, &[]),
    ]));
    overlap(&world, "a/server", "b/server");

    let report = world.down(&Selection::All);

    assert_eq!(order(&report), ["b", "a"]);
    assert_eq!(outcome(&report, "a"), &AppOutcome::Stopped);
    assert_eq!(outcome(&report, "b"), &AppOutcome::Stopped);
    assert_eq!(world.host.running(), 0);
    assert_eq!(world.record(), None);
}

#[test]
fn an_app_is_asked_to_stop_only_after_every_app_that_depends_on_it_has_stopped() {
    let world = running(&plan(vec![
        host_app("db", None, &[]),
        host_app("api", None, &["db"]),
        host_app("web", None, &["db"]),
        host_app("other", None, &[]),
    ]));
    // `web` ends in a later round than `api`, and `other` outlasts both.
    overlap(&world, "api/server", "web/server");
    world
        .host
        .state
        .borrow_mut()
        .stop_held_until
        .insert("other/server".to_owned(), "db/server".to_owned());

    world.down(&Selection::All);

    let events = super::events();
    let at = |event: &str| events.iter().position(|found| found == event).unwrap();
    let db = at("host stop db/server");
    assert!(at("host stopped api/server") < db, "{events:?}");
    assert!(at("host stopped web/server") < db, "{events:?}");
    assert!(db < at("host stopped other/server"), "{events:?}");
    let record = record_at_stop(&world, 3);
    assert_eq!(pair(&record, "web"), [Some(EntryState::Stopped); 2]);
    assert_eq!(pair(&record, "other"), [Some(EntryState::Stopping); 2]);
}

#[test]
fn an_app_stops_before_one_that_it_needs_only_through_an_app_that_down_leaves() {
    let world = running(&plan(vec![
        host_app("db", None, &[]),
        host_app("api", None, &["db"]),
        host_app("web", None, &["api"]),
    ]));

    world.down(&Selection::only(vec![
        name::<Target>("db"),
        name::<Target>("web"),
    ]));

    assert_eq!(
        super::events(),
        [
            "host stop web/server",
            "host stopped web/server",
            "host stop db/server",
            "host stopped db/server"
        ]
    );
}

#[test]
fn the_processes_of_one_app_stop_one_after_another_in_the_reverse_of_their_starts() {
    let mut app = host_app("a", None, &[]);
    app.processes
        .push(ProcessPlan::new(name("worker"), vec!["./work".into()]));
    let world = running(&plan(vec![app]));

    world.down(&Selection::All);

    assert_eq!(
        super::events(),
        [
            "host stop a/worker",
            "host stopped a/worker",
            "host stop a/server",
            "host stopped a/server"
        ]
    );
}

#[test]
fn a_down_that_dies_after_the_first_of_several_signals_leaves_every_entry_stopping() {
    let world = running(&plan(vec![
        host_app("a", None, &[]),
        host_app("b", None, &[]),
    ]));

    world.down(&Selection::All);

    // This is what a crash between the two signals leaves on disk.
    let left = record_at_stop(&world, 0);
    for app in ["a", "b"] {
        assert_eq!(pair(&left, app), [Some(EntryState::Stopping); 2], "{app}");
    }
}

#[test]
fn a_down_after_one_that_died_between_two_signals_stops_what_is_left() {
    let world = running(&plan(vec![
        host_app("a", None, &[]),
        host_app("b", None, &[]),
    ]));
    let (keeper, app) = world.host.state.borrow().pids["b/server"];
    world
        .host
        .state
        .borrow_mut()
        .alive
        .retain(|pid| *pid != keeper && *pid != app);
    world.edit(|record| {
        for entry in record.keepers.iter_mut().chain(&mut record.processes) {
            entry.state = EntryState::Stopping;
        }
    });

    let report = world.down(&Selection::All);

    assert_eq!(outcome(&report, "a"), &AppOutcome::Stopped);
    assert_eq!(outcome(&report, "b"), &AppOutcome::Stopped);
    assert_eq!(world.host.running(), 0);
    assert_eq!(world.record(), None);
}

#[test]
fn a_down_writes_the_record_once_before_the_signals_and_once_after_the_stops() {
    let apps = ["a", "b", "c", "d"].map(|app| host_app(app, None, &[]));
    let world = running(&plan(apps.to_vec()));
    let before = WRITES.get();

    world.down(&Selection::All);

    assert_eq!(WRITES.get() - before, 2);
}

#[test]
fn a_process_that_survives_kill_and_one_that_is_not_ours_keep_no_other_app_running() {
    let world = running(&plan(vec![
        host_app("db", None, &[]),
        host_app("stuck", None, &["db"]),
        host_app("strange", None, &["db"]),
        host_app("web", None, &[]),
    ]));
    {
        let mut state = world.host.state.borrow_mut();
        state.unstoppable.insert("stuck/server".to_owned());
        state.not_ours.insert("strange/server".to_owned());
    }

    let report = world.down(&Selection::All);

    assert_eq!(outcome(&report, "stuck"), &AppOutcome::Left);
    assert!(matches!(
        notes(&report, "stuck"),
        [Note::Unstoppable { .. }]
    ));
    assert_eq!(outcome(&report, "strange"), &AppOutcome::Left);
    assert_eq!(notes(&report, "strange"), [Note::not_ours(name("server"))]);
    assert_eq!(outcome(&report, "db"), &AppOutcome::Stopped);
    assert_eq!(outcome(&report, "web"), &AppOutcome::Stopped);
    let record = world.record().unwrap();
    assert_eq!(state_of(&record, "stuck"), Some(EntryState::Stopping));
    assert_eq!(state_of(&record, "db"), Some(EntryState::Stopped));
}

#[test]
fn a_failed_signal_lets_the_stops_in_progress_end_and_begins_no_other() {
    let world = running(&plan(vec![
        host_app("db", None, &[]),
        host_app("a", None, &["db"]),
        host_app("b", None, &["db"]),
    ]));
    world
        .host
        .state
        .borrow_mut()
        .unsignallable
        .insert("b/server".to_owned());

    let error = world
        .engine()
        .down(&super::workspace(), &Selection::All, super::soon())
        .unwrap_err();

    assert!(error.to_string().contains("b/server"), "{error}");
    assert_eq!(world.host.stops(), ["b/server", "a/server"]);
    let record = world.record().unwrap();
    assert_eq!(pair(&record, "a"), [Some(EntryState::Stopped); 2]);
    assert_eq!(pair(&record, "b"), [Some(EntryState::Stopping); 2]);
    assert_eq!(pair(&record, "db"), [Some(EntryState::Running); 2]);
}

#[test]
fn a_cycle_in_the_record_keeps_no_app_from_stopping() {
    let world = running(&plan(vec![
        host_app("a", None, &[]),
        host_app("b", None, &["a"]),
    ]));
    world.edit(|record| {
        for entry in &mut record.apps {
            if entry.name == name("a") {
                entry.depends = vec![name("b")];
            }
        }
    });

    let report = world.down(&Selection::All);

    assert_eq!(world.host.stops().len(), 2);
    assert_eq!(outcome(&report, "a"), &AppOutcome::Stopped);
    assert_eq!(outcome(&report, "b"), &AppOutcome::Stopped);
    assert_eq!(world.record(), None);
}

#[test]
fn an_app_whose_dependencies_the_record_lacks_stops_alone() {
    let world = running(&plan(vec![
        host_app("a", None, &[]),
        host_app("b", None, &[]),
    ]));
    world.edit(|record| {
        record
            .apps
            .retain(|entry: &AppEntry| entry.name != name("b"));
    });

    world.down(&Selection::All);

    assert_eq!(
        super::events(),
        [
            "host stop b/server",
            "host stopped b/server",
            "host stop a/server",
            "host stopped a/server"
        ]
    );
}

#[test]
fn a_host_app_is_asked_to_stop_before_docker_blocks_on_an_independent_container() {
    let world = running(&plan(vec![host_app("web", None, &[]), container_app("db")]));

    let report = world.down(&Selection::All);

    assert_eq!(
        super::events(),
        [
            "host stop web/server",
            "host stopped web/server",
            "container stop db/server"
        ]
    );
    assert_eq!(order(&report), ["db", "web"]);
    assert_eq!(world.record(), None);
}

#[test]
fn a_cancelled_up_stops_independent_apps_at_the_same_time() {
    let world = World::new();
    let cancel = Cancel::new();
    world.host.cancels_at_launch("b/server", &cancel);
    overlap(&world, "a/server", "b/server");
    let plan = plan(vec![host_app("a", None, &[]), host_app("b", None, &[])]);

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
    assert_eq!(world.host.running(), 0);
}

/// Returns `app` with another command, so an `up` restarts it.
fn changed(mut app: AppPlan) -> AppPlan {
    app.processes[0].run = vec!["./serve".into(), "--changed".into()];
    app
}

/// Brings `after` up over a running `before`, in which `x` cannot start.
fn failing_up(before: Vec<AppPlan>, after: Vec<AppPlan>) -> World {
    let world = running(&plan(before));
    world
        .host
        .state
        .borrow_mut()
        .unstartable
        .insert("x/server".to_owned());
    let report = world
        .up(&plan(after), &Selection::All, &Env::default())
        .unwrap();
    assert!(
        matches!(outcome(&report, "x"), AppOutcome::Errored { .. }),
        "{report:?}"
    );
    super::events();
    world
}

/// Returns the apps that the record says `app` depends on.
pub(super) fn recorded_depends(world: &World, app: &str) -> Vec<String> {
    let record = world.record().unwrap();
    let entry = record.apps.iter().find(|entry| entry.name == name(app));
    entry
        .unwrap()
        .depends
        .iter()
        .map(ToString::to_string)
        .collect()
}

/// Checks that a `down` of everything stops `web` before it asks `db`.
fn assert_web_stops_before_db(world: &World) {
    world.down(&Selection::All);
    let events = super::events();
    let at = |event: &str| events.iter().position(|found| found == event).unwrap();
    assert!(
        at("host stopped web/server") < at("host stop db/server"),
        "{events:?}"
    );
    assert_eq!(world.record(), None);
}

#[test]
fn an_app_stops_before_one_it_still_uses_after_an_up_that_never_reached_the_app_between_them() {
    let world = failing_up(
        vec![
            host_app("db", None, &[]),
            changed(host_app("web", None, &["db"])),
        ],
        vec![
            host_app("db", None, &[]),
            host_app("x", None, &[]),
            host_app("api", None, &["db"]),
            host_app("web", None, &["api"]),
        ],
    );
    assert!(
        world
            .record()
            .unwrap()
            .apps
            .iter()
            .all(|entry| entry.name != name("api"))
    );

    assert_web_stops_before_db(&world);
}

#[test]
fn an_app_stops_before_one_it_still_uses_after_an_up_that_failed_to_replace_that_dependency() {
    let world = failing_up(
        vec![
            host_app("db", None, &[]),
            changed(host_app("web", None, &["db"])),
        ],
        vec![
            host_app("db", None, &[]),
            host_app("x", None, &[]),
            host_app("web", None, &["x"]),
        ],
    );
    assert_eq!(recorded_depends(&world, "web"), ["db", "x"]);

    assert_web_stops_before_db(&world);
}

#[test]
fn an_app_that_depends_on_one_the_record_does_not_list_stops_alone() {
    let world = running(&plan(vec![
        host_app("other", None, &[]),
        host_app("api", None, &[]),
        host_app("web", None, &["api"]),
    ]));
    world.edit(|record| {
        for entry in &mut record.apps {
            if entry.name == name("api") {
                entry.depends = vec![name("gone")];
            }
        }
    });

    world.down(&Selection::All);

    assert_eq!(
        super::events(),
        [
            "host stop web/server",
            "host stopped web/server",
            "host stop api/server",
            "host stopped api/server",
            "host stop other/server",
            "host stopped other/server"
        ]
    );
}

#[test]
fn an_up_that_reaches_an_app_records_only_the_dependencies_of_the_new_plan() {
    let before = vec![
        host_app("db", None, &[]),
        host_app("x", None, &[]),
        host_app("web", None, &["db"]),
    ];
    let web = host_app("web", None, &["x"]);
    for web in [web.clone(), changed(web)] {
        let world = running(&plan(before.clone()));
        let after = plan(vec![
            host_app("db", None, &[]),
            host_app("x", None, &[]),
            web,
        ]);

        world.up(&after, &Selection::All, &Env::default()).unwrap();

        assert_eq!(recorded_depends(&world, "web"), ["x"]);
    }
}

#[test]
fn an_up_after_a_down_records_only_the_dependencies_of_the_new_plan() {
    let world = running(&plan(vec![
        host_app("db", None, &[]),
        host_app("web", None, &["db"]),
    ]));
    world.down(&Selection::only(vec![name::<Target>("web")]));
    world
        .host
        .state
        .borrow_mut()
        .unstartable
        .insert("x/server".to_owned());

    world
        .up(
            &plan(vec![
                host_app("db", None, &[]),
                host_app("x", None, &[]),
                host_app("web", None, &["x"]),
            ]),
            &Selection::All,
            &Env::default(),
        )
        .unwrap();

    assert_eq!(recorded_depends(&world, "web"), ["x"]);
}

#[test]
fn an_app_keeps_its_old_dependencies_while_a_process_that_up_did_not_choose_still_runs() {
    let two = |depends: &[&str]| {
        let mut app = host_app("web", None, depends);
        app.processes
            .push(ProcessPlan::new(name("worker"), vec!["./work".into()]));
        app
    };
    let apps = |web| {
        plan(vec![
            host_app("db", None, &[]),
            host_app("x", None, &[]),
            web,
        ])
    };
    let world = running(&apps(two(&["db"])));

    world
        .up(
            &apps(two(&["x"])),
            &Selection::only(vec![name::<Target>("web/server")]),
            &Env::default(),
        )
        .unwrap();
    assert_eq!(recorded_depends(&world, "web"), ["db", "x"]);

    world
        .up(&apps(two(&["x"])), &Selection::All, &Env::default())
        .unwrap();
    assert_eq!(recorded_depends(&world, "web"), ["x"]);
}

#[test]
fn a_down_that_cannot_write_the_record_asks_only_the_first_apps_and_the_next_one_cleans_up() {
    let world = running(&plan(vec![
        host_app("db", None, &[]),
        host_app("a", None, &["db"]),
        host_app("b", None, &["db"]),
    ]));
    super::set_mode(&world.state.path().join("runs"), 0o500);

    let error = world
        .engine()
        .down(&super::workspace(), &Selection::All, super::soon())
        .unwrap_err();

    world.restore_runs_directory();
    assert!(
        matches!(error, PhaseError::StateUnwritable { .. }),
        "{error:?}"
    );
    assert_eq!(world.host.stops(), ["b/server", "a/server"]);
    let record = world.record().unwrap();
    for app in ["a", "b", "db"] {
        assert_eq!(pair(&record, app), [Some(EntryState::Running); 2], "{app}");
    }

    let report = world.down(&Selection::All);

    for app in ["a", "b", "db"] {
        assert_eq!(outcome(&report, app), &AppOutcome::Stopped, "{app}");
    }
    assert_eq!(world.host.running(), 0);
    assert_eq!(world.record(), None);
}
