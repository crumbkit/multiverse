//! The host app `mxv-aws`, which runs the host's `floci-aws`, or without one
//! its `rustack`, for every s3, sqs, kms, ses and sts service of a workspace
//! on one port.
//!
//! A `floci-aws` anywhere on PATH wins over a `rustack`, and mxv admits it
//! only when its file is one of the Floci 2.7.0 builds that mxv pins; any
//! other build fails the plan, and mxv never falls back to Rustack past
//! it. With no `floci-aws` on PATH, `mxv-aws` runs Rustack 0.12.2 or later.

use std::path::{Path, PathBuf};

use phase::{ProbeCheck, Source};

use super::super::services::Planned;
use super::super::{Inputs, Unrunnable};
use super::{SERVICES_INPUT, binary, server_app, version_input};
use crate::disk::service_data::{AWS_STATE_DIR, AWS_TMP_DIR, ServiceData};
use crate::host_binary::{self, BinaryRefusal, FoundBinary, HostServer};
use crate::redacted::Redacted;
use crate::service::{Backend, HOST, ServiceKind};

#[cfg(test)]
mod tests;

/// The kinds that `mxv-aws` always serves, as Rustack's `SERVICES` names
/// them. It serves all five whichever the manifest declares, so adding a
/// kind of the five leaves its plan, and the data in its memory, unchanged.
/// A Rustack built without one of them exits at once and names it.
const RUSTACK_SERVICES: &str = "s3,sqs,kms,ses,sts";

/// The path of Rustack's health check, which answers once every service it
/// serves is ready.
const RUSTACK_HEALTH: &str = "/_localstack/health";

/// The path of Floci's health check, which answers once Floci serves.
const FLOCI_HEALTH: &str = "/_floci/health";

/// The variable that names the directory where Rustack writes an S3 object
/// over 512 KiB, which `mxv-aws` receives from the caller when it is set.
const TMPDIR: &str = "TMPDIR";

/// The services of Floci 2.7.0 that have an `enabled` setting, as the
/// `floci.services` table of its `src/main/resources/application.yml`
/// at tag 2.7.0 names them. Floci reads each one's setting from the
/// variable `FLOCI_SERVICES_<NAME>_ENABLED`, its name in capitals with `_`
/// for `-`.
const FLOCI_SERVICES: &[&str] = &[
    "ssm",
    "sqs",
    "s3",
    "dynamodb",
    "sns",
    "lambda",
    "apigateway",
    "apigatewayv2",
    "iam",
    "msk",
    "amazonmq",
    "kinesis-analytics",
    "elasticache",
    "memorydb",
    "redshift",
    "rds",
    "rds-data",
    "dsql",
    "redshift-data",
    "redshift-serverless",
    "neptune",
    "eventbridge",
    "eventbridgev2",
    "cloudmap",
    "emr",
    "wafv2",
    "scheduler",
    "cloudwatchlogs",
    "cloudwatchmetrics",
    "paymentcryptography",
    "secretsmanager",
    "kinesis",
    "firehose",
    "kms",
    "cognito",
    "stepfunctions",
    "swf",
    "cloudformation",
    "acm",
    "athena",
    "glue",
    "ses",
    "opensearch",
    "ec2",
    "ecs",
    "appconfig",
    "appconfigdata",
    "ecr",
    "ui",
    "bedrock",
    "bedrock-runtime",
    "eks",
    "mwaa",
    "elb",
    "elbv2",
    "codebuild",
    "sagemaker",
    "batch",
    "codedeploy",
    "codepipeline",
    "autoscaling",
    "applicationautoscaling",
    "elasticbeanstalk",
    "backup",
    "fis",
    "route53",
    "transfer",
    "textract",
    "comprehend",
    "rekognition",
    "translate",
    "pricing",
    "transcribe",
    "ce",
    "cur",
    "bcm-pricing-calculator",
    "timestream-influxdb",
    "bcm-data-exports",
    "oam",
    "cloudtrail",
    "lightsail",
    "cloudcontrol",
    "resourceexplorer2",
    "cloudfront",
    "appsync",
    "s3vectors",
    "s3tables",
    "iot",
    "iotdata",
    "cloudhsmv2",
    "efs",
    "ec2instanceconnect",
    "organizations",
    "rum",
    "networkfirewall",
    "servicecatalog",
    "guardduty",
    "emrserverless",
    "emrcontainers",
    "ssoadmin",
    "ssooidc",
    "macie2",
    "kinesisvideo",
    "observabilityadmin",
    "account",
    "controlcatalog",
    "accessanalyzer",
    "identitystore",
    "budgets",
    "inspector2",
    "securityhub",
    "detective",
    "controltower",
    "route53resolver",
    "connect",
    "appintegrations",
    "dlm",
    "signer",
    "xray",
    "cognitoidentity",
    "globalaccelerator",
    "datasync",
    "aps",
    "lakeformation",
    "resource-groups",
    "tagging",
    "pipes",
    "configservice",
    "docdb",
    "bedrock-agent-core",
    "bedrock-agent-core-control",
    "servicequotas",
    "verifiedpermissions",
    "ram",
    "codegurureviewer",
    "codeartifact",
    "quicksight",
    "marketplace",
    "dms",
];

/// The services of [`FLOCI_SERVICES`] that mxv turns on whichever kinds the
/// manifest declares, so adding a kind leaves the plan unchanged: S3, SQS,
/// KMS and SES; IAM, whose setting also turns on STS, which has none of its
/// own, and where a program creates the role that it assumes; and Route 53,
/// where a program puts the DKIM records that verify a domain for SES.
const FLOCI_SERVED: &[&str] = &["s3", "sqs", "kms", "ses", "iam", "route53"];

/// The file in Floci's directory that `DOCKER_HOST` names, which nothing
/// creates.
const NO_DOCKER: &str = "docker.sock";

/// Returns the host app `mxv-aws`, which runs the server that the plan
/// found, Floci or Rustack, on 127.0.0.1 and the port `mxv-aws`, serving
/// S3, SQS, KMS, SES and STS there whichever of them the manifest declares.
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
    }
    for main in &mut plan.processes {
        main.env = vars.iter().map(|(variable, _)| variable.clone()).collect();
    }
    Ok((plan, vars))
}

/// Returns the variables of Rustack on `port`: its address and the five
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
/// it returns, such as a queue's URL, and turn on S3, SQS, KMS, SES, IAM
/// with STS, and Route 53: each other service of [`FLOCI_SERVICES`] gets the setting
/// `false`, and so do Floci's DNS bridge listener and its TLS listener.
/// `DOCKER_HOST` names a socket that does not exist.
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
        ("TMPDIR", dir.join(AWS_TMP_DIR).display().to_string()),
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
    let server = if host_binary::find_program(dirs, HostServer::Floci.program()).is_some() {
        HostServer::Floci
    } else {
        HostServer::Rustack
    };
    host_binary::find_in(server, dirs, Some(env), cwd)
}
