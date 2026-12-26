//! The host app `mxv-aws`, which runs the host's `rustack` for every s3,
//! sqs, kms, ses and sts service of a workspace on one port.

use phase::ProbeCheck;

use super::super::services::Planned;
use super::super::{Inputs, Unrunnable};
use super::{SERVICES_INPUT, binary, server_app, version_input};
use crate::host_binary::HostServer;
use crate::redacted::Redacted;
use crate::service::{Backend, HOST, ServiceKind};

/// The kinds that `mxv-aws` always serves, as Rustack's `SERVICES` names
/// them. It serves all five whichever the manifest declares, so adding a
/// kind of the five leaves its plan, and the data in its memory, unchanged.
/// A Rustack built without one of them exits at once and names it.
const RUSTACK_SERVICES: &str = "s3,sqs,kms,ses,sts";

/// The path of Rustack's health check, which answers once every service it
/// serves is ready.
const RUSTACK_HEALTH: &str = "/_localstack/health";

/// The variable that names the directory where Rustack writes an S3 object
/// over 512 KiB, which `mxv-aws` receives from the caller when it is set.
const TMPDIR: &str = "TMPDIR";

/// Returns the host app `mxv-aws`, which runs the host's Rustack on
/// 127.0.0.1 and the port `mxv-aws`, serving S3, SQS, KMS, SES and STS
/// there whichever of them the manifest declares. It is ready once
/// `/_localstack/health` answers, and stops with SIGTERM, on which Rustack
/// deletes the temporary files of its large S3 objects. It receives the
/// caller's `TMPDIR`, where Rustack writes each S3 object over 512 KiB, and
/// its process's inputs hold the server's version and the services it
/// serves, so a new version, or an mxv that serves another list, restarts it.
///
/// # Errors
///
/// Returns [`Unrunnable`] when the server was refused, or the workspace
/// holds no port for the app.
pub(in crate::phase_plan) fn aws_app(inputs: &Inputs<'_>) -> Result<Planned, Unrunnable> {
    let app = Backend::Rustack.app();
    let (program, version) = binary(&inputs.native.rustack, HostServer::Rustack, app)?;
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
    let run = vec![program.display().to_string()];
    let ready = ProbeCheck::http(RUSTACK_HEALTH.to_owned());
    let mut values = version_input(&version);
    values.insert(SERVICES_INPUT.to_owned(), RUSTACK_SERVICES.to_owned());
    let (mut plan, _) = server_app(inputs, Backend::Rustack, run, &[ledger], ready, values)?;
    for main in &mut plan.processes {
        main.env = vars.iter().map(|(variable, _)| variable.clone()).collect();
    }
    Ok((plan, vars))
}
