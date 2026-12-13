//! The host app `mxv-mysql`, which runs mxv as `mxv phase mysql` with the
//! host's `mysqld`, the workspace's service data and its port, and the
//! `mysql` client beside it, which `mxv-provision` runs.

use std::path::PathBuf;

use phase::{AppPlan, Probe, ProbeCheck, ProcessPlan, RunnerKind, Source, StopSignal};

use super::super::services::{BACKEND_READY_TIMEOUT, Planned, own_command};
use super::super::{
    Inputs, Unrunnable, UnrunnableKind, app_name, app_ports, main_process, port_name,
};
use super::{binary, secret_input, version_input};
use crate::host_binary::HostServer;
use crate::redacted::Redacted;
use crate::service::native::mysql::server::{
    self, ADMIN, PASSWORD_VARIABLE, READY_LINE, ServerError,
};
use crate::service::{MYSQL_APP, ServiceKind};

/// The word that follows the own command on the command line of
/// [`MYSQL_APP`].
const MYSQL_WORD: &str = "mysql";

/// Returns the host app [`MYSQL_APP`], which runs `mxv phase mysql` with
/// the server's path, the service data's directory and the port. It is
/// ready once MySQL writes that it accepts connections, which it does after
/// it ran the init file, and stops with SIGTERM, MySQL's clean shutdown.
/// It receives the admin's password, and its process's inputs hold the
/// server's version and the secret's fingerprint, so a new version or a
/// new secret restarts it.
///
/// # Errors
///
/// Returns [`Unrunnable`] when the server was refused, the socket's path is
/// too long, the data directory cannot be listed, or the workspace holds no
/// port for the app.
pub(in crate::phase_plan) fn mysql_app(inputs: &Inputs<'_>) -> Result<Planned, Unrunnable> {
    let (program, version) = binary(&inputs.native.mysql, HostServer::Mysql, MYSQL_APP)?;
    let data = inputs.native.data.as_ref();
    if let Some(refusal) = data.and_then(server::refusal) {
        let kind = match refusal {
            ServerError::SocketPath { .. } => UnrunnableKind::MysqlSocketPath,
            ServerError::Unreadable { .. }
            | ServerError::Init { .. }
            | ServerError::Unwritable(_) => UnrunnableKind::MysqlDataUnreadable,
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
    let mut plan = AppPlan::new(
        app_name(MYSQL_APP)?,
        RunnerKind::Host,
        Source::checkout(inputs.checkout.to_path_buf(), None),
    );
    plan.ports = app_ports(inputs, MYSQL_APP, [ledger])?;
    let vars: Vec<(String, Redacted)> = inputs
        .native
        .secret
        .iter()
        .map(|secret| (PASSWORD_VARIABLE.to_owned(), secret.password(ADMIN)))
        .collect();
    let mut main = ProcessPlan::new(main_process()?, run);
    main.port = Some(port_name(MYSQL_APP, ledger)?);
    main.ready = Some(Probe::new(ProbeCheck::log(READY_LINE.to_owned())));
    main.ready_timeout = BACKEND_READY_TIMEOUT;
    main.stop.signal = StopSignal::Term;
    main.stop.grace = inputs.grace;
    main.env = vars.iter().map(|(variable, _)| variable.clone()).collect();
    main.inputs = version_input(&version);
    main.inputs.extend(secret_input(inputs));
    plan.processes = vec![main];
    Ok((plan, vars))
}

/// Returns the absolute path of the `mysql` client beside the plan's
/// `mysqld`, or a stand-in when the plan did not look.
pub(crate) fn mysql_client(inputs: &Inputs<'_>) -> PathBuf {
    match &inputs.native.mysql {
        Some(Ok(found)) => found
            .companions
            .iter()
            .find(|path| path.ends_with("mysql"))
            .cloned()
            .unwrap_or_else(|| found.path.with_file_name("mysql")),
        Some(Err(_)) | None => PathBuf::from("/mysql"),
    }
}
