//! The host app `mxv-postgres`, which runs mxv as `mxv phase postgres` with
//! the host's `postgres`, the workspace's service data and its port, and
//! the `psql` beside it, which `mxv-provision` runs.

use std::path::PathBuf;

use phase::{AppPlan, Probe, ProbeCheck, ProcessPlan, RunnerKind, Source, StopSignal};

use super::super::services::{BACKEND_READY_TIMEOUT, Planned, own_command};
use super::super::{
    Inputs, Unrunnable, UnrunnableKind, app_name, app_ports, main_process, port_name,
};
use super::{binary, extensions, secret_input, version_input};
use crate::host_binary::{BinaryVersion, HostServer};
use crate::redacted::Redacted;
use crate::service::ServiceKind;
use crate::service::native::postgres::{
    self, ClusterError, ClusterState, PASSWORD_VARIABLE, POSTGRES_APP, READY_LINE, SUPERUSER,
};

/// The word that follows the own command on the command line of
/// [`POSTGRES_APP`].
const POSTGRES_WORD: &str = "postgres";

/// Returns the major number of `version`, such as 18 for `18.6`.
fn major(version: &BinaryVersion) -> u32 {
    let text = version.to_string();
    let digits: String = text.chars().take_while(char::is_ascii_digit).collect();
    digits.parse().unwrap_or_default()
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
/// by another major version or its version cannot be read, the server lacks
/// an extension that a service names, or the workspace holds no port for the app.
pub(in crate::phase_plan) fn postgres_app(inputs: &Inputs<'_>) -> Result<Planned, Unrunnable> {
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
