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
use secrecy::ExposeSecret;

use super::{LookedUp, Native};
use crate::disk::service_data::{ServiceData, ServiceSecret};
use crate::host_binary::BinaryRefusalCode;
use crate::manifest::Manifest;
use crate::name::WorkspaceName;
use crate::phase_plan::{
    Built, CallerEnvironment, Inputs, MAIN, Unrunnable, UnrunnableKind, build,
};

mod masked;
mod outdated;

pub(super) const APP: &str = r#"
[service.db]
kind = "postgres"
env = { DATABASE_URL = "{url}" }

[processes.web]
argv = ["web"]
needs = ["db"]
"#;

/// A temporary directory with a checkout `work`, a PATH directory `bin`
/// and the service data `data`.
pub(super) struct Host {
    dir: tempfile::TempDir,
}

impl Host {
    pub(super) fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("work")).unwrap();
        fs::create_dir_all(dir.path().join("bin")).unwrap();
        Self { dir }
    }

    pub(super) fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    /// Writes a fake `postgres` that prints `version` when its environment
    /// holds `MISE_DATA_DIR=/mise`, with `initdb` and `psql` beside it.
    pub(super) fn postgres(&self, version: &str) {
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

    /// Writes a fake program `name` into `bin` that prints `line`.
    pub(super) fn program(&self, name: &str, line: &str) {
        let path = self.path("bin").join(name);
        fs::write(&path, format!("#!/bin/sh\necho '{line}'\n")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// Writes a fake `redis-server` that prints `line` and adds a line to the
    /// file `reads` each time it runs.
    fn counted_redis(&self, line: &str) {
        let path = self.path("bin").join("redis-server");
        let reads = self.path("reads");
        let script = format!(
            "#!/bin/sh\necho read >> '{}'\necho '{line}'\n",
            reads.display()
        );
        fs::write(&path, script).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// Returns how many times the program of [`Host::counted_redis`] ran.
    fn reads(&self) -> usize {
        fs::read_to_string(self.path("reads"))
            .unwrap()
            .lines()
            .count()
    }

    /// Writes a fake `mysqld` whose version line names `server`, with
    /// `mysql` beside it.
    pub(super) fn mysql(&self, server: &str) {
        self.program("mysql", "mysql  Ver 9.7.4 for macos15 on arm64");
        self.program(
            "mysqld",
            &format!("mysqld  Ver {server} for macos15 on arm64 (MySQL Community Server - GPL)"),
        );
    }

    /// Writes a fake `redis-server` of `version`.
    pub(super) fn redis(&self, version: &str) {
        self.program(
            "redis-server",
            &format!("Redis server v={version} sha=00000000:0 malloc=libc bits=64"),
        );
    }

    /// Writes a fake `rustack` of `version`.
    pub(super) fn rustack(&self, version: &str) {
        self.program("rustack", &format!("rustack {version}"));
    }

    /// Writes a fake `mailpit` of `version`.
    pub(super) fn mailpit(&self, version: &str) {
        let path = self.path("bin/mailpit");
        self.program(
            "mailpit",
            &format!(
                "{} v{version} compiled with go1.24.5 on linux/amd64",
                path.display()
            ),
        );
    }

    /// Returns what a plan of `text` needs of this host.
    pub(super) fn native_of(&self, text: &str) -> Native {
        self.native_on(text, "bin")
    }

    /// Returns what a plan of `text` needs of this host when PATH is the
    /// directory `bin` of it.
    fn native_on(&self, text: &str, bin: &str) -> Native {
        let manifest = Manifest::parse(text, Path::new("/repo/mxv.toml")).unwrap();
        LookedUp::default().native(
            &manifest,
            &self.caller_on(bin),
            &self.path("work"),
            Some(self.data()),
        )
    }

    fn caller(&self) -> CallerEnvironment {
        self.caller_on("bin")
    }

    fn caller_on(&self, bin: &str) -> CallerEnvironment {
        CallerEnvironment::from_vars([
            (OsString::from("PATH"), self.path(bin).into_os_string()),
            (
                OsString::from("HOME"),
                self.dir.path().as_os_str().to_owned(),
            ),
            (OsString::from("MISE_DATA_DIR"), OsString::from("/mise")),
        ])
    }

    pub(super) fn data(&self) -> ServiceData {
        ServiceData::at(self.path("data"))
    }

    fn native(&self) -> Native {
        let manifest = Manifest::parse(APP, Path::new("/repo/mxv.toml")).unwrap();
        LookedUp::default().native(
            &manifest,
            &self.caller(),
            &self.path("work"),
            Some(self.data()),
        )
    }
}

fn plan(native: Native) -> Result<Built, Unrunnable> {
    plan_of(APP, native)
}

pub(super) fn plan_of(text: &str, native: Native) -> Result<Built, Unrunnable> {
    plan_from(text, native, &CallerEnvironment::default())
}

/// Returns the plan of `text`, as [`plan_of`] does, with `caller` as the
/// environment that mxv was started with.
pub(super) fn plan_from(
    text: &str,
    native: Native,
    caller: &CallerEnvironment,
) -> Result<Built, Unrunnable> {
    with_inputs(text, native, caller, build)
}

/// Calls `run` with what a plan of `text` on the host `native` is built from.
fn with_inputs<T>(
    text: &str,
    native: Native,
    caller: &CallerEnvironment,
    run: impl FnOnce(&Inputs<'_>) -> T,
) -> T {
    let manifest = Manifest::parse(text, Path::new("/repo/mxv.toml")).unwrap();
    let ports = BTreeMap::from([
        ("mxv-postgres".to_owned(), 41_002),
        ("mxv-redis".to_owned(), 41_003),
        ("mxv-smtp".to_owned(), 41_004),
        ("mxv-smtp-http".to_owned(), 41_005),
        ("mxv-aws".to_owned(), 41_006),
        ("mxv-mysql".to_owned(), 41_007),
    ]);
    let workspace = WorkspaceName::try_from("triage".to_owned()).unwrap();
    let id = WorkspaceId::try_from("ws-1".to_owned()).unwrap();
    run(&Inputs {
        manifest: &manifest,
        workspace: &workspace,
        id: &id,
        checkout: Path::new("/work/triage/app"),
        roots: Vec::new(),
        ports: &ports,
        workspace_dir: None,
        grace: Duration::from_secs(5),
        caller,
        own_command: Some(vec!["/bin/mxv".to_owned(), "phase".to_owned()]),
        urls: crate::phase_plan::ProxyUrls::default(),
        read_starmaps: false,
        origins: Vec::new(),
        native,
    })
}

pub(super) fn app(name: &str) -> AppName {
    AppName::try_from(name.to_owned()).unwrap()
}

/// Returns the variables that `built` resolves for the app `name`.
pub(super) fn resolved(built: &Built, name: &str) -> BTreeMap<String, String> {
    resolved_process(
        built,
        name,
        &ProcessName::try_from(MAIN.to_owned()).unwrap(),
    )
}

/// Returns the variables that `built` resolves for the process `process`
/// of the app `name`, which phase's keeper receives as the process's
/// resolved environment.
pub(super) fn resolved_process(
    built: &Built,
    name: &str,
    process: &ProcessName,
) -> BTreeMap<String, String> {
    let applied = built
        .environment
        .resolve(&app(name), process, Instant::now())
        .unwrap();
    let mut command = Command::new("true");
    command.env_clear();
    applied.apply_as(&mut command, &|name| Some(name.to_owned()));
    command
        .get_envs()
        .filter_map(|(name, value)| Some((name.to_str()?.to_owned(), value?.to_str()?.to_owned())))
        .collect()
}

/// Returns the plan of the main process of the app `name` in `built`,
/// which phase compares with the running process's to decide whether `up`
/// restarts it.
pub(super) fn main_of<'a>(built: &'a Built, name: &str) -> &'a phase::ProcessPlan {
    &built.plan.app(&app(name)).unwrap().processes[0]
}

/// Returns the input `key` of the main process of the app `name`.
pub(super) fn input<'a>(built: &'a Built, name: &str, key: &str) -> &'a str {
    main_of(built, name)
        .inputs
        .get(key)
        .unwrap_or_else(|| panic!("{name} has no input {key}"))
}

pub(super) fn refusal(built: Result<Built, Unrunnable>) -> Unrunnable {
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
    assert_eq!(input(&built, "mxv-postgres", "version"), "18.6");
}

#[test]
fn a_new_postgres_minor_version_at_the_same_path_changes_the_plan_part_of_mxv_postgres() {
    let host = Host::new();
    host.postgres("18.6");
    let before = plan(host.native()).unwrap();
    host.postgres("18.7");
    let after = plan(host.native()).unwrap();
    assert_ne!(
        main_of(&before, "mxv-postgres"),
        main_of(&after, "mxv-postgres")
    );
    assert_eq!(input(&after, "mxv-postgres", "version"), "18.7");
}

#[test]
fn the_same_postgres_version_plans_mxv_postgres_the_same() {
    let host = Host::new();
    host.postgres("18.6");
    let before = plan(host.native()).unwrap();
    let after = plan(host.native()).unwrap();
    assert_eq!(
        before.plan.app(&app("mxv-postgres")),
        after.plan.app(&app("mxv-postgres"))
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
        unrunnable.message.contains("is version \"14.12\""),
        "{}",
        unrunnable.message
    );
}

#[test]
fn a_server_is_looked_up_once_for_each_directory_until_it_is_forgotten() {
    let host = Host::new();
    host.counted_redis("Redis server v=7.2.4 sha=00000000:0 malloc=libc bits=64");
    fs::create_dir_all(host.path("other")).unwrap();
    let manifest = Manifest::parse(CACHE, Path::new("/repo/mxv.toml")).unwrap();
    let looked_up = LookedUp::default();
    // A clone shares what the first one found.
    let clone = looked_up.clone();
    let version = |looked_up: &LookedUp, cwd: &str| {
        let native = looked_up.native(&manifest, &host.caller(), &host.path(cwd), None);
        native.redis.unwrap().unwrap().version.to_string()
    };
    for looked_up in [&looked_up, &clone, &looked_up] {
        assert_eq!(version(looked_up, "work"), "7.2.4");
    }
    assert_eq!(host.reads(), 1);

    version(&looked_up, "other");
    version(&looked_up, "other");
    assert_eq!(host.reads(), 2);

    host.counted_redis("Redis server v=7.4.1 sha=00000000:0 malloc=libc bits=64");
    assert_eq!(version(&looked_up, "work"), "7.2.4");
    clone.forget();
    assert_eq!(version(&looked_up, "work"), "7.4.1");
    assert_eq!(host.reads(), 3);
}

#[test]
fn a_refused_server_is_looked_up_again_for_the_next_plan() {
    let host = Host::new();
    host.counted_redis("no version");
    let manifest = Manifest::parse(CACHE, Path::new("/repo/mxv.toml")).unwrap();
    let looked_up = LookedUp::default();
    let look = || looked_up.native(&manifest, &host.caller(), &host.path("work"), None);
    assert!(matches!(look().redis, Some(Err(_))));

    host.counted_redis("Redis server v=7.2.4 sha=00000000:0 malloc=libc bits=64");
    assert!(matches!(look().redis, Some(Ok(_))));
}

#[test]
fn an_initdb_that_failed_is_asked_again_for_the_next_plan_and_one_that_answered_is_not() {
    let host = Host::new();
    // The first run fails, and each later one names a directory without
    // pgvector.
    host.postgres_with(&format!(
        "[ -e '{first}' ] || {{ : > '{first}'; exit 1; }}\n{shown}",
        first = host.path("first").display(),
        shown = shown(&host.path("share"))
    ));
    let manifest = Manifest::parse(&vector_app(), Path::new("/repo/mxv.toml")).unwrap();
    let looked_up = LookedUp::default();
    let missing = || {
        let native = looked_up.native(&manifest, &host.caller(), &host.path("work"), None);
        assert!(matches!(native.postgres, Some(Ok(_))));
        native.missing_extensions.len()
    };
    assert_eq!([missing(), missing(), missing()], [0, 1, 1]);
    assert_eq!(host.initdb_runs().len(), 2);
}

#[test]
fn another_manifest_with_other_services_or_extensions_is_looked_up_for_itself() {
    let host = Host::new();
    host.redis("7.2.4");
    host.mailpit("1.27.6");
    host.postgres_with(&shown(&host.path("share")));
    let looked_up = LookedUp::default();
    let look = |text: &str| {
        let manifest = Manifest::parse(text, Path::new("/repo/mxv.toml")).unwrap();
        looked_up.native(&manifest, &host.caller(), &host.path("work"), None)
    };
    assert!(look(CACHE).mailpit.is_none());
    let both = look(CACHE_AND_MAIL);
    assert!(matches!(both.redis, Some(Ok(_))));
    assert!(matches!(both.mailpit, Some(Ok(_))));

    assert!(look(APP).missing_extensions.is_empty());
    assert_eq!(look(&vector_app()).missing_extensions.len(), 1);
}

#[test]
fn a_secret_written_between_two_plans_is_seen() {
    let host = Host::new();
    host.postgres("18.6");
    let manifest = Manifest::parse(APP, Path::new("/repo/mxv.toml")).unwrap();
    let looked_up = LookedUp::default();
    let look = || {
        looked_up.native(
            &manifest,
            &host.caller(),
            &host.path("work"),
            Some(host.data()),
        )
    };
    assert!(look().secret.is_none());

    let secret = host.data().ensure_secret().unwrap();
    assert!(look().secret == Some(secret));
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
    let native = LookedUp::default().native(&manifest, &without, &host.path("work"), None);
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
fn a_cluster_whose_pg_version_cannot_be_read_refuses_before_anything_starts() {
    let host = Host::new();
    host.postgres("18.6");
    let file = host.data().postgres().join("PG_VERSION");
    fs::create_dir_all(&file).unwrap();
    let unrunnable = refusal(plan(host.native()));
    assert_eq!(unrunnable.kind, UnrunnableKind::ClusterUnreadable);
    assert_eq!(unrunnable.unit.as_deref(), Some("mxv-postgres"));
    assert!(
        unrunnable.message.contains(&file.display().to_string()),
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
    assert_eq!(web["PGPASSWORD"], secret.password("web").expose_secret());
    assert!(web["DATABASE_URL"].contains(secret.password("web").expose_secret()));
    assert!(!web.keys().any(|name| name.starts_with("AWS_")), "{web:?}");
    let server = resolved(&built, "mxv-postgres");
    assert_eq!(
        server["MXV_POSTGRES_PASSWORD"],
        secret.password("mxv-admin").expose_secret()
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

/// Returns the plan of [`APP`] after its secret was written, with the
/// secret.
fn plan_with_secret(host: &Host) -> (Built, ServiceSecret) {
    let secret = host.data().ensure_secret().unwrap();
    (plan(host.native()).unwrap(), secret)
}

#[test]
fn a_new_secret_changes_the_plan_parts_of_mxv_postgres_mxv_provision_and_each_process_that_needs_postgres()
 {
    let host = Host::new();
    host.postgres("18.6");
    let (before, first) = plan_with_secret(&host);
    fs::remove_file(host.path("data/secret")).unwrap();
    let (after, second) = plan_with_secret(&host);
    for name in ["mxv-postgres", "mxv-provision", "web"] {
        assert_ne!(main_of(&before, name), main_of(&after, name), "{name}");
        let fingerprint = input(&after, name, "secret-fingerprint");
        assert_eq!(fingerprint, second.fingerprint(), "{name}");
        assert_ne!(fingerprint, first.fingerprint(), "{name}");
        assert_ne!(fingerprint, second.hex().expose_secret(), "{name}");
        assert_ne!(fingerprint, second.password(name).expose_secret(), "{name}");
    }
}

#[test]
fn the_same_secret_plans_mxv_postgres_mxv_provision_and_each_process_that_needs_postgres_the_same()
{
    let host = Host::new();
    host.postgres("18.6");
    let (before, _) = plan_with_secret(&host);
    let (after, _) = plan_with_secret(&host);
    for name in ["mxv-postgres", "mxv-provision", "web"] {
        assert_eq!(
            before.plan.app(&app(name)),
            after.plan.app(&app(name)),
            "{name}"
        );
    }
}

#[test]
fn a_process_that_needs_no_postgres_service_has_no_secret_input() {
    let host = Host::new();
    host.postgres("18.6");
    host.data().ensure_secret().unwrap();
    let text = format!("{APP}\n[processes.worker]\nargv = [\"worker\"]\n");
    let built = plan_of(&text, host.native_of(&text)).unwrap();
    assert!(main_of(&built, "worker").inputs.is_empty());
    assert!(
        main_of(&built, "web")
            .inputs
            .contains_key("secret-fingerprint")
    );
}

#[test]
fn turning_createdb_on_changes_the_plan_part_of_mxv_provision() {
    let host = Host::new();
    host.postgres("18.6");
    host.data().ensure_secret().unwrap();
    let on = APP.replace(
        "kind = \"postgres\"\n",
        "kind = \"postgres\"\ncreatedb = true\n",
    );
    let before = plan(host.native()).unwrap();
    let after = plan_of(&on, host.native_of(&on)).unwrap();
    let again = plan_of(&on, host.native_of(&on)).unwrap();
    assert_ne!(
        main_of(&before, "mxv-provision"),
        main_of(&after, "mxv-provision")
    );
    assert_eq!(
        main_of(&after, "mxv-provision"),
        main_of(&again, "mxv-provision")
    );
    for name in ["mxv-postgres", "web"] {
        assert_eq!(main_of(&before, name), main_of(&after, name), "{name}");
    }
}

#[test]
fn a_workspace_that_an_older_mxv_provisioned_with_createdb_is_provisioned_again_and_one_without_it_is_not()
 {
    let host = Host::new();
    host.postgres("18.6");
    host.data().ensure_secret().unwrap();
    let on = APP.replace(
        "kind = \"postgres\"\n",
        "kind = \"postgres\"\ncreatedb = true\n",
    );
    let argument = |text: &str| -> serde_json::Value {
        let built = plan_of(text, host.native_of(text)).unwrap();
        serde_json::from_str(main_of(&built, "mxv-provision").run.last().unwrap()).unwrap()
    };
    // An older mxv wrote every part of this argument but `maintenance`, so
    // the argument, and with it the plan of `mxv-provision`, differs.
    assert_eq!(
        argument(&on)["postgres"]["maintenance"],
        serde_json::json!({ "mxv-task": "db", "web": "db" })
    );
    assert!(argument(APP)["postgres"].get("maintenance").is_none());
}

/// A manifest with the redis services `cache` and `sessions`, the smtp
/// service `mail`, and the process `web`, which needs them.
pub(super) const CACHE_AND_MAIL: &str = r#"
[service.sessions]
kind = "redis"
env = { SESSIONS_URL = "{url}" }

[service.cache]
kind = "redis"
env = { CACHE_URL = "{url}" }

[service.mail]
kind = "smtp"
env = { SMTP_URL = "{url}", MAIL_INBOX = "{inbox_url}" }

[processes.web]
argv = ["web"]
needs = ["cache", "sessions", "mail"]
"#;

/// A manifest with the one redis service `cache`.
const CACHE: &str = "[service.cache]\nkind = \"redis\"\nenv = { CACHE_URL = \"{url}\" }\n";

/// A manifest with the one smtp service `mail`.
const MAIL: &str = "[service.mail]\nkind = \"smtp\"\nenv = { SMTP_URL = \"{url}\" }\n";

/// Returns the code and program of a refusal of a host binary.
pub(super) fn binary_refusal(unrunnable: &Unrunnable) -> (BinaryRefusalCode, &'static str) {
    let UnrunnableKind::HostBinary { code, program } = unrunnable.kind else {
        panic!("not a refusal of a host binary: {:?}", unrunnable.kind);
    };
    (code, program)
}

#[test]
fn up_refuses_a_redis_service_when_no_redis_server_is_on_path_and_names_how_to_install_it() {
    let host = Host::new();
    let unrunnable = refusal(plan_of(CACHE, host.native_of(CACHE)));
    assert_eq!(
        binary_refusal(&unrunnable),
        (BinaryRefusalCode::Missing, "redis-server")
    );
    assert_eq!(unrunnable.unit.as_deref(), Some("mxv-redis"));
    assert!(
        unrunnable.message.contains("brew install redis"),
        "{}",
        unrunnable.message
    );
}

#[test]
fn a_redis_server_on_path_serves_127_0_0_1_without_persistence_and_one_database_per_service() {
    let host = Host::new();
    host.redis("8.10.3");
    host.mailpit("1.27.6");
    let built = plan_of(CACHE_AND_MAIL, host.native_of(CACHE_AND_MAIL)).unwrap();
    let redis = built.plan.app(&app("mxv-redis")).unwrap();
    let program = host.path("bin/redis-server").display().to_string();
    let dir = host.path("data/redis").display().to_string();
    let main = &redis.processes[0];
    assert_eq!(
        main.run,
        [
            program.as_str(),
            "--bind",
            "127.0.0.1",
            "--port",
            "41003",
            "--save",
            "",
            "--appendonly",
            "no",
            "--dir",
            dir.as_str(),
            "--databases",
            "2"
        ]
    );
    assert_eq!(main.stop.signal, StopSignal::Term);
    assert!(matches!(
        &main.ready.as_ref().unwrap().check,
        ProbeCheck::Log { pattern, .. } if pattern == "Ready to accept connections"
    ));
    assert_eq!(input(&built, "mxv-redis", "version"), "8.10.3");
    assert_eq!(input(&built, "mxv-redis", "services"), "cache sessions");
    let web = resolved(&built, "web");
    assert_eq!(web["CACHE_URL"], "redis://127.0.0.1:41003/0");
    assert_eq!(web["SESSIONS_URL"], "redis://127.0.0.1:41003/1");
    assert!(!web.keys().any(|name| name.starts_with("AWS_")), "{web:?}");
    assert_eq!(
        built.plan.app(&app("web")).unwrap().depends,
        [app("mxv-redis"), app("mxv-smtp"), app("mxv-provision")]
    );
}

/// Returns a manifest with the redis services `first` and `cache` and the
/// process `web`, which needs only `cache`.
fn cache_after(first: &str) -> String {
    format!(
        "[service.{first}]\nkind = \"redis\"\n\n{CACHE}\n[processes.web]\nargv = [\"web\"]\nneeds = [\"cache\"]\n"
    )
}

#[test]
fn renaming_a_redis_service_changes_the_plan_parts_of_mxv_redis_and_of_the_process_whose_index_moved()
 {
    let host = Host::new();
    host.redis("8.10.3");
    let before_text = cache_after("zzz");
    let before = plan_of(&before_text, host.native_of(&before_text)).unwrap();
    let after_text = cache_after("aaa");
    let after = plan_of(&after_text, host.native_of(&after_text)).unwrap();
    // The count of services, and so the command, stays the same.
    assert_eq!(
        main_of(&before, "mxv-redis").run,
        main_of(&after, "mxv-redis").run
    );
    assert_ne!(main_of(&before, "mxv-redis"), main_of(&after, "mxv-redis"));
    assert_eq!(input(&after, "mxv-redis", "services"), "aaa cache");
    assert_eq!(input(&before, "web", "redis-index:cache"), "0");
    assert_eq!(input(&after, "web", "redis-index:cache"), "1");
    assert_eq!(
        resolved(&after, "web")["CACHE_URL"],
        "redis://127.0.0.1:41003/1"
    );
}

#[test]
fn the_same_redis_services_and_version_plan_mxv_redis_and_its_processes_the_same() {
    let host = Host::new();
    host.redis("8.10.3");
    let text = cache_after("zzz");
    let before = plan_of(&text, host.native_of(&text)).unwrap();
    let after = plan_of(&text, host.native_of(&text)).unwrap();
    for name in ["mxv-redis", "web"] {
        assert_eq!(
            before.plan.app(&app(name)),
            after.plan.app(&app(name)),
            "{name}"
        );
    }
}

#[test]
fn a_process_that_needs_no_redis_service_has_no_redis_input() {
    let host = Host::new();
    host.redis("8.10.3");
    let text = format!("{CACHE}\n[processes.web]\nargv = [\"web\"]\n");
    let built = plan_of(&text, host.native_of(&text)).unwrap();
    assert!(main_of(&built, "web").inputs.is_empty());
}

#[test]
fn a_new_redis_version_at_the_same_path_changes_the_plan_part_of_mxv_redis() {
    let host = Host::new();
    host.redis("8.10.3");
    let before = plan_of(CACHE, host.native_of(CACHE)).unwrap();
    host.redis("8.10.4");
    let after = plan_of(CACHE, host.native_of(CACHE)).unwrap();
    assert_eq!(
        main_of(&before, "mxv-redis").run,
        main_of(&after, "mxv-redis").run
    );
    assert_ne!(main_of(&before, "mxv-redis"), main_of(&after, "mxv-redis"));
    assert_eq!(input(&after, "mxv-redis", "version"), "8.10.4");
}

#[test]
fn redis_7_0_is_refused_as_too_old() {
    let host = Host::new();
    host.redis("7.0.15");
    let unrunnable = refusal(plan_of(CACHE, host.native_of(CACHE)));
    assert_eq!(
        binary_refusal(&unrunnable),
        (BinaryRefusalCode::TooOld, "redis-server")
    );
    assert!(
        unrunnable.message.contains("is version \"7.0.15\""),
        "{}",
        unrunnable.message
    );
}

#[test]
fn redis_7_2_is_admitted() {
    let host = Host::new();
    host.redis("7.2.0");
    plan_of(CACHE, host.native_of(CACHE)).unwrap();
}

#[test]
fn valkey_7_0_is_refused_and_valkey_7_2_is_admitted() {
    let host = Host::new();
    host.program("valkey-server", "Server v=7.0.0 sha=00000000:0 malloc=libc");
    let unrunnable = refusal(plan_of(CACHE, host.native_of(CACHE)));
    assert_eq!(
        binary_refusal(&unrunnable),
        (BinaryRefusalCode::TooOld, "valkey-server")
    );
    host.program(
        "valkey-server",
        "Valkey server v=7.2.5 sha=00000000:0 malloc=libc",
    );
    let built = plan_of(CACHE, host.native_of(CACHE)).unwrap();
    let program = host.path("bin/valkey-server").display().to_string();
    assert_eq!(
        built.plan.app(&app("mxv-redis")).unwrap().processes[0].run[0],
        program
    );
}

#[test]
fn up_refuses_an_smtp_service_when_no_mailpit_is_on_path_and_names_how_to_install_it() {
    let host = Host::new();
    let unrunnable = refusal(plan_of(MAIL, host.native_of(MAIL)));
    assert_eq!(
        binary_refusal(&unrunnable),
        (BinaryRefusalCode::Missing, "mailpit")
    );
    assert_eq!(unrunnable.unit.as_deref(), Some("mxv-smtp"));
    assert!(
        unrunnable.message.contains("brew install mailpit"),
        "{}",
        unrunnable.message
    );
}

#[test]
fn mailpit_below_1_27_6_is_refused_as_too_old() {
    let host = Host::new();
    host.mailpit("1.27.5");
    let unrunnable = refusal(plan_of(MAIL, host.native_of(MAIL)));
    assert_eq!(
        binary_refusal(&unrunnable),
        (BinaryRefusalCode::TooOld, "mailpit")
    );
}

#[test]
fn mailpit_1_27_6_serves_smtp_and_its_inbox_on_127_0_0_1_and_is_ready_at_readyz() {
    let host = Host::new();
    host.mailpit("1.27.6");
    let built = plan_of(MAIL, host.native_of(MAIL)).unwrap();
    let smtp = built.plan.app(&app("mxv-smtp")).unwrap();
    let program = host.path("bin/mailpit").display().to_string();
    let main = &smtp.processes[0];
    assert_eq!(
        main.run,
        [
            program.as_str(),
            "--smtp",
            "127.0.0.1:41004",
            "--listen",
            "127.0.0.1:41005",
            "--smtp-auth-accept-any",
            "--smtp-auth-allow-insecure",
            "--disable-version-check"
        ]
    );
    let ports: Vec<&str> = smtp.ports.keys().map(|port| port.as_str()).collect();
    assert_eq!(ports, ["mxv-smtp", "mxv-smtp-http"]);
    assert_eq!(
        main.port.as_ref().map(|port| port.as_str()),
        Some("mxv-smtp-http")
    );
    assert!(matches!(
        &main.ready.as_ref().unwrap().check,
        ProbeCheck::Http { path, .. } if path == "/readyz"
    ));
    assert_eq!(main.stop.signal, StopSignal::Term);
    assert_eq!(input(&built, "mxv-smtp", "version"), "1.27.6");
}

#[test]
fn a_new_mailpit_version_at_the_same_path_changes_the_plan_part_of_mxv_smtp() {
    let host = Host::new();
    host.mailpit("1.27.6");
    let before = plan_of(MAIL, host.native_of(MAIL)).unwrap();
    host.mailpit("1.27.7");
    let after = plan_of(MAIL, host.native_of(MAIL)).unwrap();
    assert_eq!(
        main_of(&before, "mxv-smtp").run,
        main_of(&after, "mxv-smtp").run
    );
    assert_ne!(main_of(&before, "mxv-smtp"), main_of(&after, "mxv-smtp"));
    let same = plan_of(MAIL, host.native_of(MAIL)).unwrap();
    assert_eq!(main_of(&after, "mxv-smtp"), main_of(&same, "mxv-smtp"));
}

#[test]
fn a_plan_without_a_host_lookup_stands_in_each_server_at_its_floor() {
    let built = plan_of(CACHE_AND_MAIL, Native::default()).unwrap();
    let names: Vec<&str> = built
        .plan
        .apps()
        .iter()
        .map(|app| app.name.as_str())
        .collect();
    assert_eq!(names, ["mxv-redis", "mxv-smtp", "mxv-provision", "web"]);
    assert_eq!(
        built.plan.app(&app("mxv-redis")).unwrap().processes[0].run[0],
        "/redis-server"
    );
    assert_eq!(
        built.plan.app(&app("mxv-smtp")).unwrap().processes[0].run[0],
        "/mailpit"
    );
    assert_eq!(input(&built, "mxv-redis", "version"), "7.2");
}

pub(super) const OBJECTS: &str = r#"
[service.files]
kind = "s3"
buckets = ["uploads"]

[processes.web]
argv = ["web"]
needs = ["files"]
"#;

/// [`OBJECTS`] with a queue beside the bucket.
const OBJECTS_AND_QUEUE: &str = r#"
[service.files]
kind = "s3"
buckets = ["uploads"]

[service.jobs]
kind = "sqs"
queues.work = {}

[processes.web]
argv = ["web"]
needs = ["files", "jobs"]
"#;

#[test]
fn up_refuses_an_s3_service_when_no_rustack_is_on_path_before_any_unit_starts() {
    let host = Host::new();
    let unrunnable = refusal(plan_of(OBJECTS, host.native_of(OBJECTS)));
    assert_eq!(
        binary_refusal(&unrunnable),
        (BinaryRefusalCode::Missing, "rustack")
    );
    assert_eq!(unrunnable.unit.as_deref(), Some("mxv-aws"));
    assert!(
        unrunnable.message.contains("cargo install rustack-cli"),
        "{}",
        unrunnable.message
    );
}

#[test]
fn rustack_0_12_1_on_path_is_refused_as_too_old_before_any_unit_starts() {
    let host = Host::new();
    host.rustack("0.12.1");
    let unrunnable = refusal(plan_of(OBJECTS, host.native_of(OBJECTS)));
    assert_eq!(
        binary_refusal(&unrunnable),
        (BinaryRefusalCode::TooOld, "rustack")
    );
}

#[test]
fn mxv_aws_runs_the_hosts_rustack_for_all_five_aws_kinds_on_its_ledger_port() {
    let host = Host::new();
    host.rustack("0.12.2");
    let built = plan_of(OBJECTS, host.native_of(OBJECTS)).unwrap();
    let aws = built.plan.app(&app("mxv-aws")).unwrap();
    assert_eq!(aws.runner, phase::RunnerKind::Host);
    let main = &aws.processes[0];
    let program = host.path("bin/rustack").display().to_string();
    assert_eq!(main.run, [program.as_str()]);
    assert_eq!(
        main.port.as_ref().map(|port| port.as_str()),
        Some("mxv-aws")
    );
    assert!(main.publish.is_empty());
    assert!(matches!(
        &main.ready.as_ref().unwrap().check,
        ProbeCheck::Http { path, .. } if path == "/_localstack/health"
    ));
    assert_eq!(main.stop.signal, StopSignal::Term);
    assert_eq!(input(&built, "mxv-aws", "version"), "0.12.2");
    // phase compares inputs and never a password, so the input is what
    // restarts a server that an older mxv started with fewer services.
    assert_eq!(
        input(&built, "mxv-aws", "services"),
        "dynamodb,s3,sqs,kms,ses,sts"
    );
    assert_eq!(
        resolved(&built, "mxv-aws"),
        BTreeMap::from(
            [
                ("GATEWAY_LISTEN", "127.0.0.1:41006"),
                ("SERVICES", "dynamodb,s3,sqs,kms,ses,sts"),
            ]
            .map(|(name, value)| (name.to_owned(), value.to_owned()))
        )
    );
    let web = resolved(&built, "web");
    assert_eq!(web["AWS_ENDPOINT_URL_S3"], "http://127.0.0.1:41006");
}

#[test]
fn adding_sqs_beside_s3_plans_mxv_aws_the_same() {
    let host = Host::new();
    host.rustack("0.12.2");
    let before = plan_of(OBJECTS, host.native_of(OBJECTS)).unwrap();
    let after = plan_of(OBJECTS_AND_QUEUE, host.native_of(OBJECTS_AND_QUEUE)).unwrap();
    assert_eq!(main_of(&before, "mxv-aws"), main_of(&after, "mxv-aws"));
    assert_eq!(resolved(&before, "mxv-aws"), resolved(&after, "mxv-aws"));
}

#[test]
fn adding_sts_beside_s3_plans_mxv_aws_the_same() {
    let host = Host::new();
    host.rustack("0.12.2");
    let with_sts = format!("{OBJECTS}\n[service.tokens]\nkind = \"sts\"\n");
    let before = plan_of(OBJECTS, host.native_of(OBJECTS)).unwrap();
    let after = plan_of(&with_sts, host.native_of(&with_sts)).unwrap();
    assert_eq!(main_of(&before, "mxv-aws"), main_of(&after, "mxv-aws"));
    assert_eq!(resolved(&before, "mxv-aws"), resolved(&after, "mxv-aws"));
}

#[test]
fn a_new_rustack_version_at_the_same_path_changes_the_plan_part_of_mxv_aws() {
    let host = Host::new();
    host.rustack("0.12.2");
    let before = plan_of(OBJECTS, host.native_of(OBJECTS)).unwrap();
    host.rustack("0.13.0");
    let after = plan_of(OBJECTS, host.native_of(OBJECTS)).unwrap();
    assert_eq!(
        main_of(&before, "mxv-aws").run,
        main_of(&after, "mxv-aws").run
    );
    assert_ne!(main_of(&before, "mxv-aws"), main_of(&after, "mxv-aws"));
}

#[test]
fn a_rustack_of_the_same_version_at_another_path_changes_the_plan_part_of_mxv_aws() {
    let host = Host::new();
    host.rustack("0.12.2");
    let before = plan_of(OBJECTS, host.native_of(OBJECTS)).unwrap();
    fs::rename(host.path("bin"), host.path("moved")).unwrap();
    let after = plan_of(OBJECTS, host.native_on(OBJECTS, "moved")).unwrap();
    assert_eq!(input(&before, "mxv-aws", "version"), "0.12.2");
    assert_eq!(input(&after, "mxv-aws", "version"), "0.12.2");
    let program = host.path("moved/rustack").display().to_string();
    assert_eq!(main_of(&after, "mxv-aws").run, [program.as_str()]);
    assert_ne!(main_of(&before, "mxv-aws"), main_of(&after, "mxv-aws"));
}

#[test]
fn a_manifest_with_only_aws_kinds_plans_no_container_app() {
    let built = plan_of(OBJECTS_AND_QUEUE, Native::default()).unwrap();
    assert!(
        built
            .plan
            .apps()
            .iter()
            .all(|app| app.runner == phase::RunnerKind::Host),
        "{:?}",
        built.plan.apps()
    );
    assert_eq!(
        built.plan.app(&app("mxv-aws")).unwrap().processes[0].run[0],
        "/rustack"
    );
    assert_eq!(input(&built, "mxv-aws", "version"), "0.12.2");
}

#[test]
fn a_user_container_still_plans_one() {
    let text = format!("{OBJECTS_AND_QUEUE}\n[containers.cache]\nimage = \"busybox:1.37.0\"\n");
    let built = plan_of(&text, Native::default()).unwrap();
    let containers: Vec<&str> = built
        .plan
        .apps()
        .iter()
        .filter(|app| app.runner == phase::RunnerKind::Container)
        .map(|app| app.name.as_str())
        .collect();
    assert_eq!(containers, ["cache"]);
}

/// A manifest with the mysql service `db` that `web` needs.
pub(super) const SHOP: &str = r#"
[service.db]
kind = "mysql"
env = { DATABASE_URL = "{url}", DATABASE_NAME = "{database}" }

[processes.web]
argv = ["web"]
needs = ["db"]
"#;

#[test]
fn mxv_mysql_runs_mxv_phase_mysql_waits_for_its_ready_line_and_stops_with_term() {
    let host = Host::new();
    host.mysql("9.7.4");
    let secret = host.data().ensure_secret().unwrap();
    let mut native = host.native_of(SHOP);
    native.secret = Some(secret.clone());
    let built = plan_of(SHOP, native).unwrap();
    let names: Vec<&str> = built
        .plan
        .apps()
        .iter()
        .map(|app| app.name.as_str())
        .collect();
    assert_eq!(names, ["mxv-mysql", "mxv-provision", "web"]);
    let main = main_of(&built, "mxv-mysql");
    let program = host.path("bin/mysqld").display().to_string();
    let data = host.path("data").display().to_string();
    assert_eq!(
        main.run,
        [
            "/bin/mxv",
            "phase",
            "mysql",
            program.as_str(),
            data.as_str(),
            "41007"
        ]
    );
    assert_eq!(main.stop.signal, StopSignal::Term);
    assert!(matches!(
        &main.ready.as_ref().unwrap().check,
        ProbeCheck::Log { pattern, .. } if pattern == "ready for connections"
    ));
    assert_eq!(input(&built, "mxv-mysql", "version"), "9.7.4");
    let server = resolved(&built, "mxv-mysql");
    assert_eq!(
        server["MXV_MYSQL_PASSWORD"],
        secret.password("mxv-admin").expose_secret()
    );
    let web = resolved(&built, "web");
    let password = secret.password("web.db");
    assert_eq!(
        web["DATABASE_URL"],
        format!(
            "mysql://web.db:{}@127.0.0.1:41007/db",
            password.expose_secret()
        )
    );
    assert_eq!(web["DATABASE_NAME"], "db");
    assert!(!web.contains_key("MXV_MYSQL_PASSWORD"), "{web:?}");
}

#[test]
fn a_mariadb_mysqld_is_refused_as_the_wrong_server() {
    let host = Host::new();
    host.mysql("11.8.3-MariaDB");
    let unrunnable = refusal(plan_of(SHOP, host.native_of(SHOP)));
    assert_eq!(
        binary_refusal(&unrunnable),
        (BinaryRefusalCode::WrongServer, "mysqld")
    );
    assert_eq!(unrunnable.unit.as_deref(), Some("mxv-mysql"));
}

#[test]
fn a_mysql_socket_path_over_103_bytes_refuses_before_anything_starts() {
    let host = Host::new();
    host.mysql("9.7.4");
    let mut native = host.native_of(SHOP);
    native.data = Some(ServiceData::at(PathBuf::from("/").join("d".repeat(100))));
    let unrunnable = refusal(plan_of(SHOP, native));
    assert_eq!(unrunnable.kind, UnrunnableKind::MysqlSocketPath);
    assert_eq!(unrunnable.unit.as_deref(), Some("mxv-mysql"));
}

/// Returns [`APP`] whose service `db` names pgvector.
fn vector_app() -> String {
    APP.replace(
        "kind = \"postgres\"\n",
        "kind = \"postgres\"\nextensions = [\"vector\"]\n",
    )
}

/// What the fake `initdb` prints before it exits with 0.
fn shown(share: &Path) -> String {
    format!(
        "echo 'The files belonging to this database system'\necho 'share_path=/wrong'\nprintf 'VERSION=18.6\\nshare_path=%s\\nPGPATH=/bin\\n' '{}' >&2",
        share.display()
    )
}

impl Host {
    /// Writes a fake `postgres` 18.6 whose `initdb` appends its directory
    /// and arguments to `initdb.txt` and then runs `body`, when it has the
    /// variables that host processes receive.
    fn postgres_with(&self, body: &str) {
        self.postgres("18.6");
        let script = format!(
            "#!/bin/sh\n[ \"$MISE_DATA_DIR\" = /mise ] || exit 1\necho \"$PWD $*\" >> '{}'\n{body}\n",
            self.path("initdb.txt").display()
        );
        fs::write(self.path("bin/initdb"), script).unwrap();
    }

    /// Returns the lines that the fake `initdb` saved, one for each run.
    fn initdb_runs(&self) -> Vec<String> {
        fs::read_to_string(self.path("initdb.txt"))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    /// Returns the plan of `text` on this host.
    fn planned(&self, text: &str) -> Result<Built, Unrunnable> {
        plan_of(text, self.native_of(text))
    }
}

#[test]
fn an_extension_that_the_postgres_on_path_has_plans() {
    let host = Host::new();
    let share = host.path("share dir");
    host.postgres_with(&shown(&share));
    fs::create_dir_all(share.join("extension")).unwrap();
    fs::write(share.join("extension/vector.control"), "").unwrap();

    assert!(host.planned(&vector_app()).is_ok());

    let work = host.path("work").canonicalize().unwrap();
    assert_eq!(
        host.initdb_runs(),
        [format!(
            "{} --show -D /dev/null/mxv --no-locale",
            work.display()
        )]
    );
}

#[test]
fn an_extension_that_the_postgres_on_path_lacks_is_refused_and_names_every_service() {
    let host = Host::new();
    let share = host.path("share");
    host.postgres_with(&shown(&share));

    let one = refusal(host.planned(&vector_app()));

    let lacks = format!(
        "and the PostgreSQL \"18.6\" at \"{}\" does not have it: \"{}\" does not exist; for Homebrew's postgresql@18 or postgresql@19, install it with `brew install pgvector`; for any other PostgreSQL, such as one from mise, build pgvector from its source with PG_CONFIG set to the pg_config of that PostgreSQL",
        host.path("bin/postgres").display(),
        share.join("extension/vector.control").display()
    );
    assert_eq!(one.kind, UnrunnableKind::ExtensionMissing);
    assert_eq!(one.unit.as_deref(), Some("mxv-postgres"));
    assert_eq!(
        one.message,
        format!("the postgres service `db` names the extension `vector`, {lacks}")
    );

    let service = "kind = \"postgres\"\nextensions = [\"vector\"]\n";
    let three = format!(
        "{}[service.audit]\n{service}[service.log]\n{service}[service.plain]\nkind = \"postgres\"\n",
        vector_app()
    );
    assert_eq!(
        refusal(host.planned(&three)).message,
        format!(
            "the postgres services `audit`, `db` and `log` name the extension `vector`, {lacks}"
        )
    );
}

#[test]
fn a_share_path_with_a_control_character_is_escaped_in_the_refusal() {
    let host = Host::new();
    host.postgres_with("printf 'share_path=/tmp/no\\033[2J\\n' >&2");

    let message = refusal(host.planned(&vector_app())).message;

    assert!(!message.contains('\u{1b}'), "{message:?}");
    assert!(message.contains("does not have it"), "{message}");
}

#[test]
fn a_lookup_that_fails_refuses_nothing() {
    let missing = "printf 'share_path=/tmp/mxv-no-such-share\\n' >&2";
    for body in [
        "exit 1",
        &format!("{missing}; exit 1"),
        "exit 0",
        "echo 'share_path=/tmp/mxv-no-such-share'",
        "echo 'share_path=' >&2",
        "echo 'share_path=share' >&2",
        &format!("{missing}; exec sleep 20"),
    ] {
        let host = Host::new();
        host.postgres_with(body);
        assert!(host.planned(&vector_app()).is_ok(), "{body}");
        assert_eq!(host.initdb_runs().len(), 1, "{body}");
    }
}

#[test]
fn a_manifest_that_names_no_extension_runs_no_initdb() {
    let host = Host::new();
    host.postgres_with("exit 1");
    let empty = APP.replace(
        "kind = \"postgres\"\n",
        "kind = \"postgres\"\nextensions = []\n",
    );
    for text in [APP, &empty] {
        assert!(host.planned(text).is_ok());
    }
    assert_eq!(host.initdb_runs(), [""; 0]);
}

#[test]
fn a_cluster_of_another_major_version_is_refused_before_a_missing_extension() {
    let host = Host::new();
    host.postgres_with(&shown(&host.path("share")));
    let cluster = host.data().postgres();
    fs::create_dir_all(&cluster).unwrap();
    fs::write(cluster.join("PG_VERSION"), "17\n").unwrap();
    assert_eq!(
        refusal(host.planned(&vector_app())).kind,
        UnrunnableKind::ClusterVersion
    );
}

#[test]
fn adding_an_extension_changes_the_plan_part_of_mxv_provision_and_not_of_mxv_postgres() {
    let host = Host::new();
    host.postgres_with("exit 1");
    host.data().ensure_secret().unwrap();
    let before = host.planned(APP).unwrap();
    let after = host.planned(&vector_app()).unwrap();
    let again = host.planned(&vector_app()).unwrap();
    let empty = APP.replace(
        "kind = \"postgres\"\n",
        "kind = \"postgres\"\nextensions = []\n",
    );
    let empty = host.planned(&empty).unwrap();
    let provision = |built| main_of(built, "mxv-provision").clone();
    assert_ne!(provision(&before), provision(&after));
    assert_eq!(provision(&after), provision(&again));
    assert_eq!(provision(&before), provision(&empty));
    // phase takes the digest of the whole plan.
    assert_eq!(before.plan, empty.plan);
    for name in ["mxv-postgres", "web"] {
        assert_eq!(main_of(&before, name), main_of(&after, name), "{name}");
    }
}

#[test]
fn naming_a_collation_changes_the_plan_part_of_mxv_provision_and_not_of_mxv_postgres() {
    let host = Host::new();
    host.postgres("18.6");
    host.data().ensure_secret().unwrap();
    let named = APP.replace(
        "kind = \"postgres\"\n",
        "kind = \"postgres\"\ncollation = \"en_US.UTF-8\"\n",
    );
    let before = host.planned(APP).unwrap();
    let after = host.planned(&named).unwrap();
    let again = host.planned(&named).unwrap();
    let provision = |built| main_of(built, "mxv-provision").clone();
    assert_ne!(provision(&before), provision(&after));
    assert_eq!(provision(&after), provision(&again));
    for name in ["mxv-postgres", "web"] {
        assert_eq!(main_of(&before, name), main_of(&after, name), "{name}");
    }
}

/// A manifest that every mxv since the mysql kind takes, with a process
/// for the native kinds, one for an AWS kind and one for both.
const NEEDS: &str = r#"
[service.db]
kind = "postgres"
env = { DATABASE_URL = "{url}" }

[service.cache]
kind = "redis"
env = { CACHE_URL = "{url}" }

[service.files]
kind = "s3"
buckets = ["inbox-mail"]
env = { FILES_BUCKET = "{bucket.inbox-mail}" }

[processes.web]
argv = ["web"]
env = { RUST_LOG = "debug" }
needs = ["db", "cache"]

[processes.worker]
argv = ["worker"]
needs = ["files"]

[processes.both]
argv = ["both"]
needs = ["db", "files"]
"#;

#[test]
fn the_plan_and_the_variables_of_a_manifest_with_needs_and_so_their_digests_are_unchanged() {
    let built = plan_of(NEEDS, Native::default()).unwrap();
    let variables: BTreeMap<&str, BTreeMap<String, String>> = ["web", "worker", "both"]
        .into_iter()
        .map(|name| (name, resolved(&built, name)))
        .collect();

    // The file holds what mxv built for this manifest while a process with
    // `needs` could set no `AWS_` variable. phase restarts a unit when the
    // digest of its plan or of its variables changes, so equal bytes mean
    // that an upgrade restarts nothing. Only the `services` input of
    // `mxv-aws` came later, and it restarts that server once.
    assert_eq!(
        format!(
            "{}\n{}",
            serde_json::to_string(&built.plan).unwrap(),
            serde_json::to_string(&variables).unwrap()
        ),
        include_str!("needs-plan.json").trim_end(),
    );
}

#[test]
fn a_process_that_needs_only_native_services_receives_its_own_aws_region_and_no_other_aws_variable()
{
    let own = NEEDS.replace(
        "RUST_LOG = \"debug\"",
        "RUST_LOG = \"debug\", AWS_REGION = \"eu-west-2\"",
    );
    let built = plan_of(&own, Native::default()).unwrap();
    let aws: Vec<(String, String)> = resolved(&built, "web")
        .into_iter()
        .filter(|(name, _)| name.starts_with("AWS_"))
        .collect();
    assert_eq!(aws, [("AWS_REGION".to_owned(), "eu-west-2".to_owned())]);
    for name in ["worker", "both"] {
        assert_eq!(resolved(&built, name)["AWS_REGION"], "us-east-1", "{name}");
    }
}

/// Returns the values that phase compares for the app `name` of `built`, by
/// variable name, after it checked that the plan names exactly these.
fn compared(built: &Built, name: &str) -> BTreeMap<String, String> {
    let app = AppName::try_from(name.to_owned()).unwrap();
    let applied = built
        .environment
        .resolve_compared(
            &app,
            &ProcessName::try_from(MAIN.to_owned()).unwrap(),
            Instant::now(),
        )
        .unwrap();
    let values: BTreeMap<String, String> = applied
        .names()
        .into_iter()
        .map(|name| {
            let mut value = Vec::new();
            applied.write_value(&name, &mut value).unwrap();
            (name, String::from_utf8(value).unwrap())
        })
        .collect();
    let process = &built.plan.app(&app).unwrap().processes[0];
    assert!(process.compared.iter().eq(values.keys()), "{process:?}");
    values
}

/// A manifest with a process for each way in which a database's password
/// reaches a process: libpq's `PGPASSWORD`, a postgres URL and a mysql URL.
const PASSWORDS: &str = r#"
[service.db]
kind = "postgres"
env = { DATABASE_URL = "{url}" }

[service.shop]
kind = "mysql"
env = { SHOP_URL = "{url}" }

[processes.web]
argv = ["web"]
needs = ["db"]

[processes.till]
argv = ["till"]
needs = ["shop"]

[processes.both]
argv = ["both"]
needs = ["db", "shop"]
"#;

/// Returns what a plan needs of a host that was not looked at, with the
/// workspace secret whose 32 bytes are each `byte` in hexadecimal.
fn with_secret(byte: &str) -> Native {
    let secret = ServiceSecret::from_hex(&byte.repeat(32));
    assert!(secret.is_some());
    Native {
        secret,
        ..Native::default()
    }
}

#[test]
fn a_postgres_or_mysql_password_never_reaches_the_compared_values() {
    let built = ["11", "22"].map(|byte| plan_of(PASSWORDS, with_secret(byte)).unwrap());
    let [first, second] = &built;

    for (name, variables) in [
        ("web", vec!["PGPASSWORD", "DATABASE_URL"]),
        ("till", vec!["SHOP_URL"]),
        ("both", vec!["PGPASSWORD", "DATABASE_URL", "SHOP_URL"]),
    ] {
        for variable in variables {
            // The process receives another password with each secret.
            assert_ne!(
                resolved(first, name)[variable],
                resolved(second, name)[variable],
                "{name} {variable}"
            );
            let value = &compared(first, name)[variable];
            assert!(value.contains("<password>"), "{name} {variable}: {value}");
        }
        assert_eq!(compared(first, name), compared(second, name), "{name}");
        // A new secret still restarts the process, through its plan.
        assert_ne!(main_of(first, name), main_of(second, name), "{name}");
    }
}

#[test]
fn a_services_address_and_the_aws_variables_that_mxv_sets_are_compared() {
    let built = plan_of(NEEDS, Native::default()).unwrap();

    let web = compared(&built, "web");
    assert_eq!(web["CACHE_URL"], resolved(&built, "web")["CACHE_URL"]);
    assert_eq!(web["PGPORT"], "41002");
    let worker = compared(&built, "worker");
    assert_eq!(worker, resolved(&built, "worker"));
    assert_eq!(worker["AWS_REGION"], "us-east-1");
}

#[test]
fn no_app_of_mxvs_own_compares_a_value() {
    let built = plan_of(PASSWORDS, with_secret("11")).unwrap();
    for app in built.plan.apps() {
        if app.name.as_str().starts_with("mxv-") {
            assert!(compared(&built, app.name.as_str()).is_empty(), "{app:?}");
        }
    }
}
