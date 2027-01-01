//! The host apps of a manifest's native services, which run servers from
//! the host's PATH: `mxv-postgres`, which runs mxv as `mxv phase postgres`
//! with the host's `postgres`, the workspace's service data and its port,
//! `mxv-mysql`, which runs mxv as `mxv phase mysql` with the host's `mysqld`,
//! `mxv-redis`, which runs the host's `redis-server` or `valkey-server`,
//! `mxv-smtp`, which runs the host's `mailpit`, and `mxv-aws`, which runs
//! the host's `rustack` for every dynamodb, s3, sqs, kms, ses and sts
//! service.
//!
//! Each server is looked up while the first plan of a command is built, before
//! any unit starts, and [`LookedUp`] keeps it for the command's later plans.
//! The lookup runs with the PATH and the other variables that host processes
//! receive, in the checkout's directory, so a version manager such as mise
//! picks the checkout's version. A server that is missing or older than its
//! floor makes the plan unrunnable with its code, and so does a PostgreSQL
//! without an extension that a service names. The plan names the server's
//! absolute path in the app's command and its version in the inputs of the
//! app's process, which phase compares with the running process's, so a
//! server that moves or changes version restarts the app at the next `up`,
//! also when `brew upgrade` keeps its path.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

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
use crate::runs::ProcessNote;
use crate::service::native::mysql::server::{self as mysql_server, ADMIN};
use crate::service::native::postgres::{self as postgres_server, SUPERUSER};
use crate::service::native::{redis, smtp};
use crate::service::{
    Backend, Extension, HOST, MYSQL_APP, POSTGRES_APP, REDIS_APP, SMTP_APP, ServiceKind,
};

#[cfg(test)]
#[path = "native/aws/tests.rs"]
mod aws_tests;
mod extensions;
#[cfg(test)]
mod tests;

/// The input of a server's app that holds the server's version.
const VERSION_INPUT: &str = "version";

/// The input that holds the fingerprint of the workspace's secret, in
/// [`POSTGRES_APP`], [`MYSQL_APP`], [`crate::service::PROVISION_APP`] and
/// each process that needs a postgres or mysql service.
const SECRET_INPUT: &str = "secret-fingerprint";

/// The input of [`REDIS_APP`] that holds the redis services in index
/// order, and of `mxv-aws` that holds the services its server serves.
const SERVICES_INPUT: &str = "services";

/// The kinds that `mxv-aws` always serves, as Rustack's `SERVICES` names
/// them. It serves all six whichever the manifest declares, so adding a
/// kind of the six leaves its plan, and the data in its memory, unchanged.
const RUSTACK_SERVICES: &str = "dynamodb,s3,sqs,kms,ses,sts";

/// The path of Rustack's health check, which answers once every service it
/// serves is ready.
const RUSTACK_HEALTH: &str = "/_localstack/health";

/// The variable that names the directory where Rustack writes an S3 object
/// over 512 KiB, which `mxv-aws` receives from the caller when it is set.
const TMPDIR: &str = "TMPDIR";

/// The word that follows the own command on the command line of
/// [`POSTGRES_APP`].
const POSTGRES_WORD: &str = "postgres";

/// The word that follows the own command on the command line of
/// [`MYSQL_APP`].
const MYSQL_WORD: &str = "mysql";

/// A server that the plan looked up on PATH, or why it was refused.
type Lookup = Option<Result<FoundBinary, BinaryRefusal>>;

/// What a lookup depends on besides the caller's environment: the directory
/// that it runs in, the backends whose servers it looks for, and the
/// extensions that it looks for in the PostgreSQL.
type Asked = (PathBuf, BTreeSet<Backend>, BTreeSet<Extension>);

/// The servers that the plans of one [`Runs`](crate::Runs) and of its clones
/// found, by what each lookup depends on. All of them were looked up in one
/// caller's environment, so a change of the environment needs a new store.
#[derive(Clone, Debug, Default)]
pub(crate) struct LookedUp(Arc<Mutex<BTreeMap<Asked, Native>>>);

impl LookedUp {
    /// Returns what a plan of `manifest` needs of the host and the service
    /// data `data`: each server that its services need, looked up with the
    /// environment of `caller` in `cwd` unless an earlier plan found it, and
    /// the secret that `data` holds now.
    ///
    /// It keeps a lookup only when it refused no server and `initdb` answered,
    /// so a command that failed once runs again for the next plan.
    pub(crate) fn native(
        &self,
        manifest: &Manifest,
        caller: &CallerEnvironment,
        cwd: &Path,
        data: Option<ServiceData>,
    ) -> Native {
        let backends = manifest.backends();
        let extensions = extensions::named(manifest);
        let asked = (cwd.to_path_buf(), backends.clone(), extensions);
        let found = self.held().get(&asked).cloned();
        let servers = found.unwrap_or_else(|| {
            let (servers, answered) = Native::servers(&backends, &asked.2, caller, cwd);
            if answered {
                self.held().insert(asked, servers.clone());
            }
            servers
        });
        servers.with_data(&backends, data)
    }

    /// Forgets every server, because a program of the host may have changed.
    pub(crate) fn forget(&self) {
        self.held().clear();
    }

    /// Returns the kept lookups.
    fn held(&self) -> MutexGuard<'_, BTreeMap<Asked, Native>> {
        // BASE-50: each holder reads, inserts or removes whole lookups in one
        // step, so a poisoned map still holds only whole ones.
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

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
    /// lookup answered.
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
            aws: look(Backend::Rustack),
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

/// Returns the companion program `name` beside the server in `lookup`, or a
/// stand-in `/<name>` when the plan did not look.
fn companion(lookup: &Lookup, name: &str) -> PathBuf {
    match lookup {
        Some(Ok(found)) => found
            .companions
            .iter()
            .find(|path| path.ends_with(name))
            .cloned()
            .unwrap_or_else(|| found.path.with_file_name(name)),
        Some(Err(_)) | None => PathBuf::from(format!("/{name}")),
    }
}

/// Returns the absolute path of the `psql` beside the plan's `postgres`, or
/// a stand-in when the plan did not look.
pub(crate) fn psql(inputs: &Inputs<'_>) -> PathBuf {
    companion(&inputs.native.postgres, "psql")
}

/// Returns the absolute path of the `mysql` client beside the plan's
/// `mysqld`, or a stand-in when the plan did not look.
pub(crate) fn mysql_client(inputs: &Inputs<'_>) -> PathBuf {
    companion(&inputs.native.mysql, "mysql")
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
/// or none before the secret is written.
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

/// Parameters for building a native backend [`AppPlan`].
struct ServerSpec<'a> {
    backend: Backend,
    run: Vec<String>,
    ledgers: &'a [&'a str],
    ready: ProbeCheck,
    stop: StopSignal,
    values: BTreeMap<String, String>,
    vars: Vec<(String, Redacted)>,
}

/// Returns a host app of `spec.backend` that runs `spec.run` in the checkout.
fn server_app(inputs: &Inputs<'_>, spec: ServerSpec<'_>) -> Result<Planned, Unrunnable> {
    let app = spec.backend.app();
    let mut plan = AppPlan::new(
        app_name(app)?,
        RunnerKind::Host,
        Source::checkout(inputs.checkout.to_path_buf(), None),
    );
    plan.ports = app_ports(inputs, app, spec.ledgers.iter().copied())?;
    let mut main = ProcessPlan::new(main_process()?, spec.run);
    main.port = spec
        .ledgers
        .first()
        .map(|ledger| port_name(app, ledger))
        .transpose()?;
    main.ready = Some(Probe::new(spec.ready));
    main.ready_timeout = BACKEND_READY_TIMEOUT;
    main.stop.signal = spec.stop;
    main.stop.grace = inputs.grace;
    main.env = spec
        .vars
        .iter()
        .map(|(variable, _)| variable.clone())
        .collect();
    main.inputs = spec.values;
    plan.processes = vec![main];
    Ok((plan, spec.vars))
}

/// Returns the host app `mxv-aws`, which runs the host's `rustack` on
/// 127.0.0.1 and the port `mxv-aws`, serving DynamoDB, S3, SQS, KMS, SES
/// and STS there whichever of them the manifest declares.
pub(super) fn aws_app(inputs: &Inputs<'_>) -> Result<Planned, Unrunnable> {
    let app = Backend::Rustack.app();
    let (program, version) = binary(&inputs.native.aws, HostServer::Rustack, app)?;
    let ledger = ServiceKind::S3.port();
    let port = inputs.ports.get(ledger).copied().unwrap_or_default();
    let mut vars = vec![
        (
            "GATEWAY_LISTEN".to_owned(),
            Redacted::new(format!("{HOST}:{port}")),
        ),
        (
            "SERVICES".to_owned(),
            Redacted::new(RUSTACK_SERVICES.to_owned()),
        ),
    ];
    vars.extend(
        inputs
            .caller
            .passed()
            .filter(|(variable, _)| *variable == TMPDIR)
            .map(|(variable, value)| (variable.clone(), value.clone())),
    );
    let mut values = version_input(&version);
    values.insert(SERVICES_INPUT.to_owned(), RUSTACK_SERVICES.to_owned());
    server_app(
        inputs,
        ServerSpec {
            backend: Backend::Rustack,
            run: vec![program.display().to_string()],
            ledgers: &[ledger],
            ready: ProbeCheck::http(RUSTACK_HEALTH.to_owned()),
            stop: StopSignal::Term,
            values,
            vars,
        },
    )
}

/// Returns the major number of `version`, such as 18 for `18.6`.
fn major(version: &BinaryVersion) -> u32 {
    let text = version.to_string();
    let digits: String = text.chars().take_while(char::is_ascii_digit).collect();
    digits.parse().unwrap_or_default()
}

/// Returns the host app [`POSTGRES_APP`], which runs `mxv phase postgres`
/// with the server's path, the service data's directory, the port and the
/// server's major version.
pub(super) fn postgres_app(inputs: &Inputs<'_>) -> Result<Planned, Unrunnable> {
    let (program, version) = binary(&inputs.native.postgres, HostServer::Postgres, POSTGRES_APP)?;
    let major = major(&version);
    let data = inputs.native.data.as_ref();
    if let Some(data) = data {
        let refusal = match postgres_server::cluster_state(&data.postgres()) {
            postgres_server::ClusterState::Major(cluster) if cluster != major.to_string() => {
                Some((
                    UnrunnableKind::ClusterVersion,
                    postgres_server::ClusterError::Version {
                        dir: data.postgres(),
                        cluster,
                        server: major,
                    },
                ))
            }
            postgres_server::ClusterState::Unreadable(error) => {
                Some((UnrunnableKind::ClusterUnreadable, error))
            }
            postgres_server::ClusterState::Major(_) | postgres_server::ClusterState::Absent => None,
        };
        if let Some((kind, refusal)) = refusal {
            return Err(Unrunnable {
                kind,
                unit: Some(POSTGRES_APP.to_owned()),
                message: refusal.to_string(),
            });
        }
    }
    let missing = &inputs.native.missing_extensions;
    if let Some(refusal) = extensions::refusal(inputs.manifest, missing, &program, &version) {
        return Err(refusal);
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
    let vars: Vec<(String, Redacted)> = inputs
        .native
        .secret
        .iter()
        .map(|secret| {
            (
                postgres_server::PASSWORD_VARIABLE.to_owned(),
                secret.password(SUPERUSER),
            )
        })
        .collect();
    let mut values = version_input(&version);
    values.extend(secret_input(inputs));
    server_app(
        inputs,
        ServerSpec {
            backend: Backend::Postgres,
            run,
            ledgers: &[ledger],
            ready: ProbeCheck::log(postgres_server::READY_LINE.to_owned()),
            stop: StopSignal::Int,
            values,
            vars,
        },
    )
}

/// Returns the host app [`MYSQL_APP`], which runs `mxv phase mysql` with
/// the server's path, the service data's directory and the port.
pub(super) fn mysql_app(inputs: &Inputs<'_>) -> Result<Planned, Unrunnable> {
    let (program, version) = binary(&inputs.native.mysql, HostServer::Mysql, MYSQL_APP)?;
    let data = inputs.native.data.as_ref();
    if let Some(refusal) = data.and_then(mysql_server::refusal) {
        let kind = match refusal {
            mysql_server::ServerError::SocketPath { .. } => UnrunnableKind::MysqlSocketPath,
            mysql_server::ServerError::Unreadable { .. }
            | mysql_server::ServerError::Init { .. }
            | mysql_server::ServerError::Unwritable(_) => UnrunnableKind::MysqlDataUnreadable,
        };
        return Err(Unrunnable {
            kind,
            unit: Some(MYSQL_APP.to_owned()),
            message: refusal.to_string(),
        });
    }
    let ledger = ServiceKind::Mysql.port();
    let port = inputs.ports.get(ledger).copied().unwrap_or_default();
    let dir = data.map_or_else(
        || PathBuf::from("/services"),
        |data| data.dir().to_path_buf(),
    );
    let arguments = [
        program.display().to_string(),
        dir.display().to_string(),
        port.to_string(),
    ];
    let run = own_command(inputs, MYSQL_APP, MYSQL_WORD, arguments)?;
    let vars: Vec<(String, Redacted)> = inputs
        .native
        .secret
        .iter()
        .map(|secret| {
            (
                mysql_server::PASSWORD_VARIABLE.to_owned(),
                secret.password(ADMIN),
            )
        })
        .collect();
    let mut values = version_input(&version);
    values.extend(secret_input(inputs));
    server_app(
        inputs,
        ServerSpec {
            backend: Backend::Mysql,
            run,
            ledgers: &[ledger],
            ready: ProbeCheck::log(mysql_server::READY_LINE.to_owned()),
            stop: StopSignal::Term,
            values,
            vars,
        },
    )
}

/// Returns the host app [`REDIS_APP`], which runs the host's Redis or
/// Valkey on 127.0.0.1 and its port, with no snapshot and no append-only
/// file, and with one database index for each redis service.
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
    server_app(
        inputs,
        ServerSpec {
            backend: Backend::Redis,
            run,
            ledgers: &[ledger],
            ready: ProbeCheck::log(redis::READY_LINE.to_owned()),
            stop: StopSignal::Term,
            values,
            vars: Vec::new(),
        },
    )
}

/// Returns the host app [`SMTP_APP`], which runs the host's Mailpit with
/// SMTP on 127.0.0.1 and the port `mxv-smtp`, and the inbox's web
/// interface and API on 127.0.0.1 and the port `mxv-smtp-http`.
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
    server_app(
        inputs,
        ServerSpec {
            backend: Backend::Smtp,
            run,
            ledgers: &[http, smtp],
            ready: ProbeCheck::http(smtp::READY_PATH.to_owned()),
            stop: StopSignal::Term,
            values: version_input(&version),
            vars: Vec::new(),
        },
    )
}
