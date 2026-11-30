//! The host apps of a manifest's native services, which run servers from
//! the host's PATH: `mxv-postgres`, which runs mxv as `mxv phase postgres`
//! with the host's `postgres`, the workspace's service data and its port,
//! `mxv-redis`, which runs the host's `redis-server` or `valkey-server`,
//! and `mxv-smtp`, which runs the host's `mailpit`.
//!
//! Each server is looked up while the plan is built, before any unit
//! starts, with the PATH and the other variables that host processes
//! receive, in the checkout's directory, so a version manager such as mise
//! picks the checkout's version. A server that is missing or older than its
//! floor makes the plan unrunnable with its code. The plan names the
//! server's absolute path in the app's command and its version in a
//! variable, so a server that moves or changes version restarts the app at
//! the next `up`.

use std::path::{Path, PathBuf};

use phase::{AppPlan, Probe, ProbeCheck, ProcessPlan, RunnerKind, Source, StopSignal};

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
    self, ClusterError, PASSWORD_VARIABLE, POSTGRES_APP, READY_LINE, SUPERUSER, VERSION_VARIABLE,
};
use crate::service::native::{redis, smtp};
use crate::service::{Backend, HOST, REDIS_APP, SMTP_APP, ServiceKind};

#[cfg(test)]
mod tests;

/// The word that follows the own command on the command line of
/// [`POSTGRES_APP`].
const POSTGRES_WORD: &str = "postgres";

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
                    .map(|(name, value)| (name.clone(), value.reveal().to_owned())),
            )
            .collect();
        let look = |backend: Backend| -> Lookup {
            let server = backend.server()?;
            backends
                .contains(&backend)
                .then(|| host_binary::find_in(server, &caller.path_dirs(), Some(&env), cwd))
        };
        let needs_postgres = backends.contains(&Backend::Postgres);
        let secret = data
            .as_ref()
            .filter(|_| needs_postgres)
            .and_then(|data| data.secret().ok().flatten());
        Self {
            postgres: look(Backend::Postgres),
            redis: look(Backend::Redis),
            mailpit: look(Backend::Smtp),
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
/// It receives the superuser's password and the server's version.
///
/// # Errors
///
/// Returns [`Unrunnable`] when the server was refused, the cluster was made
/// by another major version, or the workspace holds no port for the app.
pub(super) fn postgres_app(inputs: &Inputs<'_>) -> Result<Planned, Unrunnable> {
    let (program, version) = binary(&inputs.native.postgres, HostServer::Postgres, POSTGRES_APP)?;
    let major = major(&version);
    let data = inputs.native.data.as_ref();
    if let Some(data) = data
        && let Some(cluster) = postgres::cluster_major(&data.postgres())
        && cluster != major.to_string()
    {
        let refusal = ClusterError::Version {
            dir: data.postgres(),
            cluster,
            server: major,
        };
        return Err(Unrunnable {
            kind: UnrunnableKind::ClusterVersion,
            unit: Some(POSTGRES_APP.to_owned()),
            message: refusal.to_string(),
        });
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
    let mut vars = vec![(
        VERSION_VARIABLE.to_owned(),
        Redacted::new(version.to_string()),
    )];
    if let Some(secret) = &inputs.native.secret {
        vars.push((PASSWORD_VARIABLE.to_owned(), secret.password(SUPERUSER)));
    }
    let mut main = ProcessPlan::new(main_process()?, run);
    main.port = Some(port_name(POSTGRES_APP, ledger)?);
    main.ready = Some(Probe::new(ProbeCheck::log(READY_LINE.to_owned())));
    main.ready_timeout = BACKEND_READY_TIMEOUT;
    main.stop.signal = StopSignal::Int;
    main.stop.grace = inputs.grace;
    main.env = vars.iter().map(|(variable, _)| variable.clone()).collect();
    plan.processes = vec![main];
    Ok((plan, vars))
}

/// Returns the absolute path of the `psql` beside the plan's `postgres`, or
/// a stand-in when the plan did not look.
pub(super) fn psql(inputs: &Inputs<'_>) -> PathBuf {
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
fn server_app(
    inputs: &Inputs<'_>,
    backend: Backend,
    run: Vec<String>,
    ledgers: &[&str],
    ready: ProbeCheck,
    vars: Vec<(String, Redacted)>,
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
    main.env = vars.iter().map(|(variable, _)| variable.clone()).collect();
    plan.processes = vec![main];
    Ok((plan, vars))
}

/// Returns the host app [`REDIS_APP`], which runs the host's Redis or
/// Valkey on 127.0.0.1 and its port, with no snapshot and no append-only
/// file, and with one database index for each redis service. It is ready
/// once the server writes that it accepts connections, and stops with
/// SIGTERM. It receives the server's version and the services in index
/// order, so a new version or a change of the services restarts it.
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
        "--databases",
        &names.len().max(1).to_string(),
    ]
    .map(str::to_owned)
    .to_vec();
    let vars = vec![
        (
            redis::VERSION_VARIABLE.to_owned(),
            Redacted::new(version.to_string()),
        ),
        (
            redis::SERVICES_VARIABLE.to_owned(),
            Redacted::new(names.join(" ")),
        ),
    ];
    let ready = ProbeCheck::log(redis::READY_LINE.to_owned());
    server_app(inputs, Backend::Redis, run, &[ledger], ready, vars)
}

/// Returns the host app [`SMTP_APP`], which runs the host's Mailpit with
/// SMTP on 127.0.0.1 and the port `mxv-smtp`, and the inbox's web
/// interface and API on 127.0.0.1 and the port `mxv-smtp-http`. It is
/// ready once `/readyz` answers on the inbox's port, and stops with
/// SIGTERM. It receives the server's version, so a new version restarts it.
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
    let vars = vec![(
        smtp::VERSION_VARIABLE.to_owned(),
        Redacted::new(version.to_string()),
    )];
    let ready = ProbeCheck::http(smtp::READY_PATH.to_owned());
    server_app(inputs, Backend::Smtp, run, &[http, smtp], ready, vars)
}
