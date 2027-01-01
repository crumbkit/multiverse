//! The host app `mxv-aws`, which runs the host's `rustack` 0.12.2 or later
//! for every dynamodb, s3, sqs, kms, ses and sts service of a workspace on
//! one port.

use phase::ProbeCheck;

use super::super::services::Planned;
use super::super::{Inputs, Unrunnable};
use super::{SERVICES_INPUT, binary, server_app, version_input};
use crate::host_binary::HostServer;
use crate::redacted::Redacted;
use crate::service::{Backend, HOST, ServiceKind};

#[cfg(test)]
mod tests;

/// The kinds that `mxv-aws` always serves, as Rustack's `SERVICES` names
/// them. It serves all six whichever the manifest declares, so adding a
/// kind of the six leaves its plan, and the data in its memory, unchanged.
/// A Rustack built without one of them exits at once and names it.
const RUSTACK_SERVICES: &str = "dynamodb,s3,sqs,kms,ses,sts";

/// The path of Rustack's health check, which answers once every service it
/// serves is ready.
const RUSTACK_HEALTH: &str = "/_localstack/health";

/// The variable that names the directory where Rustack writes an S3 object
/// over 512 KiB, which `mxv-aws` receives from the caller when it is set.
const TMPDIR: &str = "TMPDIR";

/// Returns the host app `mxv-aws`, which runs the host's `rustack` on
/// 127.0.0.1 and the port `mxv-aws`, serving DynamoDB, S3, SQS, KMS, SES
/// and STS there whichever of them the manifest declares.
/// Its process's inputs hold the server's version and the services that mxv
/// turns on in it, so a new version, or an mxv that serves another list,
/// restarts it, and it stops with SIGTERM.
///
/// # Errors
///
/// Returns [`Unrunnable`] when `rustack` was refused, or the workspace
/// holds no port for the app.
pub(in crate::phase_plan) fn aws_app(inputs: &Inputs<'_>) -> Result<Planned, Unrunnable> {
    let app = Backend::Rustack.app();
    let (program, version) = binary(&inputs.native.aws, HostServer::Rustack, app)?;
    let ledger = ServiceKind::S3.port();
    let port = inputs.ports.get(ledger).copied().unwrap_or_default();
    let run = vec![program.display().to_string()];
    let vars = rustack_vars(inputs, port);
    let ready = ProbeCheck::http(RUSTACK_HEALTH.to_owned());
    let mut values = version_input(&version);
    values.insert(SERVICES_INPUT.to_owned(), RUSTACK_SERVICES.to_owned());
    let (mut plan, _) = server_app(inputs, Backend::Rustack, run, &[ledger], ready, values)?;
    for main in &mut plan.processes {
        main.env = vars.iter().map(|(variable, _)| variable.clone()).collect();
    }
    Ok((plan, vars))
}

/// Returns the variables of Rustack on `port`: its address and the six
/// services, and the caller's `TMPDIR`, where Rustack writes each S3
/// object over 512 KiB and which it cleans on SIGTERM.
fn rustack_vars(inputs: &Inputs<'_>, port: u16) -> Vec<(String, Redacted)> {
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
    vars
}
