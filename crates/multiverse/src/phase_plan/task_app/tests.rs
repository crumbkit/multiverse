use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

use phase::WorkspaceId;
use secrecy::ExposeSecret as _;

use super::{TaskEntry, build_with_task};
use crate::host_binary::{BinaryRefusal, BinaryRefusalCode};
use crate::manifest::Manifest;
use crate::name::WorkspaceName;
use crate::phase_plan::{CallerEnvironment, Inputs, Native, ProxyUrls};
use crate::service::Backend;

/// A dynamodb service, two redis services, and a sandboxed process that
/// needs one of them.
const APP: &str = r#"
[service.store]
kind = "dynamodb"

[service.cache]
kind = "redis"
env = { CACHE_URL = "{url}" }

[service.sessions]
kind = "redis"
env = { SESSIONS_URL = "{url}" }

[processes.web]
argv = ["web"]
needs = ["store", "sessions"]
permissions = {}
"#;

/// Returns the task's variables on the host `native`, the backends that its
/// plan leaves out, and the plan's apps.
fn task_on(native: Native) -> (BTreeMap<String, String>, Vec<Backend>, Vec<String>) {
    let manifest = Manifest::parse(APP, Path::new("/repo/mxv.toml")).unwrap();
    let ports: BTreeMap<String, u16> = manifest.ledger_ports().into_iter().zip(41_000..).collect();
    let task = build_with_task(
        &Inputs {
            manifest: &manifest,
            workspace: &WorkspaceName::try_from("triage".to_owned()).unwrap(),
            id: &WorkspaceId::try_from("ws-1".to_owned()).unwrap(),
            checkout: Path::new("/work/triage/app"),
            roots: Vec::new(),
            ports: &ports,
            workspace_dir: None,
            grace: Duration::from_secs(5),
            caller: &CallerEnvironment::default(),
            own_command: Some(vec!["/bin/mxv".to_owned(), "phase".to_owned()]),
            urls: ProxyUrls::default(),
            read_starmaps: true,
            origins: Vec::new(),
            native,
        },
        &TaskEntry {
            root: Path::new("/work/triage/app"),
            dir: Path::new("."),
            argv: vec!["true".to_owned()],
            services: manifest.services.iter().collect(),
            own_ports: &BTreeMap::new(),
            secrets: &[],
        },
        &[Backend::Services].into(),
    )
    .unwrap();
    let variables = task.built.environment.values[&task.app]
        .iter()
        .map(|(name, value)| (name.clone(), value.expose_secret().to_owned()))
        .collect();
    let left = task.left_out.iter().map(|left| left.backend).collect();
    let apps = task.built.plan.apps().iter();
    (
        variables,
        left,
        apps.map(|app| app.name.to_string()).collect(),
    )
}

#[test]
fn a_task_receives_the_same_variables_when_a_backend_is_left_out() {
    let (whole, none, _) = task_on(Native::default());
    assert_eq!(none, []);
    assert!(whole["CACHE_URL"].ends_with("/0"), "{whole:?}");
    assert!(whole["SESSIONS_URL"].ends_with("/1"), "{whole:?}");

    let (narrowed, left, apps) = task_on(Native {
        redis: Some(Err(BinaryRefusal {
            code: BinaryRefusalCode::Missing,
            program: "redis-server",
            message: "no redis here".to_owned(),
        })),
        ..Native::default()
    });

    assert_eq!(left, [Backend::Redis]);
    assert_eq!(apps, ["mxv-services", "mxv-provision", "web", "mxv-task"]);
    assert_eq!(narrowed, whole);
}
