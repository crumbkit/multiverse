//! `up` of a host process that runs while its part of the plan has
//! changed, with the fake host and container runners of the run tests.

#![expect(clippy::disallowed_methods, reason = "the tests read the real clock")]

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::process::Command;
use std::time::{Instant, SystemTime};

use super::{Env, World, container_app, deadlines, host_app, name, notes, outcome, plan, soon};
use crate::cancel::Cancel;
use crate::engine::run::{Pending, PendingWhy};
use crate::env::digest::KEY_FILE;
use crate::env::{AppliedEnvironment, EnvironmentError, EnvironmentSource};
use crate::name::{AppName, ProcessName};
use crate::plan::{AppPlan, Permissions, Plan};
use crate::record::run::Exit;
use crate::report::{AppOutcome, Note, Report};
use crate::select::Selection;

/// Returns the pid of the app process that the fake host last launched for
/// `app/process`.
fn pid(world: &World, target: &str) -> u32 {
    world.host.state.borrow().pids[target].1
}

/// Returns `app` with permissions that declare nothing, so its processes
/// run under the sandbox where the machine has one.
fn with_permissions(mut app: AppPlan) -> AppPlan {
    app.permissions = Some(Permissions::default());
    app
}

/// Returns `app` with a sandbox that may connect to the ports of `target`.
fn connecting_to(mut app: AppPlan, target: &str) -> AppPlan {
    app.permissions = Some(Permissions {
        connect: [target.to_owned()].into(),
        ..Permissions::default()
    });
    app
}

#[test]
fn up_restarts_a_running_process_whose_app_gained_permissions_and_its_pid_changes() {
    let world = World::outside_temp();
    world
        .up(
            &plan(vec![host_app("api", None, &[])]),
            &Selection::All,
            &Env::default(),
        )
        .unwrap();
    let before = pid(&world, "api/server");

    let changed = plan(vec![with_permissions(host_app("api", None, &[]))]);
    let report = world
        .up(&changed, &Selection::All, &Env::default())
        .unwrap();

    assert_eq!(
        outcome(&report, "api"),
        &AppOutcome::Restarted,
        "{report:?}"
    );
    assert_eq!(
        notes(&report, "api"),
        &[Note::plan_changed(&name("api"), name("server"))]
    );
    assert_eq!(world.host.stops(), vec!["api/server"]);
    assert_eq!(world.host.launches(), vec!["api/server", "api/server"]);
    assert_ne!(pid(&world, "api/server"), before);
    // The new keeper and its app run, and the old ones are gone.
    assert_eq!(world.host.running(), 2);
}

#[test]
fn up_leaves_a_running_process_whose_part_of_the_plan_is_unchanged_alone() {
    let world = World::new();
    let plan = plan(vec![host_app("api", None, &[])]);
    world.up(&plan, &Selection::All, &Env::default()).unwrap();
    let before = pid(&world, "api/server");

    let report = world.up(&plan, &Selection::All, &Env::default()).unwrap();

    assert_eq!(outcome(&report, "api"), &AppOutcome::AlreadyRunning);
    assert!(notes(&report, "api").is_empty());
    assert!(world.host.stops().is_empty());
    assert_eq!(pid(&world, "api/server"), before);
}

#[test]
fn up_restarts_once_a_running_process_whose_entry_records_no_part_of_the_plan() {
    let world = World::new();
    let plan = plan(vec![host_app("api", None, &[])]);
    world.up(&plan, &Selection::All, &Env::default()).unwrap();
    // A record that an older phase wrote holds no part hash.
    world.edit(|record| {
        for entry in &mut record.processes {
            entry.part_hash = None;
        }
    });
    let before = pid(&world, "api/server");

    let first = world.up(&plan, &Selection::All, &Env::default()).unwrap();
    let restarted = pid(&world, "api/server");
    let second = world.up(&plan, &Selection::All, &Env::default()).unwrap();

    assert_eq!(outcome(&first, "api"), &AppOutcome::Restarted, "{first:?}");
    assert_eq!(
        notes(&first, "api"),
        &[Note::plan_unrecorded(&name("api"), name("server"))]
    );
    assert_ne!(restarted, before);
    assert_eq!(outcome(&second, "api"), &AppOutcome::AlreadyRunning);
    assert_eq!(pid(&world, "api/server"), restarted);
    assert_eq!(world.host.launches().len(), 2);
}

#[test]
fn up_restarts_a_running_process_whose_command_changed() {
    let world = World::new();
    world
        .up(
            &plan(vec![host_app("api", None, &[])]),
            &Selection::All,
            &Env::default(),
        )
        .unwrap();
    let before = pid(&world, "api/server");
    let mut api = host_app("api", None, &[]);
    api.processes[0].run = vec!["./serve".into(), "--verbose".into()];

    let report = world
        .up(&plan(vec![api]), &Selection::All, &Env::default())
        .unwrap();

    assert_eq!(
        outcome(&report, "api"),
        &AppOutcome::Restarted,
        "{report:?}"
    );
    assert_eq!(world.host.stops(), vec!["api/server"]);
    assert_ne!(pid(&world, "api/server"), before);
    let record = world.record().unwrap();
    let (_, entry) = record.host_pair(&name("api"), &name("server"));
    assert_eq!(
        entry.unwrap().host.as_ref().map(|host| host.pid),
        Some(pid(&world, "api/server"))
    );
}

#[test]
fn a_dependent_of_a_restarted_process_keeps_running_as_a_dependent_of_a_replaced_container_does() {
    let world = World::new();
    let containers = plan(vec![
        container_app("store"),
        host_app("web", None, &["store"]),
    ]);
    world
        .up(&containers, &Selection::All, &Env::default())
        .unwrap();
    // The fake runner replaces every container that it does not report
    // as running, as the real one replaces a container whose plan hash
    // changed.
    let replaced = world
        .up(&containers, &Selection::All, &Env::default())
        .unwrap();
    assert_eq!(outcome(&replaced, "store"), &AppOutcome::Restarted);
    assert_eq!(outcome(&replaced, "web"), &AppOutcome::AlreadyRunning);

    let hosts = plan(vec![
        host_app("api", None, &["db"]),
        host_app("db", None, &[]),
    ]);
    world.up(&hosts, &Selection::All, &Env::default()).unwrap();
    let api = pid(&world, "api/server");
    let mut db = host_app("db", None, &[]);
    db.processes[0].run = vec!["./serve".into(), "--verbose".into()];
    let changed = plan(vec![host_app("api", None, &["db"]), db]);

    let report = world
        .up(&changed, &Selection::All, &Env::default())
        .unwrap();

    assert_eq!(outcome(&report, "db"), &AppOutcome::Restarted, "{report:?}");
    assert_eq!(outcome(&report, "api"), &AppOutcome::AlreadyRunning);
    assert_eq!(pid(&world, "api/server"), api);
    assert!(!world.host.stops().contains(&"api/server".to_owned()));
}

#[test]
fn an_environment_that_cannot_be_resolved_leaves_a_changed_process_running() {
    let world = World::new();
    world
        .up(
            &plan(vec![host_app("api", None, &[])]),
            &Selection::All,
            &Env::default(),
        )
        .unwrap();
    let before = pid(&world, "api/server");
    let env = Env {
        failing: ["api".to_owned()].into(),
        ..Env::default()
    };

    let error = world
        .engine()
        .up(
            &plan(vec![with_permissions(host_app("api", None, &[]))]),
            &Selection::All,
            &env,
            super::deadlines(),
            &Cancel::new(),
        )
        .unwrap_err();

    assert!(
        matches!(error, crate::error::PhaseError::Environment { .. }),
        "{error:?}"
    );
    assert!(world.host.stops().is_empty());
    assert_eq!(pid(&world, "api/server"), before);
    assert_eq!(world.host.running(), 2);
}

#[test]
fn a_changed_process_that_survives_its_stop_is_left_and_nothing_starts_in_its_place() {
    let world = World::outside_temp();
    world
        .up(
            &plan(vec![host_app("api", None, &[])]),
            &Selection::All,
            &Env::default(),
        )
        .unwrap();
    world
        .host
        .state
        .borrow_mut()
        .unstoppable
        .insert("api/server".to_owned());

    let report = world
        .up(
            &plan(vec![with_permissions(host_app("api", None, &[]))]),
            &Selection::All,
            &Env::default(),
        )
        .unwrap();

    assert_eq!(outcome(&report, "api"), &AppOutcome::Left, "{report:?}");
    assert_eq!(world.host.launches(), vec!["api/server"]);
}

#[test]
fn up_restarts_a_sandboxed_dependent_whose_connect_names_a_dependency_that_moved_to_another_port() {
    // Without a sandbox, no profile names the dependency's port.
    if !sandbox_available() {
        return;
    }
    let world = World::outside_temp();
    let api = || connecting_to(host_app("api", None, &["db"]), "db");
    world
        .up(
            &plan(vec![api(), host_app("db", Some(5432), &[])]),
            &Selection::All,
            &Env::default(),
        )
        .unwrap();
    let before = pid(&world, "api/server");

    let moved = plan(vec![api(), host_app("db", Some(5433), &[])]);
    let report = world.up(&moved, &Selection::All, &Env::default()).unwrap();
    let again = world.up(&moved, &Selection::All, &Env::default()).unwrap();

    assert_eq!(outcome(&report, "db"), &AppOutcome::Restarted, "{report:?}");
    assert_eq!(
        outcome(&report, "api"),
        &AppOutcome::Restarted,
        "{report:?}"
    );
    assert_eq!(
        notes(&report, "api"),
        &[Note::plan_changed(&name("api"), name("server"))]
    );
    assert_ne!(pid(&world, "api/server"), before);
    assert_eq!(outcome(&again, "api"), &AppOutcome::AlreadyRunning);
}

#[test]
fn up_leaves_a_sandboxed_dependent_running_when_a_dependency_its_connect_leaves_out_moved_to_another_port()
 {
    if !sandbox_available() {
        return;
    }
    let world = World::outside_temp();
    let api = || with_permissions(host_app("api", None, &["db"]));
    world
        .up(
            &plan(vec![api(), host_app("db", Some(5432), &[])]),
            &Selection::All,
            &Env::default(),
        )
        .unwrap();
    let before = pid(&world, "api/server");

    let moved = plan(vec![api(), host_app("db", Some(5433), &[])]);
    let report = world.up(&moved, &Selection::All, &Env::default()).unwrap();

    assert_eq!(outcome(&report, "db"), &AppOutcome::Restarted, "{report:?}");
    assert_eq!(outcome(&report, "api"), &AppOutcome::AlreadyRunning);
    assert_eq!(pid(&world, "api/server"), before);
}

#[test]
fn up_leaves_an_unsandboxed_dependent_running_when_its_dependency_moved_to_another_port() {
    let world = World::new();
    world
        .up(
            &plan(vec![
                host_app("api", None, &["db"]),
                host_app("db", Some(5432), &[]),
            ]),
            &Selection::All,
            &Env::default(),
        )
        .unwrap();
    let before = pid(&world, "api/server");

    let moved = plan(vec![
        host_app("api", None, &["db"]),
        host_app("db", Some(5433), &[]),
    ]);
    let report = world.up(&moved, &Selection::All, &Env::default()).unwrap();

    assert_eq!(outcome(&report, "db"), &AppOutcome::Restarted, "{report:?}");
    assert_eq!(outcome(&report, "api"), &AppOutcome::AlreadyRunning);
    assert_eq!(pid(&world, "api/server"), before);
}

/// Reports whether this machine offers a sandbox. Without one, phase
/// builds no sandbox, so nothing that only the sandbox reads restarts a
/// process.
fn sandbox_available() -> bool {
    matches!(
        crate::sandbox::platform(),
        crate::sandbox::Platform::Available(_)
    )
}

#[test]
fn up_restarts_a_sandboxed_process_once_the_host_program_protects_another_path() {
    if !sandbox_available() {
        return;
    }
    let world = World::outside_temp();
    let plan = plan(vec![with_permissions(host_app("api", None, &[]))]);
    world.up(&plan, &Selection::All, &Env::default()).unwrap();
    let before = pid(&world, "api/server");
    let guarded = world.state.path().parent().unwrap().join(format!(
        "guarded-{}",
        world.state.path().file_name().unwrap().to_string_lossy()
    ));
    std::fs::create_dir_all(&guarded).unwrap();
    let protected = vec![guarded.clone()];
    let mut engine = world.engine();
    engine.settings.protected = &protected;

    let report = engine
        .up(
            &plan,
            &Selection::All,
            &Env::default(),
            super::deadlines(),
            &Cancel::new(),
        )
        .unwrap();
    let again = engine
        .up(
            &plan,
            &Selection::All,
            &Env::default(),
            super::deadlines(),
            &Cancel::new(),
        )
        .unwrap();
    std::fs::remove_dir(&guarded).unwrap();

    assert_eq!(
        outcome(&report, "api"),
        &AppOutcome::Restarted,
        "{report:?}"
    );
    assert_eq!(
        notes(&report, "api"),
        &[Note::plan_changed(&name("api"), name("server"))]
    );
    assert_ne!(pid(&world, "api/server"), before);
    assert_eq!(outcome(&again, "api"), &AppOutcome::AlreadyRunning);
}

#[test]
fn up_leaves_a_sandboxed_process_running_when_only_the_inherited_path_changed() {
    if !sandbox_available() {
        return;
    }
    let world = World::outside_temp();
    let plan = plan(vec![with_permissions(host_app("api", None, &[]))]);
    world.up(&plan, &Selection::All, &Env::default()).unwrap();
    let before = pid(&world, "api/server");
    let inherited = std::collections::BTreeMap::from([(
        "PATH".to_owned(),
        "/usr/bin:/bin:/usr/sbin:/sbin".to_owned(),
    )]);
    let mut engine = world.engine();
    engine.settings.inherited = &inherited;

    let report = engine
        .up(
            &plan,
            &Selection::All,
            &Env::default(),
            super::deadlines(),
            &Cancel::new(),
        )
        .unwrap();

    assert_eq!(
        outcome(&report, "api"),
        &AppOutcome::AlreadyRunning,
        "{report:?}"
    );
    assert_eq!(pid(&world, "api/server"), before);
}

/// Returns `app` with its first process's command changed.
fn changed(mut app: AppPlan) -> AppPlan {
    app.processes[0].run.push("--verbose".into());
    app
}

/// Returns how many times the fake host was asked to stop `target`.
fn stops_of(world: &World, target: &str) -> usize {
    world
        .host
        .stops()
        .iter()
        .filter(|stopped| stopped.as_str() == target)
        .count()
}

/// Reports whether the app process that the fake host last launched for
/// `target` still runs.
fn alive(world: &World, target: &str) -> bool {
    world
        .host
        .state
        .borrow()
        .alive
        .contains(&pid(world, target))
}

/// Starts `db` and `api`, which depends on it, and returns the plan that
/// changes both.
fn running_pair(world: &World) -> crate::plan::Plan {
    world
        .up(
            &plan(vec![
                host_app("db", None, &[]),
                host_app("api", None, &["db"]),
            ]),
            &Selection::All,
            &Env::default(),
        )
        .unwrap();
    plan(vec![
        changed(host_app("db", None, &[])),
        changed(host_app("api", None, &["db"])),
    ])
}

#[test]
fn a_failed_up_leaves_an_earlier_restart_running_and_reports_it_as_restarted() {
    let world = World::new();
    let both = running_pair(&world);
    world.host.ends("api/server");

    let report = world.up(&both, &Selection::All, &Env::default()).unwrap();

    assert_eq!(outcome(&report, "db"), &AppOutcome::Restarted, "{report:?}");
    assert!(
        matches!(outcome(&report, "api"), AppOutcome::Failed { .. }),
        "{report:?}"
    );
    assert_eq!(
        notes(&report, "db"),
        &[Note::plan_changed(&name("db"), name("server"))]
    );
    assert_eq!(stops_of(&world, "db/server"), 1);
    assert!(alive(&world, "db/server"));
}

#[test]
fn up_reports_a_replaced_container_as_restarted_and_leaves_it_when_a_later_app_fails() {
    let world = World::new();
    let first = plan(vec![
        container_app("store"),
        host_app("web", None, &["store"]),
    ]);
    world.up(&first, &Selection::All, &Env::default()).unwrap();
    world.host.ends("web/server");
    let second = plan(vec![
        container_app("store"),
        changed(host_app("web", None, &["store"])),
    ]);

    let report = world.up(&second, &Selection::All, &Env::default()).unwrap();

    assert_eq!(
        outcome(&report, "store"),
        &AppOutcome::Restarted,
        "{report:?}"
    );
    assert!(
        matches!(outcome(&report, "web"), AppOutcome::Failed { .. }),
        "{report:?}"
    );
    assert!(world.containers.stopped.borrow().is_empty());
}

#[test]
fn an_up_that_an_environment_failure_ends_leaves_an_earlier_restart_running() {
    let world = World::new();
    let both = running_pair(&world);
    let env = Env {
        failing: ["api".to_owned()].into(),
        ..Env::default()
    };

    let error = world.up(&both, &Selection::All, &env).unwrap_err();

    assert!(
        matches!(error, crate::error::PhaseError::Environment { .. }),
        "{error:?}"
    );
    assert_eq!(world.host.stops(), vec!["db/server"]);
    assert!(alive(&world, "db/server"));
}

#[test]
fn a_cancelled_up_leaves_an_earlier_restart_running_and_stops_the_app_it_was_starting() {
    let world = World::new();
    let both = running_pair(&world);
    let cancel = Cancel::new();
    world.host.cancels_at_launch("api/server", &cancel);

    let report = world
        .engine()
        .up(
            &both,
            &Selection::All,
            &Env::default(),
            super::deadlines(),
            &cancel,
        )
        .unwrap();

    assert_eq!(outcome(&report, "db"), &AppOutcome::Restarted, "{report:?}");
    assert_eq!(outcome(&report, "api"), &AppOutcome::Stopped, "{report:?}");
    assert_eq!(stops_of(&world, "db/server"), 1);
    assert!(alive(&world, "db/server"));
    assert!(!alive(&world, "api/server"));
}

#[test]
fn a_restart_that_a_failure_of_the_record_ends_leaves_the_apps_it_already_restarted() {
    let world = World::new();
    let plan = plan(vec![
        host_app("db", None, &[]),
        host_app("api", None, &["db"]),
    ]);
    world.up(&plan, &Selection::All, &Env::default()).unwrap();
    world.host.breaks_record_at_launch("api/server");

    let result = world.engine().restart(
        &plan,
        &Selection::All,
        &Env::default(),
        super::soon(),
        &Cancel::new(),
    );
    world.restore_runs_directory();

    assert!(result.is_err(), "{result:?}");
    assert_eq!(stops_of(&world, "db/server"), 1);
    assert!(alive(&world, "db/server"));
}

#[test]
fn a_changed_process_whose_new_launch_fails_is_not_noted_as_restarted() {
    let world = World::new();
    world
        .up(
            &plan(vec![host_app("api", None, &[])]),
            &Selection::All,
            &Env::default(),
        )
        .unwrap();
    world.host.ends("api/server");

    let report = world
        .up(
            &plan(vec![changed(host_app("api", None, &[]))]),
            &Selection::All,
            &Env::default(),
        )
        .unwrap();

    assert!(
        matches!(outcome(&report, "api"), AppOutcome::Failed { .. }),
        "{report:?}"
    );
    assert!(
        !notes(&report, "api")
            .iter()
            .any(|note| matches!(note, Note::PlanChanged { .. })),
        "{report:?}"
    );
}

#[test]
fn a_sandbox_that_cannot_be_built_leaves_the_running_process_alone() {
    if !sandbox_available() {
        return;
    }
    let world = World::outside_temp();
    world
        .up(
            &plan(vec![host_app("api", None, &[])]),
            &Selection::All,
            &Env::default(),
        )
        .unwrap();
    let before = pid(&world, "api/server");
    let protected = vec![std::path::PathBuf::from("/workspaces/reading-list")];
    let mut engine = world.engine();
    engine.settings.protected = &protected;

    let report = engine
        .up(
            &plan(vec![with_permissions(host_app("api", None, &[]))]),
            &Selection::All,
            &Env::default(),
            super::deadlines(),
            &Cancel::new(),
        )
        .unwrap();

    assert!(
        matches!(outcome(&report, "api"), AppOutcome::Errored { .. }),
        "{report:?}"
    );
    assert!(world.host.stops().is_empty());
    assert_eq!(pid(&world, "api/server"), before);
    assert!(alive(&world, "api/server"));
    assert!(notes(&report, "api").is_empty(), "{report:?}");
}

#[test]
fn a_new_port_that_another_process_holds_leaves_the_running_process_alone() {
    let world = World::new();
    world
        .up(
            &plan(vec![host_app("api", Some(5432), &[])]),
            &Selection::All,
            &Env::default(),
        )
        .unwrap();
    let before = pid(&world, "api/server");
    world.host.listen(5433, super::Listener::Held(999));

    let report = world
        .up(
            &plan(vec![host_app("api", Some(5433), &[])]),
            &Selection::All,
            &Env::default(),
        )
        .unwrap();

    assert!(
        matches!(outcome(&report, "api"), AppOutcome::Failed { .. }),
        "{report:?}"
    );
    assert!(world.host.stops().is_empty());
    assert_eq!(pid(&world, "api/server"), before);
    assert!(alive(&world, "api/server"));
}

#[test]
fn a_changed_process_that_holds_its_own_port_restarts_on_that_port() {
    let world = World::new();
    world
        .up(
            &plan(vec![host_app("api", Some(5432), &[])]),
            &Selection::All,
            &Env::default(),
        )
        .unwrap();
    let before = pid(&world, "api/server");
    world.host.listen(5432, super::Listener::Held(before));

    let report = world
        .up(
            &plan(vec![changed(host_app("api", Some(5432), &[]))]),
            &Selection::All,
            &Env::default(),
        )
        .unwrap();

    assert_eq!(
        outcome(&report, "api"),
        &AppOutcome::Restarted,
        "{report:?}"
    );
    assert_ne!(pid(&world, "api/server"), before);
}

#[test]
fn up_restarts_a_dependent_that_receives_a_port_that_moved() {
    let world = World::new();
    let api = |port: u16| {
        let mut api = host_app("api", None, &["db"]);
        api.ports
            .insert(name("db"), std::num::NonZeroU16::new(port).unwrap());
        api
    };
    world
        .up(
            &plan(vec![api(5432), host_app("db", Some(5432), &[])]),
            &Selection::All,
            &Env::default(),
        )
        .unwrap();
    let before = pid(&world, "api/server");

    let report = world
        .up(
            &plan(vec![api(5433), host_app("db", Some(5433), &[])]),
            &Selection::All,
            &Env::default(),
        )
        .unwrap();

    assert_eq!(
        outcome(&report, "api"),
        &AppOutcome::Restarted,
        "{report:?}"
    );
    assert_ne!(pid(&world, "api/server"), before);
}

#[test]
fn a_oneshot_without_once_runs_again_after_up_restarts_its_dependency() {
    let world = World::new();
    world.host.ends_as("tables/provision", Exit::Code(0));
    let tables = || super::oneshot::provisioning_app("tables", false, &["db"]);
    world
        .up(
            &plan(vec![host_app("db", None, &[]), tables()]),
            &Selection::All,
            &Env::default(),
        )
        .unwrap();

    let report = world
        .up(
            &plan(vec![changed(host_app("db", None, &[])), tables()]),
            &Selection::All,
            &Env::default(),
        )
        .unwrap();

    assert_eq!(outcome(&report, "db"), &AppOutcome::Restarted, "{report:?}");
    assert_eq!(
        outcome(&report, "tables"),
        &AppOutcome::Started,
        "{report:?}"
    );
    assert_eq!(
        world
            .host
            .launches()
            .iter()
            .filter(|launched| launched.as_str() == "tables/provision")
            .count(),
        2
    );
}

#[test]
fn a_stop_that_leaves_a_changed_process_at_the_deadline_reports_an_uncertain_start() {
    let world = World::new();
    world
        .up(
            &plan(vec![host_app("api", None, &[])]),
            &Selection::All,
            &Env::default(),
        )
        .unwrap();
    world
        .host
        .state
        .borrow_mut()
        .unstoppable
        .insert("api/server".to_owned());
    let passed = std::time::Instant::now();

    let report = world
        .engine()
        .up(
            &plan(vec![changed(host_app("api", None, &[]))]),
            &Selection::All,
            &Env::default(),
            crate::phase::UpDeadlines::new(passed, passed),
            &Cancel::new(),
        )
        .unwrap();

    assert_eq!(
        outcome(&report, "api"),
        &AppOutcome::StartUncertain,
        "{report:?}"
    );
    assert_eq!(world.host.launches(), vec!["api/server"]);
    assert!(
        !notes(&report, "api")
            .iter()
            .any(|note| matches!(note, Note::PlanChanged { .. })),
        "{report:?}"
    );
}

#[test]
fn a_restart_records_the_part_of_the_plan_so_the_next_up_leaves_the_process_alone() {
    let world = World::new();
    world
        .up(
            &plan(vec![host_app("api", None, &[])]),
            &Selection::All,
            &Env::default(),
        )
        .unwrap();
    let newer = plan(vec![changed(host_app("api", None, &[]))]);
    world
        .engine()
        .restart(
            &newer,
            &Selection::All,
            &Env::default(),
            super::soon(),
            &Cancel::new(),
        )
        .unwrap();
    let restarted = pid(&world, "api/server");

    let report = world.up(&newer, &Selection::All, &Env::default()).unwrap();

    assert_eq!(
        outcome(&report, "api"),
        &AppOutcome::AlreadyRunning,
        "{report:?}"
    );
    assert_eq!(pid(&world, "api/server"), restarted);
    assert_eq!(world.host.launches().len(), 2);
}

#[test]
fn left_alone_names_a_running_host_app_whose_part_of_the_plan_is_unchanged() {
    let world = World::outside_temp();
    world
        .up(
            &plan(vec![host_app("api", None, &[])]),
            &Selection::All,
            &Env::default(),
        )
        .unwrap();
    let both = plan(vec![host_app("api", None, &[]), host_app("web", None, &[])]);

    let left = world.engine().left_alone(&both, &Env::default()).unwrap();

    assert_eq!(left, [name("api")].into());
    assert!(world.host.stops().is_empty());
    assert_eq!(world.host.launches(), vec!["api/server"]);
}

#[test]
fn left_alone_leaves_out_a_running_host_app_whose_part_of_the_plan_changed() {
    let world = World::outside_temp();
    world
        .up(
            &plan(vec![host_app("api", None, &[])]),
            &Selection::All,
            &Env::default(),
        )
        .unwrap();
    let changed = plan(vec![with_permissions(host_app("api", None, &[]))]);

    let left = world
        .engine()
        .left_alone(&changed, &Env::default())
        .unwrap();

    assert!(left.is_empty(), "{left:?}");
}

#[test]
fn left_alone_leaves_out_a_host_app_whose_process_has_gone() {
    let world = World::outside_temp();
    let plan = plan(vec![host_app("api", None, &[])]);
    world.up(&plan, &Selection::All, &Env::default()).unwrap();
    world.host.state.borrow_mut().alive.clear();

    let left = world.engine().left_alone(&plan, &Env::default()).unwrap();

    assert!(left.is_empty(), "{left:?}");
}

/// How the environments of [`Valued`] write a value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Writes {
    /// They write it.
    Value,
    /// They cannot write any, as an environment that lacks `write_value`.
    Unsupported,
    /// Each write fails.
    Fails,
}

/// A source whose plain values a test changes between two operations. Each
/// process also receives the secret `API_TOKEN`, which only `resolve` gives.
struct Valued {
    /// The plain values, by variable name.
    values: BTreeMap<String, String>,
    /// How the environments write a value.
    writes: Writes,
    /// Whether the source fails to resolve the compared values.
    unresolvable: bool,
    /// Each `app/process` that `resolve` was asked for, in order.
    resolved: RefCell<Vec<String>>,
    /// Each `app/process` that `resolve_compared` was asked for, in order.
    compared: RefCell<Vec<String>>,
}

impl Valued {
    /// Returns a source that gives `PORT` the value `port` and `TERM` the
    /// value `term`.
    fn new(port: &str, term: &str) -> Self {
        Self {
            values: BTreeMap::from([
                ("PORT".to_owned(), port.to_owned()),
                ("TERM".to_owned(), term.to_owned()),
            ]),
            writes: Writes::Value,
            unresolvable: false,
            resolved: RefCell::default(),
            compared: RefCell::default(),
        }
    }

    /// Returns the source whose environments write as `writes` says.
    fn writing(mut self, writes: Writes) -> Self {
        self.writes = writes;
        self
    }

    /// Returns an environment of the plain values and `more`.
    fn environment(&self, more: &[(&str, &str)]) -> Box<dyn AppliedEnvironment> {
        let mut vars = self.values.clone();
        vars.extend(
            more.iter()
                .map(|(name, value)| ((*name).to_owned(), (*value).to_owned())),
        );
        Box::new(Written {
            vars,
            writes: self.writes,
        })
    }
}

impl EnvironmentSource for Valued {
    fn resolve(
        &self,
        app: &AppName,
        process: &ProcessName,
        _deadline: Instant,
    ) -> Result<Box<dyn AppliedEnvironment>, EnvironmentError> {
        self.resolved.borrow_mut().push(format!("{app}/{process}"));
        Ok(self.environment(&[("API_TOKEN", super::SECRET)]))
    }

    fn resolve_compared(
        &self,
        app: &AppName,
        process: &ProcessName,
        deadline: Instant,
    ) -> Result<Box<dyn AppliedEnvironment>, EnvironmentError> {
        assert!(deadline > Instant::now(), "the source gets no time");
        self.compared.borrow_mut().push(format!("{app}/{process}"));
        if self.unresolvable {
            return Err(EnvironmentError::new(
                "PORT".to_owned(),
                "ledger".to_owned(),
                "the ledger is locked".into(),
            ));
        }
        Ok(self.environment(&[]))
    }
}

/// The environments of [`Valued`].
struct Written {
    /// The variables.
    vars: BTreeMap<String, String>,
    /// How the environment writes a value.
    writes: Writes,
}

impl AppliedEnvironment for Written {
    fn names(&self) -> BTreeSet<String> {
        self.vars.keys().cloned().collect()
    }

    fn expires_at(&self) -> Option<SystemTime> {
        None
    }

    fn digest(&self, key: &[u8; 32]) -> [u8; 32] {
        *key
    }

    fn apply_as(&self, command: &mut Command, reference: &dyn Fn(&str) -> Option<String>) {
        for (name, value) in &self.vars {
            if let Some(name) = reference(name) {
                command.env(name, value);
            }
        }
    }

    fn write_value(&self, name: &str, out: &mut dyn io::Write) -> io::Result<()> {
        match self.writes {
            Writes::Value => out.write_all(self.vars[name].as_bytes()),
            Writes::Unsupported => Err(io::ErrorKind::Unsupported.into()),
            Writes::Fails => Err(io::Error::other("the store is gone")),
        }
    }
}

/// Returns a plan of `api`, whose process receives `PORT` and `TERM` and
/// compares only `PORT`.
fn comparing() -> Plan {
    let mut api = host_app("api", None, &[]);
    let server = &mut api.processes[0];
    server.env.extend(["PORT".to_owned(), "TERM".to_owned()]);
    server.compared.insert("PORT".to_owned());
    plan(vec![api])
}

/// Runs `up` of every app of `plan` in `world` with the values of `env`.
fn up_with(world: &World, plan: &Plan, env: &Valued) -> Report {
    world
        .engine()
        .up(plan, &Selection::All, env, deadlines(), &Cancel::new())
        .unwrap()
}

/// Returns what `pending` says that an `up` would do with `api`.
fn pending_api(world: &World, plan: &Plan, env: &Valued) -> Option<PendingWhy> {
    let pending: Vec<Pending> = world.engine().pending(plan, &[name("api")], env).unwrap();
    pending.first().map(|pending| pending.why)
}

#[test]
fn up_restarts_a_running_host_process_whose_compared_value_changed_and_notes_the_value_change() {
    let world = World::new();
    let plan = comparing();
    up_with(&world, &plan, &Valued::new("41000", "xterm"));
    let before = pid(&world, "api/server");
    let moved = Valued::new("41001", "xterm");
    assert_eq!(
        pending_api(&world, &plan, &moved),
        Some(PendingWhy::Restart)
    );

    let first = up_with(&world, &plan, &moved);
    let restarted = pid(&world, "api/server");
    let second = up_with(&world, &plan, &moved);

    assert_eq!(outcome(&first, "api"), &AppOutcome::Restarted, "{first:?}");
    assert_eq!(
        notes(&first, "api"),
        &[Note::value_changed(&name("api"), name("server"))]
    );
    assert_ne!(restarted, before);
    // One change restarts the process once.
    assert_eq!(outcome(&second, "api"), &AppOutcome::AlreadyRunning);
    assert_eq!(pid(&world, "api/server"), restarted);
    assert_eq!(pending_api(&world, &plan, &moved), None);
}

#[test]
fn up_leaves_a_running_host_process_alone_when_only_an_uncompared_variable_changed() {
    let world = World::new();
    let plan = comparing();
    up_with(&world, &plan, &Valued::new("41000", "xterm"));

    let report = up_with(&world, &plan, &Valued::new("41000", "dumb"));

    assert_eq!(outcome(&report, "api"), &AppOutcome::AlreadyRunning);
    assert!(world.host.stops().is_empty());
}

#[test]
fn a_changed_part_of_the_plan_is_noted_before_a_changed_value() {
    let world = World::new();
    up_with(&world, &comparing(), &Valued::new("41000", "xterm"));
    let mut api = comparing().app(&name("api")).unwrap().clone();
    api.processes[0].run.push("--verbose".to_owned());

    let report = up_with(&world, &plan(vec![api]), &Valued::new("41001", "xterm"));

    assert_eq!(
        notes(&report, "api"),
        &[Note::plan_changed(&name("api"), name("server"))]
    );
    assert_eq!(world.host.launches().len(), 2);
}

#[test]
fn an_entry_without_values_restarts_once_with_the_unrecorded_values_note() {
    let world = World::new();
    let plan = comparing();
    let env = Valued::new("41000", "xterm");
    up_with(&world, &plan, &env);
    // A record that an older phase wrote holds no digest.
    world.edit(|record| record.processes[0].values = None);

    let first = up_with(&world, &plan, &env);
    let second = up_with(&world, &plan, &env);

    assert_eq!(outcome(&first, "api"), &AppOutcome::Restarted, "{first:?}");
    assert_eq!(
        notes(&first, "api"),
        &[Note::values_unrecorded(&name("api"), name("server"))]
    );
    assert_eq!(outcome(&second, "api"), &AppOutcome::AlreadyRunning);
    assert_eq!(world.host.launches().len(), 2);
}

#[test]
fn a_process_with_no_compared_variable_is_left_alone_when_its_entry_has_no_values() {
    let world = World::new();
    let plan = plan(vec![host_app("api", None, &[])]);
    let env = Valued::new("41000", "xterm");
    up_with(&world, &plan, &env);
    assert_eq!(world.record().unwrap().processes[0].values, None);

    let report = up_with(&world, &plan, &Valued::new("41001", "dumb"));

    assert_eq!(outcome(&report, "api"), &AppOutcome::AlreadyRunning);
    assert!(env.compared.borrow().is_empty());
    assert!(!world.state.path().join(KEY_FILE).exists());
}

#[test]
fn a_process_whose_environment_cannot_write_a_value_is_left_alone_at_every_up() {
    let world = World::new();
    let plan = comparing();
    let env = |port| Valued::new(port, "xterm").writing(Writes::Unsupported);
    let first = up_with(&world, &plan, &env("41000"));
    assert_eq!(outcome(&first, "api"), &AppOutcome::Started);
    assert_eq!(world.record().unwrap().processes[0].values, None);

    for port in ["41000", "41001"] {
        let report = up_with(&world, &plan, &env(port));
        assert_eq!(outcome(&report, "api"), &AppOutcome::AlreadyRunning);
    }
    assert!(world.host.stops().is_empty());
}

#[test]
fn a_comparison_that_fails_leaves_the_running_process_alone() {
    let plan = comparing();
    let mut unresolvable = Valued::new("41001", "xterm");
    unresolvable.unresolvable = true;
    for env in [
        unresolvable,
        Valued::new("41001", "xterm").writing(Writes::Fails),
    ] {
        for recorded in [true, false] {
            let world = World::new();
            up_with(&world, &plan, &Valued::new("41000", "xterm"));
            if !recorded {
                world.edit(|record| record.processes[0].values = None);
            }
            let before = pid(&world, "api/server");
            assert!(
                world.engine().left_alone(&plan, &env).unwrap().is_empty(),
                "a caller reads the secrets of an app that `up` does not leave alone"
            );
            assert!(world.engine().pending(&plan, &[name("api")], &env).is_err());

            let report = up_with(&world, &plan, &env);

            let AppOutcome::Errored { message, .. } = outcome(&report, "api") else {
                panic!("{report:?}");
            };
            assert!(message.contains("PORT"), "{message}");
            assert!(!format!("{report:?}").contains("41001"), "{report:?}");
            assert!(world.host.stops().is_empty());
            assert_eq!(pid(&world, "api/server"), before);
            assert_eq!(world.host.running(), 2);
        }
    }
}

#[test]
fn a_digest_that_fails_stops_nothing_when_the_plan_changed_and_at_a_restart() {
    let world = World::new();
    up_with(&world, &comparing(), &Valued::new("41000", "xterm"));
    let mut api = comparing().app(&name("api")).unwrap().clone();
    api.processes[0].run.push("--verbose".to_owned());
    let failing = Valued::new("41000", "xterm").writing(Writes::Fails);

    let report = up_with(&world, &plan(vec![api]), &failing);
    let restart = world.engine().restart(
        &comparing(),
        &Selection::All,
        &failing,
        soon(),
        &Cancel::new(),
    );

    assert!(
        matches!(outcome(&report, "api"), AppOutcome::Errored { .. }),
        "{report:?}"
    );
    assert!(restart.is_err(), "{restart:?}");
    assert!(world.host.stops().is_empty());
    assert_eq!(world.host.launches().len(), 1);
}

#[test]
fn a_key_file_that_phase_refuses_leaves_the_running_process_alone() {
    let world = World::new();
    let plan = comparing();
    let env = Valued::new("41000", "xterm");
    up_with(&world, &plan, &env);
    super::set_mode(&world.state.path().join(KEY_FILE), 0o644);

    let report = up_with(&world, &plan, &env);

    let AppOutcome::Errored { code, .. } = outcome(&report, "api") else {
        panic!("{report:?}");
    };
    assert_eq!(code, "phase::state::unwritable");
    assert!(world.host.stops().is_empty());
}

#[test]
fn left_alone_leaves_out_a_host_app_whose_compared_values_changed() {
    let world = World::new();
    let plan = comparing();
    up_with(&world, &plan, &Valued::new("41000", "xterm"));

    let same = world
        .engine()
        .left_alone(&plan, &Valued::new("41000", "dumb"))
        .unwrap();
    let moved = world
        .engine()
        .left_alone(&plan, &Valued::new("41001", "xterm"))
        .unwrap();

    assert_eq!(same, [name("api")].into());
    assert!(moved.is_empty(), "{moved:?}");
}

#[test]
fn left_alone_and_an_up_that_changes_nothing_ask_only_for_the_compared_values() {
    let world = World::new();
    let plan = comparing();
    up_with(&world, &plan, &Valued::new("41000", "xterm"));
    let env = Valued::new("41000", "xterm");

    world.engine().left_alone(&plan, &env).unwrap();
    assert_eq!(*env.compared.borrow(), ["api/server"]);
    assert_eq!(pending_api(&world, &plan, &env), None);
    up_with(&world, &plan, &env);

    assert!(env.resolved.borrow().is_empty(), "{:?}", env.resolved);
}

#[test]
fn left_alone_makes_no_key_file_for_a_record_that_holds_no_digest() {
    let world = World::new();
    let plan = comparing();
    let env = Valued::new("41000", "xterm");
    up_with(&world, &plan, &env);
    world.edit(|record| record.processes[0].values = None);
    let key = world.state.path().join(KEY_FILE);
    std::fs::remove_file(&key).unwrap();

    let left = world.engine().left_alone(&plan, &env).unwrap();

    assert!(left.is_empty(), "{left:?}");
    assert!(!key.exists());
}

#[test]
fn a_restart_records_the_values_so_the_next_up_leaves_the_process_alone() {
    let world = World::new();
    let plan = comparing();
    up_with(&world, &plan, &Valued::new("41000", "xterm"));
    let moved = Valued::new("41001", "xterm");
    world
        .engine()
        .restart(&plan, &Selection::All, &moved, soon(), &Cancel::new())
        .unwrap();
    let restarted = pid(&world, "api/server");

    let report = up_with(&world, &plan, &moved);

    assert_eq!(outcome(&report, "api"), &AppOutcome::AlreadyRunning);
    assert_eq!(pid(&world, "api/server"), restarted);
}

#[test]
fn a_oneshot_records_no_values_and_does_not_run_again_for_a_changed_one() {
    let world = World::new();
    world.host.ends_as("api/server", Exit::Code(0));
    let mut api = comparing().app(&name("api")).unwrap().clone();
    api.processes[0].kind = crate::plan::ProcessKind::oneshot(true);
    let plan = plan(vec![api]);

    up_with(&world, &plan, &Valued::new("41000", "xterm"));
    assert_eq!(world.record().unwrap().processes[0].values, None);
    up_with(&world, &plan, &Valued::new("41001", "xterm"));

    assert_eq!(world.host.launches(), ["api/server"]);
}
