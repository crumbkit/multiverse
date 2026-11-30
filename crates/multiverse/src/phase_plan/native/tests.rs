#![expect(
    clippy::disallowed_methods,
    reason = "the tests write fake PostgreSQL programs, plant a cluster's version file and read the real clock"
)]

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use phase::{AppName, EnvironmentSource as _, ProbeCheck, ProcessName, StopSignal, WorkspaceId};

use super::Native;
use crate::disk::service_data::{ServiceData, ServiceSecret};
use crate::host_binary::BinaryRefusalCode;
use crate::manifest::Manifest;
use crate::name::WorkspaceName;
use crate::phase_plan::{
    Built, CallerEnvironment, Inputs, MAIN, Unrunnable, UnrunnableKind, build,
};

const APP: &str = r#"
[service.db]
kind = "postgres"
env = { DATABASE_URL = "{url}" }

[processes.web]
argv = ["web"]
needs = ["db"]
"#;

/// A temporary directory with a checkout `work`, a PATH directory `bin`
/// and the service data `data`.
struct Host {
    dir: tempfile::TempDir,
}

impl Host {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("work")).unwrap();
        fs::create_dir_all(dir.path().join("bin")).unwrap();
        Self { dir }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    /// Writes a fake `postgres` that prints `version` when its environment
    /// holds `MISE_DATA_DIR=/mise`, with `initdb` and `psql` beside it.
    fn postgres(&self, version: &str) {
        for (name, body) in [
            ("initdb", "exit 0".to_owned()),
            ("psql", "exit 0".to_owned()),
            (
                "postgres",
                format!(
                    "[ \"$MISE_DATA_DIR\" = /mise ] || exit 1\necho 'postgres (PostgreSQL) {version}'"
                ),
            ),
        ] {
            let path = self.path("bin").join(name);
            fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        }
    }

    fn caller(&self) -> CallerEnvironment {
        CallerEnvironment::from_vars([
            (OsString::from("PATH"), self.path("bin").into_os_string()),
            (
                OsString::from("HOME"),
                self.dir.path().as_os_str().to_owned(),
            ),
            (OsString::from("MISE_DATA_DIR"), OsString::from("/mise")),
        ])
    }

    fn data(&self) -> ServiceData {
        ServiceData::at(self.path("data"))
    }

    fn native(&self) -> Native {
        let manifest = Manifest::parse(APP, Path::new("/repo/mxv.toml")).unwrap();
        Native::of(
            &manifest,
            &self.caller(),
            &self.path("work"),
            Some(self.data()),
        )
    }
}

fn plan(native: Native) -> Result<Built, Unrunnable> {
    let manifest = Manifest::parse(APP, Path::new("/repo/mxv.toml")).unwrap();
    let ports = BTreeMap::from([("mxv-postgres".to_owned(), 41_002)]);
    let workspace = WorkspaceName::try_from("triage".to_owned()).unwrap();
    let id = WorkspaceId::try_from("ws-1".to_owned()).unwrap();
    build(&Inputs {
        manifest: &manifest,
        workspace: &workspace,
        id: &id,
        checkout: Path::new("/work/triage/app"),
        roots: Vec::new(),
        ports: &ports,
        workspace_dir: None,
        grace: Duration::from_secs(5),
        caller: &CallerEnvironment::default(),
        own_command: Some(vec!["/bin/mxv".to_owned(), "phase".to_owned()]),
        urls: crate::phase_plan::ProxyUrls::default(),
        read_starmaps: false,
        origins: Vec::new(),
        native,
    })
}

fn app(name: &str) -> AppName {
    AppName::try_from(name.to_owned()).unwrap()
}

/// Returns the variables that `built` resolves for the app `name`.
fn resolved(built: &Built, name: &str) -> BTreeMap<String, String> {
    let applied = built
        .environment
        .resolve(
            &app(name),
            &ProcessName::try_from(MAIN.to_owned()).unwrap(),
            Instant::now(),
        )
        .unwrap();
    let mut command = Command::new("true");
    command.env_clear();
    applied.apply_as(&mut command, &|name| Some(name.to_owned()));
    command
        .get_envs()
        .filter_map(|(name, value)| Some((name.to_str()?.to_owned(), value?.to_str()?.to_owned())))
        .collect()
}

fn refusal(built: Result<Built, Unrunnable>) -> Unrunnable {
    match built {
        Ok(_) => panic!("the plan was built"),
        Err(unrunnable) => unrunnable,
    }
}

#[test]
fn up_refuses_a_postgres_service_when_no_postgres_is_on_path_and_names_how_to_install_it() {
    let host = Host::new();
    let unrunnable = refusal(plan(host.native()));
    assert_eq!(
        unrunnable.kind,
        UnrunnableKind::HostBinary {
            code: BinaryRefusalCode::Missing,
            program: "postgres"
        }
    );
    assert_eq!(unrunnable.unit.as_deref(), Some("mxv-postgres"));
    assert!(
        unrunnable.message.contains("brew install postgresql@18"),
        "{}",
        unrunnable.message
    );
}

#[test]
fn a_postgres_on_path_is_recorded_with_its_absolute_path_and_version() {
    let host = Host::new();
    host.postgres("18.6");
    let built = plan(host.native()).unwrap();
    let postgres = built.plan.app(&app("mxv-postgres")).unwrap();
    let program = host.path("bin/postgres").display().to_string();
    let data = host.path("data").display().to_string();
    assert_eq!(
        postgres.processes[0].run,
        [
            "/bin/mxv",
            "phase",
            "postgres",
            program.as_str(),
            data.as_str(),
            "41002",
            "18"
        ]
    );
    assert_eq!(
        resolved(&built, "mxv-postgres")["MXV_POSTGRES_VERSION"],
        "18.6"
    );
}

#[test]
fn postgres_14_is_refused_as_too_old() {
    let host = Host::new();
    host.postgres("14.12");
    let unrunnable = refusal(plan(host.native()));
    assert!(matches!(
        unrunnable.kind,
        UnrunnableKind::HostBinary {
            code: BinaryRefusalCode::TooOld,
            ..
        }
    ));
    assert!(
        unrunnable.message.contains("is version 14.12"),
        "{}",
        unrunnable.message
    );
}

#[test]
fn postgres_15_is_admitted() {
    let host = Host::new();
    host.postgres("15.0");
    plan(host.native()).unwrap();
}

#[test]
fn the_version_is_read_with_the_variables_that_host_processes_receive() {
    let host = Host::new();
    host.postgres("18.6");
    let manifest = Manifest::parse(APP, Path::new("/repo/mxv.toml")).unwrap();
    let without =
        CallerEnvironment::from_vars([(OsString::from("PATH"), host.path("bin").into_os_string())]);
    let native = Native::of(&manifest, &without, &host.path("work"), None);
    assert!(
        matches!(native.postgres, Some(Err(_))),
        "{:?}",
        native.postgres
    );
}

#[test]
fn a_cluster_of_another_major_version_refuses_before_anything_starts() {
    let host = Host::new();
    host.postgres("18.6");
    fs::create_dir_all(host.data().postgres()).unwrap();
    fs::write(host.data().postgres().join("PG_VERSION"), "17\n").unwrap();
    let unrunnable = refusal(plan(host.native()));
    assert_eq!(unrunnable.kind, UnrunnableKind::ClusterVersion);
    assert!(
        unrunnable.message.contains("PostgreSQL 17"),
        "{}",
        unrunnable.message
    );
}

#[test]
fn a_cluster_of_the_same_major_plans() {
    let host = Host::new();
    host.postgres("18.6");
    fs::create_dir_all(host.data().postgres()).unwrap();
    fs::write(host.data().postgres().join("PG_VERSION"), "18\n").unwrap();
    plan(host.native()).unwrap();
}

#[test]
fn mxv_postgres_starts_before_the_provisioning_waits_for_postgres_and_stops_with_int() {
    let built = plan(Native::default()).unwrap();
    let names: Vec<&str> = built
        .plan
        .apps()
        .iter()
        .map(|app| app.name.as_str())
        .collect();
    assert_eq!(names, ["mxv-postgres", "mxv-provision", "web"]);
    let postgres = built.plan.app(&app("mxv-postgres")).unwrap();
    let main = &postgres.processes[0];
    assert_eq!(main.stop.signal, StopSignal::Int);
    assert!(matches!(
        &main.ready.as_ref().unwrap().check,
        ProbeCheck::Log { pattern, .. } if pattern == "database system is ready to accept connections"
    ));
    let web = built.plan.app(&app("web")).unwrap();
    assert_eq!(web.depends, [app("mxv-postgres"), app("mxv-provision")]);
}

#[test]
fn each_process_receives_its_own_password_and_the_provisioning_and_server_receive_theirs() {
    let host = Host::new();
    host.postgres("18.6");
    let secret = host.data().ensure_secret().unwrap();
    let mut native = host.native();
    native.secret = Some(secret.clone());
    let built = plan(native).unwrap();
    let web = resolved(&built, "web");
    assert_eq!(web["PGUSER"], "web");
    assert_eq!(web["PGPASSWORD"], secret.password("web").reveal());
    assert!(web["DATABASE_URL"].contains(secret.password("web").reveal()));
    assert!(!web.keys().any(|name| name.starts_with("AWS_")), "{web:?}");
    let server = resolved(&built, "mxv-postgres");
    assert_eq!(
        server["MXV_POSTGRES_PASSWORD"],
        secret.password("mxv-admin").reveal()
    );
    let provision = resolved(&built, "mxv-provision");
    assert_eq!(
        ServiceSecret::from_hex(&provision["MXV_SERVICES_SECRET"]),
        Some(secret)
    );
    let argument = built.plan.app(&app("mxv-provision")).unwrap().processes[0]
        .run
        .last()
        .unwrap()
        .clone();
    assert!(!argument.contains(&web["PGPASSWORD"]), "{argument}");
}
