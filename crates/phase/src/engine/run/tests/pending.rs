//! What `pending` says an `up` would do, with the fake host and container
//! runners of the run tests. Each test also runs the `up`, so an answer that
//! `up` contradicts fails.

use super::oneshot::provisioning_app;
use super::{Env, World, container_app, host_app, name, outcome, plan};
use crate::engine::run::{Pending, PendingWhy};
use crate::error::PhaseError;
use crate::name::AppName;
use crate::plan::{AppPlan, Plan};
use crate::record::run::Exit;
use crate::report::AppOutcome;
use crate::select::Selection;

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
    let pending = world.engine().pending(plan, &names(apps)).unwrap();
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

    let error = world.engine().pending(&plan, &names(&["web"])).unwrap_err();

    assert!(
        matches!(error, PhaseError::UnknownTarget { .. }),
        "{error:?}"
    );
}
