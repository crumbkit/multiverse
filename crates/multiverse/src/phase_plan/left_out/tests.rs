#![expect(
    clippy::disallowed_methods,
    reason = "a test writes the version file of a PostgreSQL cluster"
)]

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use phase::WorkspaceId;

use super::{LeftOut, left_out};
use crate::disk::service_data::ServiceData;
use crate::host_binary::{
    BinaryRefusal, BinaryRefusalCode, BinaryVersion, FoundBinary, HostServer,
};
use crate::manifest::Manifest;
use crate::name::WorkspaceName;
use crate::phase_plan::{
    Built, CallerEnvironment, Inputs, Native, ProxyUrls, Unrunnable, UnrunnableKind, build_services,
};
use crate::service::Backend;

/// A dynamodb, a redis and a postgres service.
const SERVICES: &str = r#"
[service.store]
kind = "dynamodb"
tables.inbox = { hash = "pk:S" }

[service.cache]
kind = "redis"

[service.db]
kind = "postgres"
"#;

/// Returns a host without a program for the redis service, which has no
/// other lookup.
fn without_redis() -> Native {
    Native {
        redis: Some(Err(BinaryRefusal {
            code: BinaryRefusalCode::Missing,
            program: "redis-server",
            message: "no redis here".to_owned(),
        })),
        ..Native::default()
    }
}

/// Calls `check` with what a plan of [`SERVICES`] on the host `native` is
/// built from, where mxv's own command is known when `own` is set.
fn with_inputs<T>(native: Native, own: bool, check: impl FnOnce(&Inputs<'_>) -> T) -> T {
    let manifest = Manifest::parse(SERVICES, Path::new("/repo/mxv.toml")).unwrap();
    let ports: BTreeMap<String, u16> = manifest.ledger_ports().into_iter().zip(41_000..).collect();
    check(&Inputs {
        manifest: &manifest,
        workspace: &WorkspaceName::try_from("triage".to_owned()).unwrap(),
        id: &WorkspaceId::try_from("ws-1".to_owned()).unwrap(),
        checkout: Path::new("/work/triage/app"),
        roots: Vec::new(),
        ports: &ports,
        workspace_dir: None,
        grace: Duration::from_secs(5),
        caller: &CallerEnvironment::default(),
        own_command: own.then(|| vec!["/bin/mxv".to_owned(), "phase".to_owned()]),
        urls: ProxyUrls::default(),
        read_starmaps: true,
        origins: Vec::new(),
        native,
    })
}

/// Returns the backends that a plan leaves out on the host `native` for a
/// command that needs `needed`.
fn left(native: Native, needed: &[Backend]) -> Result<Vec<LeftOut>, Unrunnable> {
    let needed = needed.iter().copied().collect();
    with_inputs(native, true, |inputs| left_out(inputs, &needed))
}

#[test]
fn a_host_with_every_program_leaves_nothing_out() {
    assert_eq!(left(Native::default(), &[]), Ok(Vec::new()));
}

#[test]
fn a_refused_backend_that_is_needed_is_the_refusal() {
    let refusal = left(without_redis(), &[Backend::Redis]).unwrap_err();
    assert_eq!(refusal.unit.as_deref(), Some("mxv-redis"));
    assert!(matches!(refusal.kind, UnrunnableKind::HostBinary { .. }));
}

#[test]
fn a_refused_backend_that_is_not_needed_is_left_out_with_its_reason() {
    let left = left(without_redis(), &[Backend::Services, Backend::Postgres]).unwrap();
    let [left] = left.as_slice() else {
        panic!("{left:?}");
    };
    assert_eq!(left.backend, Backend::Redis);
    assert_eq!(
        left.message(),
        "mxv-redis is left out, because this machine cannot start it: no redis here"
    );
}

#[test]
fn a_problem_of_the_manifest_or_of_mxv_is_a_refusal_when_nothing_is_needed() {
    let refusal = with_inputs(without_redis(), false, |inputs| {
        left_out(inputs, &BTreeSet::new())
    })
    .unwrap_err();
    assert_eq!(refusal.kind, UnrunnableKind::Plan);
}

#[test]
fn a_cluster_of_another_major_version_is_left_out() {
    let dir = tempfile::tempdir().unwrap();
    let data = ServiceData::at(dir.path().to_path_buf());
    std::fs::create_dir(data.postgres()).unwrap();
    std::fs::write(data.postgres().join("PG_VERSION"), "17\n").unwrap();
    let native = || Native {
        postgres: Some(Ok(FoundBinary {
            server: HostServer::Postgres,
            program: "postgres",
            path: PathBuf::from("/bin/postgres"),
            version: BinaryVersion::parse("18.1").unwrap(),
            companions: Vec::new(),
        })),
        data: Some(data.clone()),
        ..Native::default()
    };

    let backends: Vec<Backend> = left(native(), &[Backend::Services])
        .unwrap()
        .iter()
        .map(|left| left.backend)
        .collect();

    assert_eq!(backends, [Backend::Postgres]);
    assert_eq!(
        left(native(), &[Backend::Postgres]).unwrap_err().kind,
        UnrunnableKind::ClusterVersion
    );
}

/// Returns the plan of the services alone on the host `native`.
fn services_of(native: Native) -> Built {
    with_inputs(native, true, |inputs| {
        build_services(inputs, &[Backend::Services].into())
    })
    .unwrap()
    .0
}

/// Returns the apps that the provisioning of `built` waits for, and its
/// resources.
fn provisioning(built: &Built) -> (Vec<&str>, serde_json::Value) {
    let app = built.plan.app(&"mxv-provision".parse().unwrap()).unwrap();
    let argument = app.processes[0].run.last().unwrap();
    (
        app.depends.iter().map(phase::AppName::as_str).collect(),
        serde_json::from_str(argument).unwrap(),
    )
}

#[test]
fn the_provisioning_waits_for_the_other_backends_and_names_no_resource_of_the_one_left_out() {
    let without_postgres = Native {
        postgres: Some(Err(BinaryRefusal {
            code: BinaryRefusalCode::Missing,
            program: "postgres",
            message: "no postgres here".to_owned(),
        })),
        ..Native::default()
    };

    let built = services_of(without_postgres);

    let names: Vec<&str> = built
        .plan
        .apps()
        .iter()
        .map(|app| app.name.as_str())
        .collect();
    assert_eq!(names, ["mxv-services", "mxv-redis", "mxv-provision"]);
    let (waits_for, resources) = provisioning(&built);
    assert_eq!(waits_for, ["mxv-services", "mxv-redis"]);
    assert_eq!(resources["postgres"], serde_json::Value::Null);
    assert!(resources["tables"]["inbox"].is_object(), "{resources}");
    let whole = services_of(Native::default());
    assert!(provisioning(&whole).1["postgres"].is_object());
}
