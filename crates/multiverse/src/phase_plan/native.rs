//! The host apps of a manifest's native services, which run servers from
//! the host's PATH: `mxv-postgres`, which runs mxv as `mxv phase postgres`
//! with the host's `postgres`, the workspace's service data and its port,
//! `mxv-redis`, which runs the host's `redis-server` or `valkey-server`,
//! `mxv-smtp`, which runs the host's `mailpit`, and `mxv-aws`, which runs
//! the host's `floci-aws`, or its `rustack` without one, for every s3, sqs,
//! kms, ses and sts service.
//!
//! Each server is looked up while the first plan of a command is built, before
//! any unit starts, and `looked_up` keeps it for the command's later plans. The
//! lookup runs with the PATH and the other variables that host processes
//! receive, in the checkout's directory, so a version manager such as mise
//! picks the checkout's version. A server that is missing or older than its
//! floor makes the plan unrunnable with its code, and so does a PostgreSQL
//! without an extension that a service names. The plan names the
//! server's absolute path in the app's command and its version in the
//! inputs of the app's process, which phase compares with the running
//! process's, so a server that moves or changes version restarts the app
//! at the next `up`, also when `brew upgrade` keeps its path.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use phase::{AppPlan, Probe, ProbeCheck, ProcessPlan, RunnerKind, Source, StopSignal};
use secrecy::ExposeSecret;

use super::services::{BACKEND_READY_TIMEOUT, Planned};
use super::{
    CallerEnvironment, Inputs, Unrunnable, UnrunnableKind, app_name, app_ports, main_process,
    port_name,
};
use crate::disk::service_data::{ServiceData, ServiceSecret};
use crate::host_binary::{self, BinaryRefusal, BinaryVersion, FoundBinary, HostServer};
use crate::redacted::Redacted;
use crate::runs::ProcessNote;
use crate::service::native::mysql::server::ADMIN;
use crate::service::native::postgres::SUPERUSER;
use crate::service::native::{redis, smtp};
use crate::service::{Backend, Extension, HOST, REDIS_APP, SMTP_APP, ServiceKind};

mod aws;
mod extensions;
mod looked_up;
mod mysql;
mod postgres;
#[cfg(test)]
mod tests;

pub(super) use aws::{aws_app, aws_server};
pub(crate) use looked_up::LookedUp;
pub(super) use mysql::mysql_app;
pub(crate) use mysql::mysql_client;
pub(super) use postgres::postgres_app;
pub(crate) use postgres::psql;

/// The input of a server's app that holds the server's version.
const VERSION_INPUT: &str = "version";

/// The input that holds the fingerprint of the workspace's secret, in
/// [`crate::service::POSTGRES_APP`], `mxv-mysql`, [`crate::service::PROVISION_APP`] and
/// each process that needs a postgres or mysql service.
const SECRET_INPUT: &str = "secret-fingerprint";

/// The input of [`REDIS_APP`] that holds the redis services in index
/// order, and of `mxv-aws` that holds the services its server serves.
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
    /// The `floci-aws`, or without one the `rustack`, found on PATH or why it
    /// was refused, or `None` when the plan did not look.
    pub(crate) aws: Lookup,
    /// The `mysqld` found on PATH or why it was refused, or `None` when
    /// the plan did not look.
    pub(crate) mysql: Lookup,
    /// The extensions that the services name and [`Self::postgres`] lacks,
    /// each with the control file that does not exist.
    pub(crate) missing_extensions: BTreeMap<Extension, PathBuf>,
    /// The extensions that the services name and [`Self::postgres`] has in a
    /// version with a known fault, each with that version.
    pub(crate) outdated_extensions: BTreeMap<Extension, BinaryVersion>,
    /// The workspace's service data, or `None` without a workspace.
    pub(crate) data: Option<ServiceData>,
    /// The workspace's secret, or `None` before its first `up`.
    pub(crate) secret: Option<ServiceSecret>,
}

impl Native {
    /// Returns the server of each of `backends`, looked up with the
    /// environment of `caller` in `cwd`, and which of `extensions` the
    /// PostgreSQL lacks or has with a known fault, and reports whether each
    /// lookup answered: no server was refused, and `initdb` said where the
    /// PostgreSQL keeps its extensions. The result holds no service data and no
    /// secret, which [`Self::with_data`] adds.
    fn servers(
        backends: &BTreeSet<Backend>,
        extensions: &BTreeSet<Extension>,
        caller: &CallerEnvironment,
        cwd: &Path,
    ) -> (Self, bool) {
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
        let postgres = look(Backend::Postgres);
        let looked = match &postgres {
            Some(Ok(found)) => extensions::look(extensions, found, &env, cwd),
            Some(Err(_)) | None => extensions::Looked::default(),
        };
        let servers = Self {
            postgres,
            redis: look(Backend::Redis),
            mailpit: look(Backend::Smtp),
            aws: backends
                .contains(&Backend::Rustack)
                .then(|| aws::lookup(&caller.path_dirs(), &env, cwd)),
            mysql: look(Backend::Mysql),
            missing_extensions: looked.missing,
            outdated_extensions: looked.outdated,
            data: None,
            secret: None,
        };
        let answered = servers.refuses_none() && !looked.unanswered;
        (servers, answered)
    }

    /// Reports whether no server that the plan looked for was refused.
    fn refuses_none(&self) -> bool {
        [
            &self.postgres,
            &self.redis,
            &self.mailpit,
            &self.aws,
            &self.mysql,
        ]
        .into_iter()
        .all(|lookup| !matches!(lookup, Some(Err(_))))
    }

    /// Returns these servers with the service data `data` and the secret that
    /// it holds now, when one of `backends` has one.
    fn with_data(self, backends: &BTreeSet<Backend>, data: Option<ServiceData>) -> Self {
        let needs_secret = backends.iter().any(Backend::has_secret);
        let secret = data
            .as_ref()
            .filter(|_| needs_secret)
            .and_then(|data| data.secret().ok().flatten());
        Self {
            data,
            secret,
            ..self
        }
    }

    /// Returns a warning for each of [`Self::outdated_extensions`].
    pub(super) fn extension_notes(&self) -> Vec<ProcessNote> {
        match &self.postgres {
            Some(Ok(found)) => extensions::notes(&self.outdated_extensions, found),
            Some(Err(_)) | None => Vec::new(),
        }
    }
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

/// Returns the workspace's secret and every password that derives from it: the
/// admin's of each server, and the one of each login that the provisioning
/// sets. It returns none before the secret is written.
pub(super) fn own_secrets(inputs: &Inputs<'_>) -> Vec<Redacted> {
    let Some(secret) = &inputs.native.secret else {
        return Vec::new();
    };
    let spec = super::services::spec(inputs);
    [SUPERUSER, ADMIN]
        .into_iter()
        .chain(spec.logins())
        .map(|login| secret.password(login))
        .chain([secret.hex()])
        .collect()
}

/// Returns the input that holds the fingerprint of the workspace's secret,
/// or none before the secret is written. A secret deleted while
/// [`crate::service::POSTGRES_APP`] runs is replaced at the next `up`, and the changed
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
