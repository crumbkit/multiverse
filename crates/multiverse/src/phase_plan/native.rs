//! The host apps of a manifest's native services, which run servers from
//! the host's PATH: `mxv-postgres`, which runs mxv as `mxv phase postgres`
//! with the host's `postgres`, the workspace's service data and its port.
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
use crate::service::{Backend, ServiceKind};

#[cfg(test)]
mod tests;

/// The word that follows the own command on the command line of
/// [`POSTGRES_APP`].
const POSTGRES_WORD: &str = "postgres";

/// What a plan knows of the host's servers and the workspace's service
/// data. A plan built without them, such as the check of one manifest
/// file, stands in a `postgres` at `/postgres` of the oldest version mxv
/// drives, and gives no password.
#[derive(Clone, Debug, Default)]
pub(crate) struct Native {
    /// The `postgres` found on PATH or why it was refused, or `None` when
    /// the plan did not look.
    pub(crate) postgres: Option<Result<FoundBinary, BinaryRefusal>>,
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
        let needs_postgres = manifest.backends().contains(&Backend::Postgres);
        let env: Vec<(String, String)> = caller
            .inherited()
            .into_iter()
            .chain(
                caller
                    .passed()
                    .map(|(name, value)| (name.clone(), value.reveal().to_owned())),
            )
            .collect();
        let postgres = needs_postgres.then(|| {
            host_binary::find_in(HostServer::Postgres, &caller.path_dirs(), Some(&env), cwd)
        });
        let secret = data
            .as_ref()
            .filter(|_| needs_postgres)
            .and_then(|data| data.secret().ok().flatten());
        Self {
            postgres,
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

/// Returns the `postgres` that the plan runs: the one found on PATH, or a
/// stand-in when the plan did not look.
///
/// # Errors
///
/// Returns [`Unrunnable`] of [`UnrunnableKind::HostBinary`] when the
/// lookup refused the server.
fn postgres_binary(inputs: &Inputs<'_>) -> Result<(PathBuf, BinaryVersion), Unrunnable> {
    match &inputs.native.postgres {
        Some(Ok(found)) => Ok((found.path.clone(), found.version.clone())),
        Some(Err(refusal)) => Err(Unrunnable {
            kind: UnrunnableKind::HostBinary {
                code: refusal.code,
                program: refusal.program,
            },
            unit: Some(POSTGRES_APP.to_owned()),
            message: refusal.message.clone(),
        }),
        None => Ok((PathBuf::from("/postgres"), HostServer::Postgres.floor())),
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
    let (program, version) = postgres_binary(inputs)?;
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
