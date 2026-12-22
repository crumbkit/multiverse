//! The host apps of a manifest's native services, which run servers from
//! the host's PATH: `mxv-postgres`, which runs mxv as `mxv phase postgres`
//! with the host's `postgres`, the workspace's service data and its port,
//! `mxv-redis`, which runs the host's `redis-server` or `valkey-server`,
//! `mxv-smtp`, which runs the host's `mailpit`, and `mxv-aws`, which runs
//! the host's `rustack` for every s3, sqs, kms and ses service.
//!
//! Each server is looked up while the plan is built, before any unit
//! starts, with the PATH and the other variables that host processes
//! receive, in the checkout's directory, so a version manager such as mise
//! picks the checkout's version. A server that is missing or older than its
//! floor makes the plan unrunnable with its code. The plan names the
//! server's absolute path in the app's command and its version in the
//! inputs of the app's process, which phase compares with the running
//! process's, so a server that moves or changes version restarts the app
//! at the next `up`, also when `brew upgrade` keeps its path.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use phase::{AppPlan, Probe, ProbeCheck, ProcessPlan, RunnerKind, Source, StopSignal};
use secrecy::ExposeSecret;

use super::services::{BACKEND_READY_TIMEOUT, Planned, own_command};
use super::{
    CallerEnvironment, Inputs, Unrunnable, UnrunnableKind, app_name, app_ports, main_process,
    port_name,
};
use crate::disk::service_data::{ServiceData, ServiceSecret};
use crate::host_binary::{self, BinaryRefusal, BinaryVersion, FoundBinary, HostServer};
use crate::manifest::Manifest;
use crate::redacted::Redacted;
use crate::service::native::postgres::{
    self, ClusterError, ClusterState, PASSWORD_VARIABLE, POSTGRES_APP, READY_LINE, SUPERUSER,
};
use crate::service::native::{redis, smtp};
use crate::service::{Backend, HOST, REDIS_APP, SMTP_APP, ServiceKind};

mod aws;
mod mysql;
#[cfg(test)]
mod tests;

pub(super) use aws::aws_app;
pub(super) use mysql::mysql_app;
pub(crate) use mysql::mysql_client;

/// The word that follows the own command on the command line of
/// [`POSTGRES_APP`].
const POSTGRES_WORD: &str = "postgres";

/// The input of a server's app that holds the server's version.
const VERSION_INPUT: &str = "version";

/// The input that holds the fingerprint of the workspace's secret, in
/// [`POSTGRES_APP`], `mxv-mysql`, [`crate::service::PROVISION_APP`] and
/// each process that needs a postgres or mysql service.
const SECRET_INPUT: &str = "secret-fingerprint";

/// The input of [`REDIS_APP`] that holds the redis services in index
/// order.
const SERVICES_INPUT: &str = "services";

/// A server that the plan looked up on PATH, or why it was refused.
type Lookup = Option<Result<FoundBinary, BinaryRefusal>>;

/// What a plan knows of the host's servers and the workspace's service
/// data. A plan built without them, such as the check of one manifest
/// file, stands in each server at `/<program>`, such as `/postgres`, of
/// the oldest version mxv drives, and gives no password.
#[derive(Clone, Debug, Default)]
pub(crate) struct Native {
    /// The `postgres` found on PATH or why it was refused, or `None` when
    /// the plan did not look.
    pub(crate) postgres: Lookup,
    /// The `redis-server` or `valkey-server` found on PATH or why it was
    /// refused, or `None` when the plan did not look.
    pub(crate) redis: Lookup,
    /// The `mailpit` found on PATH or why it was refused, or `None` when
    /// the plan did not look.
    pub(crate) mailpit: Lookup,
    /// The `rustack` found on PATH or why it was refused, or `None` when
    /// the plan did not look.
    pub(crate) rustack: Lookup,
    /// The `mysqld` found on PATH or why it was refused, or `None` when
    /// the plan did not look.
    pub(crate) mysql: Lookup,
    /// The workspace's service data, or `None` without a workspace.
    pub(crate) data: Option<ServiceData>,
    /// The workspace's secret, or `None` before its first `up`.
    pub(crate) secret: Option<ServiceSecret>,
}

impl Native {
    /// Returns what a plan of `manifest` needs of the host and the service
    /// data `data`: each server that its services need, looked up with the
    /// environment of `caller` in `cwd`, and the secret that `data` holds.
    pub(crate) fn of(
        manifest: &Manifest,
        caller: &CallerEnvironment,
        cwd: &Path,
        data: Option<ServiceData>,
    ) -> Self {
        let backends = manifest.backends();
        let env: Vec<(String, String)> = caller
            .inherited()
            .into_iter()
            .chain(
                caller
                    .passed()
                    .map(|(name, value)| (name.clone(), value.expose_secret().to_owned())),
            )
            .collect();
        let look = |backend: Backend| -> Lookup {
            let server = backend.server()?;
            backends
                .contains(&backend)
                .then(|| host_binary::find_in(server, &caller.path_dirs(), Some(&env), cwd))
        };
        let needs_secret = backends.iter().any(Backend::has_secret);
        let secret = data
            .as_ref()
            .filter(|_| needs_secret)
            .and_then(|data| data.secret().ok().flatten());
        Self {
            postgres: look(Backend::Postgres),
            redis: look(Backend::Redis),
            mailpit: look(Backend::Smtp),
            rustack: look(Backend::Rustack),
            mysql: look(Backend::Mysql),
            data,
            secret,
        }
    }
}

/// Returns the major number of `version`, such as 18 for `18.6`.
fn major(version: &BinaryVersion) -> u32 {
    let text = version.to_string();
    let digits: String = text.chars().take_while(char::is_ascii_digit).collect();
    digits.parse().unwrap_or_default()
}

/// Returns the program of `server` that the app `app` runs: the one that
/// `lookup` found on PATH, or a stand-in at `/<program>` of the server's
/// floor when the plan did not look.
///
/// # Errors
///
/// Returns [`Unrunnable`] of [`UnrunnableKind::HostBinary`] when the
/// lookup refused the server.
fn binary(
    lookup: &Lookup,
    server: HostServer,
    app: &str,
) -> Result<(PathBuf, BinaryVersion), Unrunnable> {
    match lookup {
        Some(Ok(found)) => Ok((found.path.clone(), found.version.clone())),
        Some(Err(refusal)) => Err(Unrunnable {
            kind: UnrunnableKind::HostBinary {
                code: refusal.code,
                program: refusal.program,
            },
            unit: Some(app.to_owned()),
            message: refusal.message.clone(),
        }),
        None => Ok((
            PathBuf::from(format!("/{}", server.program())),
            server.floor(),
        )),
    }
}

/// Returns the host app [`POSTGRES_APP`], which runs `mxv phase postgres`
/// with the server's path, the service data's directory, the port and the
/// server's major version. It is ready once PostgreSQL writes that it
/// accepts connections, and stops with SIGINT, PostgreSQL's fast shutdown.
/// It receives the superuser's password, and its process's inputs hold the
/// server's version.
///
/// # Errors
///
/// Returns [`Unrunnable`] when the server was refused, the cluster was made
/// by another major version or its version cannot be read, or the
/// workspace holds no port for the app.
pub(super) fn postgres_app(inputs: &Inputs<'_>) -> Result<Planned, Unrunnable> {
    let (program, version) = binary(&inputs.native.postgres, HostServer::Postgres, POSTGRES_APP)?;
    let major = major(&version);
    let data = inputs.native.data.as_ref();
    if let Some(data) = data {
        let refusal = match postgres::cluster_state(&data.postgres()) {
            ClusterState::Major(cluster) if cluster != major.to_string() => Some((
                UnrunnableKind::ClusterVersion,
                ClusterError::Version {
                    dir: data.postgres(),
                    cluster,
                    server: major,
                },
            )),
            ClusterState::Unreadable(error) => Some((UnrunnableKind::ClusterUnreadable, error)),
            ClusterState::Major(_) | ClusterState::Absent => None,
        };
        if let Some((kind, refusal)) = refusal {
            return Err(Unrunnable {
                kind,
                unit: Some(POSTGRES_APP.to_owned()),
                message: refusal.to_string(),
            });
        }
    }
    let ledger = ServiceKind::Postgres.port();
    let port = inputs.ports.get(ledger).copied().unwrap_or_default();
    let dir = data.map_or_else(
        || PathBuf::from("/services"),
        |data| data.dir().to_path_buf(),
    );
    let arguments = [
        program.display().to_string(),
        dir.display().to_string(),
        port.to_string(),
        major.to_string(),
    ];
    let run = own_command(inputs, POSTGRES_APP, POSTGRES_WORD, arguments)?;
    let mut plan = AppPlan::new(
        app_name(POSTGRES_APP)?,
        RunnerKind::Host,
        Source::checkout(inputs.checkout.to_path_buf(), None),
    );
    plan.ports = app_ports(inputs, POSTGRES_APP, [ledger])?;
    let vars: Vec<(String, Redacted)> = inputs
        .native
        .secret
        .iter()
        .map(|secret| (PASSWORD_VARIABLE.to_owned(), secret.password(SUPERUSER)))
        .collect();
    let mut main = ProcessPlan::new(main_process()?, run);
    main.port = Some(port_name(POSTGRES_APP, ledger)?);
    main.ready = Some(Probe::new(ProbeCheck::log(READY_LINE.to_owned())));
    main.ready_timeout = BACKEND_READY_TIMEOUT;
    main.stop.signal = StopSignal::Int;
    main.stop.grace = inputs.grace;
    main.env = vars.iter().map(|(variable, _)| variable.clone()).collect();
    main.inputs = version_input(&version);
    main.inputs.extend(secret_input(inputs));
    plan.processes = vec![main];
    Ok((plan, vars))
}

/// Returns the input that holds the fingerprint of the workspace's secret,
/// or none before the secret is written. A secret deleted while
/// [`POSTGRES_APP`] runs is replaced at the next `up`, and the changed
/// fingerprint restarts the server, which sets the superuser's new
/// password, the provisioning, which sets every role's, and each process
/// that logs in, which receives its own.
pub(super) fn secret_input(inputs: &Inputs<'_>) -> BTreeMap<String, String> {
    inputs
        .native
        .secret
        .iter()
        .map(|secret| (SECRET_INPUT.to_owned(), secret.fingerprint()))
        .collect()
}

/// Returns the inputs of a server's process that hold its `version`.
fn version_input(version: &BinaryVersion) -> BTreeMap<String, String> {
    BTreeMap::from([(VERSION_INPUT.to_owned(), version.to_string())])
}

/// Returns the absolute path of the `psql` beside the plan's `postgres`, or
/// a stand-in when the plan did not look.
pub(crate) fn psql(inputs: &Inputs<'_>) -> PathBuf {
    match &inputs.native.postgres {
        Some(Ok(found)) => found
            .companions
            .iter()
            .find(|path| path.ends_with("psql"))
            .cloned()
            .unwrap_or_else(|| found.path.with_file_name("psql")),
        Some(Err(_)) | None => PathBuf::from("/psql"),
    }
}

/// Returns a host app of `backend` that runs `run` in the checkout, with
/// the workspace's host port of each of `ledgers`, the first of which is
/// the port of its main process, which `ready` checks and SIGTERM stops.
/// Its process receives no variable, and `values` are its inputs.
fn server_app(
    inputs: &Inputs<'_>,
    backend: Backend,
    run: Vec<String>,
    ledgers: &[&str],
    ready: ProbeCheck,
    values: BTreeMap<String, String>,
) -> Result<Planned, Unrunnable> {
    let app = backend.app();
    let mut plan = AppPlan::new(
        app_name(app)?,
        RunnerKind::Host,
        Source::checkout(inputs.checkout.to_path_buf(), None),
    );
    plan.ports = app_ports(inputs, app, ledgers.iter().copied())?;
    let mut main = ProcessPlan::new(main_process()?, run);
    main.port = ledgers
        .first()
        .map(|ledger| port_name(app, ledger))
        .transpose()?;
    main.ready = Some(Probe::new(ready));
    main.ready_timeout = BACKEND_READY_TIMEOUT;
    main.stop.signal = StopSignal::Term;
    main.stop.grace = inputs.grace;
    main.inputs = values;
    plan.processes = vec![main];
    Ok((plan, Vec::new()))
}

/// Returns the host app [`REDIS_APP`], which runs the host's Redis or
/// Valkey on 127.0.0.1 and its port, with no snapshot and no append-only
/// file, and with one database index for each redis service. Its working
/// directory for a snapshot that a client asks for with `SAVE` is the
/// `redis` directory of the workspace's service data, never the checkout.
/// It is ready once the server writes that it accepts connections, and
/// stops with SIGTERM. Its process's inputs hold the server's version and
/// the services in index order, so a new version, or a service added,
/// removed or renamed, restarts it, which empties every index before any
/// index moves under data that another service wrote.
///
/// # Errors
///
/// Returns [`Unrunnable`] when the server was refused, or the workspace
/// holds no port for the app.
pub(super) fn redis_app(inputs: &Inputs<'_>) -> Result<Planned, Unrunnable> {
    let (program, version) = binary(&inputs.native.redis, HostServer::Redis, REDIS_APP)?;
    let ledger = ServiceKind::Redis.port();
    let port = inputs.ports.get(ledger).copied().unwrap_or_default();
    let names = redis::names(&inputs.manifest.services);
    let dir = inputs
        .native
        .data
        .as_ref()
        .map_or_else(|| PathBuf::from("/services/redis"), ServiceData::redis);
    let dir = dir.display().to_string();
    let run = [
        program.display().to_string().as_str(),
        "--bind",
        HOST,
        "--port",
        &port.to_string(),
        "--save",
        "",
        "--appendonly",
        "no",
        "--dir",
        &dir,
        "--databases",
        &names.len().max(1).to_string(),
    ]
    .map(str::to_owned)
    .to_vec();
    let mut values = version_input(&version);
    values.insert(SERVICES_INPUT.to_owned(), names.join(" "));
    let ready = ProbeCheck::log(redis::READY_LINE.to_owned());
    server_app(inputs, Backend::Redis, run, &[ledger], ready, values)
}

/// Returns the host app [`SMTP_APP`], which runs the host's Mailpit with
/// SMTP on 127.0.0.1 and the port `mxv-smtp`, and the inbox's web
/// interface and API on 127.0.0.1 and the port `mxv-smtp-http`. It is
/// ready once `/readyz` answers on the inbox's port, and stops with
/// SIGTERM. Its process's inputs hold the server's version, so a new
/// version restarts it.
///
/// # Errors
///
/// Returns [`Unrunnable`] when the server was refused, or the workspace
/// holds no port for the app.
pub(super) fn smtp_app(inputs: &Inputs<'_>) -> Result<Planned, Unrunnable> {
    let (program, version) = binary(&inputs.native.mailpit, HostServer::Mailpit, SMTP_APP)?;
    let smtp = ServiceKind::Smtp.port();
    let http = ServiceKind::Smtp.http_port().unwrap_or(smtp);
    let address = |ledger: &str| {
        let port = inputs.ports.get(ledger).copied().unwrap_or_default();
        format!("{HOST}:{port}")
    };
    let mut run = vec![
        program.display().to_string(),
        "--smtp".to_owned(),
        address(smtp),
        "--listen".to_owned(),
        address(http),
    ];
    run.extend(smtp::SETTINGS.iter().map(|setting| (*setting).to_owned()));
    let ready = ProbeCheck::http(smtp::READY_PATH.to_owned());
    let values = version_input(&version);
    server_app(inputs, Backend::Smtp, run, &[http, smtp], ready, values)
}
