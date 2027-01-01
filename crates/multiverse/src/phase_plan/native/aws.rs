//! The host app `mxv-aws`, which runs the host's `floci-aws`, or without one
//! its `rustack`, for every dynamodb, s3, sqs, kms, ses and sts service of a
//! workspace on one port.
//!
//! A `floci-aws` anywhere on PATH wins over a `rustack`, and mxv admits it
//! only when its file is one of the Floci 2.7.0 builds that mxv pins; any
//! other build fails the plan, and mxv never falls back to Rustack past
//! it. mxv runs Floci only in phase's sandbox, and refuses it on a machine
//! that offers none. With no `floci-aws` on PATH, `mxv-aws` runs Rustack
//! 0.12.2 or later.

use std::path::{Path, PathBuf};

use floci_services::FLOCI_SERVICES;
use phase::{AppPlan, OwnServer, Permissions, ProbeCheck, Source};

use super::super::services::Planned;
use super::super::{Inputs, Unrunnable};
use super::{SERVICES_INPUT, binary, server_app, version_input};
use crate::disk::service_data::{AWS_STATE_DIR, AWS_TMP_DIR, ServiceData};
use crate::host_binary::{self, BinaryRefusal, BinaryRefusalCode, FoundBinary, HostServer};
use crate::redacted::Redacted;
use crate::service::{Backend, HOST, ServiceKind};

mod floci_services;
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

/// The path of Floci's health check, which answers once Floci serves.
const FLOCI_HEALTH: &str = "/_floci/health";

/// The variable that names the directory where Rustack writes an S3 object
/// over 512 KiB, which `mxv-aws` receives from the caller when it is set.
const TMPDIR: &str = "TMPDIR";

/// The services of [`FLOCI_SERVICES`] that mxv turns on whichever kinds the
/// manifest declares, so adding a kind leaves the plan unchanged: DynamoDB,
/// S3, SQS, KMS and SES; IAM, whose setting also turns on STS, which has
/// none of its own, and where `mxv-provision` creates the declared roles;
/// and Route 53, where a program puts the DKIM records that verify a domain
/// for SES.
const FLOCI_SERVED: &[&str] = &["dynamodb", "s3", "sqs", "kms", "ses", "iam", "route53"];

/// The file in Floci's directory that `DOCKER_HOST` names, which nothing
/// creates.
const NO_DOCKER: &str = "docker.sock";

/// The first and the last port of the range from which Floci takes the
/// ports of its Lambda runtime server. mxv runs no Lambda functions, so
/// that server gets a port that mxv never gives a workspace: the lowest that
/// mxv's `ports_range` may hold is 1024.
const NO_LAMBDA_PORT: &str = "1";

/// Returns the host app `mxv-aws`, which runs the server that the plan
/// found, Floci or Rustack, on 127.0.0.1 and the port `mxv-aws`, serving
/// DynamoDB, S3, SQS, KMS, SES and STS there whichever of them the manifest
/// declares.
/// Its process's inputs hold the server's version and the services that mxv
/// turns on in it, so a new version, or an mxv that serves another list,
/// restarts it, and it stops with SIGTERM.
///
/// Floci starts in its folder of the service data, not in the checkout,
/// because Floci also reads its settings from a `.env` file and a
/// `config/application.yml` in the folder it starts in (Floci's
/// `HostDefaultsConfigSource.java` at 2.7.0), and an app's checkout often
/// holds both. Its Java temporary folder, `java.io.tmpdir`, which a native
/// Floci takes from its command line and not from `TMPDIR`, lies there too.
/// [`confine`] puts Floci in phase's sandbox.
///
/// # Errors
///
/// Returns [`Unrunnable`] when the server was refused, or the workspace
/// holds no port for the app.
pub(in crate::phase_plan) fn aws_app(inputs: &Inputs<'_>) -> Result<Planned, Unrunnable> {
    let server = aws_server(inputs);
    let app = Backend::Rustack.app();
    let (program, version) = binary(&inputs.native.aws, server, app)?;
    let ledger = ServiceKind::S3.port();
    let port = inputs.ports.get(ledger).copied().unwrap_or_default();
    let mut run = vec![program.display().to_string()];
    let (vars, health, services) = if server == HostServer::Floci {
        run.push(format!(
            "-Djava.io.tmpdir={}",
            floci_dir(inputs).join(AWS_TMP_DIR).display()
        ));
        (
            floci_vars(inputs, port),
            FLOCI_HEALTH,
            FLOCI_SERVED.join(","),
        )
    } else {
        (
            rustack_vars(inputs, port),
            RUSTACK_HEALTH,
            RUSTACK_SERVICES.to_owned(),
        )
    };
    let ready = ProbeCheck::http(health.to_owned());
    let mut values = version_input(&version);
    values.insert(SERVICES_INPUT.to_owned(), services);
    let (mut plan, _) = server_app(inputs, Backend::Rustack, run, &[ledger], ready, values)?;
    if server == HostServer::Floci {
        plan.source = Source::checkout(floci_dir(inputs), None);
        confine(&mut plan);
    }
    for main in &mut plan.processes {
        main.env = vars.iter().map(|(variable, _)| variable.clone()).collect();
    }
    Ok((plan, vars))
}

/// Returns the server that `mxv-aws` runs: the one that the plan found, or
/// Rustack when the plan refused it or did not look.
pub(in crate::phase_plan) fn aws_server(inputs: &Inputs<'_>) -> HostServer {
    match &inputs.native.aws {
        Some(Ok(found)) => found.server,
        Some(Err(_)) | None => HostServer::Rustack,
    }
}

/// Puts Floci's app `plan` in phase's sandbox. Floci may read its own folder
/// of the service data, write its state directory and its temporary directory
/// there, and listen on its own port, and it may connect to nothing. The mark
/// of mxv's own server excepts that folder from the service data that every
/// sandbox denies, allows the semaphore of a GraalVM native program, and
/// keeps phase from ever starting Floci without the sandbox.
fn confine(plan: &mut AppPlan) {
    let mut permissions = Permissions::default();
    permissions.write = [AWS_STATE_DIR, AWS_TMP_DIR].map(str::to_owned).into();
    permissions.listen = plan.ports.keys().cloned().collect();
    plan.permissions = Some(permissions);
    plan.own_server = Some(OwnServer::new(true));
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

/// Returns the variables that mxv sets for Floci on `port`. They start
/// Floci on 127.0.0.1 and `port`, name that address as the base of the URLs
/// it returns, such as a queue's URL, and turn on DynamoDB, S3, SQS, KMS,
/// SES, IAM with STS, and Route 53: each other service of [`FLOCI_SERVICES`] gets the setting
/// `false`, and so do Floci's DNS bridge listener and its TLS listener.
/// `DOCKER_HOST` names a socket that does not exist.
///
/// Floci writes its state under `FLOCI_STORAGE_PERSISTENT_PATH` (its
/// docs, `docs/configuration/storage.md` and
/// `docs/getting-started/installation.md` at 2.7.0). Without it, a native
/// Floci writes under the account's home folder, which it reads from the
/// account rather than from `HOME` (Floci's `HostDataDir.java` uses Java's
/// `user.home`), and every workspace would share those files. That path
/// lies in the workspace's service data, which `mxv up` creates before Floci
/// starts. Floci gets no `TMPDIR` here, because phase gives each sandboxed
/// process its own, and no `HOME`: phase passes mxv's own `HOME` to every
/// host process, and its keeper refuses a plan that sets one.
fn floci_vars(inputs: &Inputs<'_>, port: u16) -> Vec<(String, Redacted)> {
    let dir = floci_dir(inputs);
    let base = Backend::endpoint(port);
    let port = port.to_string();
    let off = FLOCI_SERVICES
        .iter()
        .filter(|service| !FLOCI_SERVED.contains(service))
        .map(|service| {
            let name = service.replace('-', "_").to_uppercase();
            (format!("FLOCI_SERVICES_{name}_ENABLED"), "false".to_owned())
        });
    [
        ("QUARKUS_HTTP_HOST", HOST.to_owned()),
        ("QUARKUS_HTTP_PORT", port.clone()),
        ("FLOCI_PORT", port),
        ("FLOCI_BASE_URL", base),
        ("FLOCI_DNS_BRIDGE_LISTENER_ENABLED", "false".to_owned()),
        ("FLOCI_TLS_ENABLED", "false".to_owned()),
        (
            "DOCKER_HOST",
            format!("unix://{}", dir.join(NO_DOCKER).display()),
        ),
        (
            "FLOCI_STORAGE_PERSISTENT_PATH",
            dir.join(AWS_STATE_DIR).display().to_string(),
        ),
        (
            "FLOCI_SERVICES_LAMBDA_RUNTIME_API_BASE_PORT",
            NO_LAMBDA_PORT.to_owned(),
        ),
        (
            "FLOCI_SERVICES_LAMBDA_RUNTIME_API_MAX_PORT",
            NO_LAMBDA_PORT.to_owned(),
        ),
    ]
    .into_iter()
    .map(|(variable, value)| (variable.to_owned(), value))
    .chain(off)
    .map(|(variable, value)| (variable, Redacted::new(value)))
    .collect()
}

/// Returns the folder of Floci in the workspace's service data, or a
/// stand-in when the plan was not told where the service data lies.
fn floci_dir(inputs: &Inputs<'_>) -> PathBuf {
    inputs
        .native
        .data
        .as_ref()
        .map_or_else(|| PathBuf::from("/services/aws"), ServiceData::aws)
}

/// Returns the server that `mxv-aws` runs, found in `dirs` with `env` in
/// `cwd`: the `floci-aws` of PATH when there is one, whether or not mxv admits
/// it, and otherwise the `rustack` of PATH.
pub(super) fn lookup(
    dirs: &[PathBuf],
    env: &[(String, String)],
    cwd: &Path,
) -> Result<FoundBinary, BinaryRefusal> {
    lookup_with(phase::sandbox_unavailable(), dirs, env, cwd)
}

/// Returns what [`lookup`] does on a machine that offers no sandbox for the
/// reason `no_sandbox`, or that offers one when it is `None`. Without a
/// sandbox it refuses a `floci-aws` before it reads the file.
fn lookup_with(
    no_sandbox: Option<String>,
    dirs: &[PathBuf],
    env: &[(String, String)],
    cwd: &Path,
) -> Result<FoundBinary, BinaryRefusal> {
    let floci = HostServer::Floci.program();
    let server = match (host_binary::find_program(dirs, floci), no_sandbox) {
        (Some(_), Some(reason)) => {
            return Err(BinaryRefusal {
                code: BinaryRefusalCode::NoSandbox,
                program: floci,
                message: format!(
                    "mxv runs `{floci}` only in its sandbox, which this machine does not offer, because {reason}; take `{floci}` off PATH, and `mxv-aws` runs the `rustack` on PATH, 0.12.2 or later, in its place"
                ),
            });
        }
        (Some(_), None) => HostServer::Floci,
        (None, _) => HostServer::Rustack,
    };
    host_binary::find_in(server, dirs, Some(env), cwd)
}
