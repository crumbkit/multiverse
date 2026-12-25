//! The host app `mxv-aws`, which runs the host's `floci-aws`, or without one
//! its `rustack`, for every s3, sqs, kms and ses service of a workspace on
//! one port.
//!
//! A `floci-aws` anywhere on PATH wins over a `rustack`, and mxv admits it
//! only when its file is one of the Floci 2.7.0 builds that mxv pins; any
//! other build fails the plan, and mxv never falls back to Rustack past
//! it. With no `floci-aws` on PATH, `mxv-aws` runs Rustack 0.12.2 or later.

use std::path::{Path, PathBuf};

use phase::ProbeCheck;

use super::super::services::Planned;
use super::super::{Inputs, Unrunnable};
use super::{binary, server_app, version_input};
use crate::disk::service_data::{AWS_STATE_DIR, AWS_TMP_DIR, ServiceData};
use crate::host_binary::{self, BinaryRefusal, FoundBinary, HostServer};
use crate::redacted::Redacted;
use crate::service::{Backend, HOST, ServiceKind};

#[cfg(test)]
mod tests;

/// The kinds that `mxv-aws` always serves, as Rustack's `SERVICES` names
/// them. It serves all four whichever the manifest declares, so adding a
/// kind of the four leaves its plan, and the data in its memory, unchanged.
const RUSTACK_SERVICES: &str = "s3,sqs,kms,ses";

/// The path of Rustack's health check, which answers once every service it
/// serves is ready.
const RUSTACK_HEALTH: &str = "/_localstack/health";

/// The path of Floci's health check, which answers once Floci serves.
const FLOCI_HEALTH: &str = "/_floci/health";

/// The variable that names the directory where Rustack writes an S3 object
/// over 512 KiB, which `mxv-aws` receives from the caller when it is set.
const TMPDIR: &str = "TMPDIR";

/// The file in Floci's directory that `DOCKER_HOST` names, which nothing
/// creates, so Floci never reaches a Docker daemon.
const NO_DOCKER: &str = "docker.sock";

/// Returns the host app `mxv-aws`, which runs the server that the plan
/// found, Floci or Rustack, on 127.0.0.1 and the port `mxv-aws`, serving
/// S3, SQS, KMS and SES there whichever of them the manifest declares. Its
/// process's inputs hold the server's version, so a new version restarts
/// it, and it stops with SIGTERM.
///
/// # Errors
///
/// Returns [`Unrunnable`] when the server was refused, or the workspace
/// holds no port for the app.
pub(in crate::phase_plan) fn aws_app(inputs: &Inputs<'_>) -> Result<Planned, Unrunnable> {
    let server = match &inputs.native.aws {
        Some(Ok(found)) => found.server,
        Some(Err(_)) | None => HostServer::Rustack,
    };
    let app = Backend::Rustack.app();
    let (program, version) = binary(&inputs.native.aws, server, app)?;
    let ledger = ServiceKind::S3.port();
    let port = inputs.ports.get(ledger).copied().unwrap_or_default();
    let (vars, health) = if server == HostServer::Floci {
        (floci_vars(inputs, port), FLOCI_HEALTH)
    } else {
        (rustack_vars(inputs, port), RUSTACK_HEALTH)
    };
    let run = vec![program.display().to_string()];
    let ready = ProbeCheck::http(health.to_owned());
    let values = version_input(&version);
    let (mut plan, _) = server_app(inputs, Backend::Rustack, run, &[ledger], ready, values)?;
    for main in &mut plan.processes {
        main.env = vars.iter().map(|(variable, _)| variable.clone()).collect();
    }
    Ok((plan, vars))
}

/// Returns the variables of Rustack on `port`: its address and the four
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

/// Returns the variables of Floci on `port`. Floci listens on 127.0.0.1
/// and `port`, and names that address in the URLs it returns, such as a
/// queue's URL. Its EC2 service is off, because its metadata server would
/// otherwise listen on every interface at port 9169, which it always
/// uses, and a second workspace's Floci would clash with it. `DOCKER_HOST` names a
/// socket that does not exist, so Floci starts no container.
///
/// Floci writes its state under `FLOCI_STORAGE_PERSISTENT_PATH` (its
/// docs, `docs/configuration/storage.md` and
/// `docs/getting-started/installation.md` at 2.7.0). Without it, a native
/// Floci writes under the account's home folder, which it reads from the
/// account rather than from `HOME` (Floci's `HostDataDir.java` uses Java's
/// `user.home`), and every workspace would share those files. That path
/// and `TMPDIR` lie in the workspace's service data, which `mxv up`
/// creates before Floci starts. Floci gets no `HOME` of its own: phase
/// passes mxv's own `HOME` to every host process, and its keeper refuses
/// a plan that sets one.
fn floci_vars(inputs: &Inputs<'_>, port: u16) -> Vec<(String, Redacted)> {
    let dir = inputs
        .native
        .data
        .as_ref()
        .map_or_else(|| PathBuf::from("/services/aws"), ServiceData::aws);
    let base = Backend::endpoint(port);
    let port = port.to_string();
    [
        ("QUARKUS_HTTP_HOST", HOST.to_owned()),
        ("QUARKUS_HTTP_PORT", port.clone()),
        ("FLOCI_PORT", port),
        ("FLOCI_BASE_URL", base),
        ("FLOCI_SERVICES_EC2_ENABLED", "false".to_owned()),
        (
            "DOCKER_HOST",
            format!("unix://{}", dir.join(NO_DOCKER).display()),
        ),
        (
            "FLOCI_STORAGE_PERSISTENT_PATH",
            dir.join(AWS_STATE_DIR).display().to_string(),
        ),
        ("TMPDIR", dir.join(AWS_TMP_DIR).display().to_string()),
    ]
    .into_iter()
    .map(|(variable, value)| (variable.to_owned(), Redacted::new(value)))
    .collect()
}

/// Returns the server that `mxv-aws` runs, found in `dirs` with `env` in
/// `cwd`: the `floci-aws` of PATH when there is one, whether or not mxv admits
/// it, and otherwise the `rustack` of PATH.
pub(super) fn lookup(
    dirs: &[PathBuf],
    env: &[(String, String)],
    cwd: &Path,
) -> Result<FoundBinary, BinaryRefusal> {
    let server = if host_binary::find_program(dirs, HostServer::Floci.program()).is_some() {
        HostServer::Floci
    } else {
        HostServer::Rustack
    };
    host_binary::find_in(server, dirs, Some(env), cwd)
}
