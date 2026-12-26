use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::time::Duration;

use phase::WorkspaceId;

use crate::manifest::Manifest;
use crate::name::WorkspaceName;
use crate::phase_plan::{
    Built, CallerEnvironment, Inputs, Native, ProvidedBind, ProxyUrls, TaskEntry, Unrunnable,
    UnrunnableKind, build, build_with_task,
};
use crate::testing::write;

/// A process `server`, which reads `server.toml`, and two units that start
/// after it: a sandboxed process that also connects to `store`, and a
/// container.
const APP: &str = r#"
ports = ["http", "db"]

[containers.store]
image = "postgres:17.2"
ports = { 5432 = "db" }

[processes.server]
argv = ["server"]
ports = { PORT = "http" }
listen = "http"
starmap = "server.toml"

[processes.worker]
argv = ["worker"]
depends_on = ["server", "store"]
permissions = { connect = ["server", "store"] }

[containers.proxy]
image = "nginx:1.27"
depends_on = ["server"]
"#;

/// Returns a starmap file whose required variable names the port of `app`.
fn bound(app: &str) -> String {
    format!(
        "[variables.OTHER]\npurpose = \"A port.\"\ntype = \"string\"\nunset = \"required\"\nshow = \"shown\"\nsource = \"provided\"\nbind = {{ provided = \"multiverse/port\", app = \"{app}\" }}\n"
    )
}

/// Calls `check` with what a plan of `manifest` is built from, in a checkout
/// whose `server.toml` holds `server`.
fn with_inputs<T>(manifest: &str, server: &str, check: impl FnOnce(&Inputs<'_>) -> T) -> T {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path().join("server.toml"), server);
    let manifest = Manifest::parse(manifest, Path::new("/repo/mxv.toml")).unwrap();
    let ports: BTreeMap<String, u16> = manifest.ledger_ports().into_iter().zip(41_000..).collect();
    check(&Inputs {
        manifest: &manifest,
        workspace: &WorkspaceName::try_from("triage".to_owned()).unwrap(),
        id: &WorkspaceId::try_from("ws-1".to_owned()).unwrap(),
        checkout: dir.path(),
        roots: vec![dir.path().to_path_buf()],
        ports: &ports,
        workspace_dir: None,
        grace: Duration::from_secs(5),
        caller: &CallerEnvironment::default(),
        own_command: None,
        urls: ProxyUrls::default(),
        read_starmaps: true,
        origins: Vec::new(),
        native: Native::default(),
    })
}

/// Returns the plan of a task beside the units of `manifest`.
fn task(manifest: &str, server: &str) -> Result<Built, Unrunnable> {
    with_inputs(manifest, server, |inputs| {
        let entry = TaskEntry {
            root: inputs.checkout,
            dir: Path::new("."),
            argv: vec!["true".to_owned()],
            services: Vec::new(),
            own_ports: &BTreeMap::new(),
            secrets: &[],
        };
        build_with_task(inputs, &entry, &BTreeSet::new()).map(|task| task.built)
    })
}

/// Returns the names of the apps of `built`.
fn apps(built: &Built) -> Vec<String> {
    let apps = built.plan.apps().iter();
    apps.map(|app| app.name.to_string()).collect()
}

/// Returns what the plan says about each unit.
fn notes(built: &Built) -> Vec<(&str, &str)> {
    let notes = built.notes.iter();
    notes
        .flat_map(|(unit, notes)| {
            notes
                .iter()
                .map(move |note| (unit.as_str(), note.message()))
        })
        .collect()
}

#[test]
fn the_plan_of_a_task_leaves_out_only_the_process_whose_bind_is_refused() {
    let whole = task(APP, "variables = {}\n").unwrap();
    assert!(notes(&whole).is_empty());

    let built = task(APP, &bound("ledger/api")).unwrap();

    let mut expected = apps(&whole);
    expected.retain(|app| app != "server");
    assert_eq!(apps(&built), expected);
    assert_eq!(
        notes(&built),
        [(
            "server",
            "left out of this command, because its variables cannot be resolved; `mxv up server` says why"
        )]
    );
    let app = |name: &str| {
        let apps = built.plan.apps().iter();
        apps.clone().find(|app| app.name.as_str() == name).unwrap()
    };
    let worker = app("worker");
    assert_eq!(worker.depends, ["store".parse().unwrap()]);
    let connect = &worker.permissions.as_ref().unwrap().connect;
    assert_eq!(connect.iter().collect::<Vec<_>>(), ["store"]);
    assert!(app("proxy").depends.is_empty());
}

#[test]
fn a_starmap_file_that_does_not_parse_leaves_its_process_out() {
    let built = task(APP, "[variables.OTHER]\npurpose = 3\n").unwrap();
    assert!(!apps(&built).contains(&"server".to_owned()));
    assert_eq!(notes(&built).len(), 1);
}

#[test]
fn only_a_fault_of_a_starmap_file_leaves_a_process_out() {
    let unassigned = UnrunnableKind::ProvidedUnassigned(Box::new(ProvidedBind {
        variable: "OTHER".to_owned(),
        app: "store".to_owned(),
        port: "db".to_owned(),
    }));
    assert!(unassigned.is_of_a_starmap_file());
    assert!(!UnrunnableKind::Plan.is_of_a_starmap_file());
    assert!(!UnrunnableKind::ClusterVersion.is_of_a_starmap_file());
}

#[test]
fn a_plan_without_a_task_still_refuses_the_bind() {
    let refused = with_inputs(APP, &bound("ledger/api"), |inputs| build(inputs).map(drop));
    let refused = refused.unwrap_err();
    assert!(matches!(refused.kind, UnrunnableKind::ProvidedUnknown(_)));
    assert_eq!(refused.unit.as_deref(), Some("server"));
}
