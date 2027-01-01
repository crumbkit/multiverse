//! The tests of `mxv-aws` on Floci, and of the choice between Floci and
//! Rustack.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use phase::{OwnServer, Permissions, ProbeCheck, StopSignal};

use super::super::Native;
use super::super::tests::{
    APP, CACHE_AND_MAIL, Host, OBJECTS, SHOP, app, binary_refusal, input, main_of, plan_from,
    plan_of, refusal, resolved, resolved_process,
};
use crate::host_binary::{BinaryRefusalCode, BinaryVersion, FoundBinary, HostServer};
use crate::manifest::Manifest;
use crate::phase_plan::{Built, CallerEnvironment, PHASE_SETS};
use crate::provision::Spec;

/// The services of Floci 2.7.0 that have an `enabled` setting, as the
/// `floci.services` table of its `src/main/resources/application.yml` at
/// tag 2.7.0 names them, each with its own `enabled` key, in that file's
/// order. Its `duck` entry has no `enabled` key: it names the container
/// that Athena queries run in.
const FLOCI_2_7_0_SERVICES: &[&str] = &[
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

/// The services that mxv turns on when it runs Floci: S3, SQS, KMS and SES,
/// IAM, whose setting also turns on STS, and Route 53, where a program puts
/// a domain's DKIM records.
const FLOCI_SERVED: &[&str] = &["dynamodb", "s3", "sqs", "kms", "ses", "iam", "route53"];

/// Returns what a plan of [`OBJECTS`] needs of `host` when the plan found
/// a pinned Floci at `bin/floci-aws`, which no fake file can stand in for,
/// because mxv admits Floci only by the digest of a real build.
fn with_floci(host: &Host) -> Native {
    Native {
        aws: Some(Ok(FoundBinary {
            server: HostServer::Floci,
            program: "floci-aws",
            path: host.path("bin/floci-aws"),
            version: BinaryVersion::parse("2.7.0").unwrap(),
            companions: Vec::new(),
        })),
        data: Some(host.data()),
        ..Native::default()
    }
}

#[test]
fn mxv_aws_runs_a_pinned_floci_on_its_port_with_mxvs_variables_and_its_state_in_the_service_data() {
    let host = Host::new();
    let built = plan_of(OBJECTS, with_floci(&host)).unwrap();
    let main = main_of(&built, "mxv-aws");
    let program = host.path("bin/floci-aws").display().to_string();
    assert_eq!(main.run.first(), Some(&program));
    assert_eq!(
        main.port.as_ref().map(|port| port.as_str()),
        Some("mxv-aws")
    );
    assert!(matches!(
        &main.ready.as_ref().unwrap().check,
        ProbeCheck::Http { path, .. } if path == "/_floci/health"
    ));
    assert_eq!(main.stop.signal, StopSignal::Term);
    assert_eq!(input(&built, "mxv-aws", "version"), "2.7.0");
    assert_eq!(
        input(&built, "mxv-aws", "services"),
        "dynamodb,s3,sqs,kms,ses,iam,route53"
    );
    let aws = host.path("data/aws");
    let expected = [
        ("QUARKUS_HTTP_HOST", "127.0.0.1".to_owned()),
        ("QUARKUS_HTTP_PORT", "41006".to_owned()),
        ("FLOCI_PORT", "41006".to_owned()),
        ("FLOCI_BASE_URL", "http://127.0.0.1:41006".to_owned()),
        ("FLOCI_DNS_BRIDGE_LISTENER_ENABLED", "false".to_owned()),
        ("FLOCI_TLS_ENABLED", "false".to_owned()),
        (
            "DOCKER_HOST",
            format!("unix://{}", aws.join("docker.sock").display()),
        ),
        (
            "FLOCI_STORAGE_PERSISTENT_PATH",
            aws.join("state").display().to_string(),
        ),
        // mxv runs no Lambda functions, and gives no workspace port 1.
        (
            "FLOCI_SERVICES_LAMBDA_RUNTIME_API_BASE_PORT",
            "1".to_owned(),
        ),
        ("FLOCI_SERVICES_LAMBDA_RUNTIME_API_MAX_PORT", "1".to_owned()),
    ];
    let mut vars = resolved(&built, "mxv-aws");
    assert_eq!(
        vars.remove("FLOCI_SERVICES_EC2_ENABLED").as_deref(),
        Some("false")
    );
    vars.retain(|name, _| !(name.starts_with("FLOCI_SERVICES_") && name.ends_with("_ENABLED")));
    assert_eq!(
        vars,
        expected
            .into_iter()
            .map(|(name, value)| (name.to_owned(), value))
            .collect::<BTreeMap<_, _>>()
    );
    assert!(!aws.join("docker.sock").exists());
    let web = resolved(&built, "web");
    assert_eq!(web["AWS_ENDPOINT_URL_S3"], "http://127.0.0.1:41006");
}

#[test]
fn a_declared_role_reaches_mxv_provision_on_floci_alone_and_leaves_mxv_aws_as_it_was() {
    let with_role = format!("{OBJECTS}\n[service.identity]\nkind = \"sts\"\nroles.orders = {{}}\n");
    let without_role = with_role.replace("roles.orders = {}\n", "");
    let argument = |built: &Built| main_of(built, "mxv-provision").run.last().unwrap().clone();

    let host = Host::new();
    let floci = plan_of(&with_role, with_floci(&host)).unwrap();
    let floci_without = plan_of(&without_role, with_floci(&host)).unwrap();
    let spec = Spec::parse(&argument(&floci)).unwrap();
    assert_eq!(spec.roles.iter().collect::<Vec<_>>(), ["orders"]);
    assert_eq!(
        floci.plan.app(&app("mxv-aws")),
        floci_without.plan.app(&app("mxv-aws"))
    );

    host.rustack("0.12.2");
    let rustack = plan_of(&with_role, host.native_of(&with_role)).unwrap();
    let rustack_without = plan_of(&without_role, host.native_of(&without_role)).unwrap();
    assert_eq!(argument(&rustack), argument(&rustack_without));
    assert!(!argument(&rustack).contains("orders"));
}

#[test]
fn a_floci_of_another_build_fails_up_before_any_unit_starts_even_beside_a_rustack() {
    let host = Host::new();
    host.rustack("0.12.2");
    host.program("floci-aws", "Floci 2.7.0");
    let unrunnable = refusal(plan_of(OBJECTS, host.native_of(OBJECTS)));
    assert_eq!(
        binary_refusal(&unrunnable),
        (BinaryRefusalCode::TooOld, "floci-aws")
    );
    assert_eq!(unrunnable.unit.as_deref(), Some("mxv-aws"));
    assert!(
        unrunnable.message.contains("Floci 2.7.0"),
        "{}",
        unrunnable.message
    );
}

#[test]
fn with_no_floci_on_path_mxv_aws_runs_rustack_as_before() {
    let host = Host::new();
    host.rustack("0.12.2");
    let native = host.native_of(OBJECTS);
    assert!(
        matches!(&native.aws, Some(Ok(found)) if found.server == HostServer::Rustack),
        "{:?}",
        native.aws
    );
    let built = plan_of(OBJECTS, native).unwrap();
    let program = host.path("bin/rustack").display().to_string();
    assert_eq!(main_of(&built, "mxv-aws").run, [program.as_str()]);
    assert!(
        resolved(&built, "mxv-aws").contains_key("GATEWAY_LISTEN"),
        "{:?}",
        resolved(&built, "mxv-aws")
    );
    assert!(built.plan.app(&app("mxv-aws")).is_some());
}

#[test]
fn a_program_named_floci_beside_a_rustack_is_floci_s_cli_and_mxv_aws_runs_rustack() {
    let host = Host::new();
    host.rustack("0.12.2");
    host.program("floci", "Floci CLI");
    let native = host.native_of(OBJECTS);
    assert!(
        matches!(&native.aws, Some(Ok(found)) if found.server == HostServer::Rustack),
        "{:?}",
        native.aws
    );
    let built = plan_of(OBJECTS, native).unwrap();
    let program = host.path("bin/rustack").display().to_string();
    assert_eq!(main_of(&built, "mxv-aws").run, [program.as_str()]);
}

/// Returns each variable, as its app and name, that `built` resolves for a
/// process of one of mxv's own apps and that phase sets itself.
fn phase_sets_in(built: &Built) -> Vec<(String, String)> {
    let mut found = Vec::new();
    for plan in built.plan.apps() {
        let name = plan.name.as_str();
        if !name.starts_with("mxv-") {
            continue;
        }
        for process in &plan.processes {
            let names = resolved_process(built, name, &process.name).into_keys();
            found.extend(
                names
                    .filter(|variable| PHASE_SETS.contains(&variable.as_str()))
                    .map(|variable| (name.to_owned(), variable)),
            );
        }
    }
    found
}

#[test]
fn no_native_service_on_floci_or_rustack_resolves_a_variable_that_phase_sets_itself() {
    let host = Host::new();
    host.postgres("18.6");
    host.redis("8.10.3");
    host.mailpit("1.27.6");
    host.mysql("9.7.4");
    host.rustack("0.12.2");
    host.data().ensure_secret().unwrap();
    let mut checked = Vec::new();
    for text in [APP, CACHE_AND_MAIL, SHOP, OBJECTS] {
        let built = plan_of(text, host.native_of(text)).unwrap();
        checked.extend(built.plan.apps().iter().map(|plan| plan.name.to_string()));
        assert_eq!(phase_sets_in(&built), [], "{text}");
    }
    let mut native = with_floci(&host);
    native.secret = host.native_of(OBJECTS).secret;
    let built = plan_of(OBJECTS, native).unwrap();
    assert!(main_of(&built, "mxv-aws").run[0].ends_with("floci-aws"));
    assert_eq!(phase_sets_in(&built), []);
    for own in [
        "mxv-postgres",
        "mxv-redis",
        "mxv-smtp",
        "mxv-mysql",
        "mxv-aws",
        "mxv-provision",
    ] {
        assert!(
            checked.iter().any(|name| name == own),
            "{own} in {checked:?}"
        );
    }
}

#[test]
fn floci_receives_a_false_enabled_variable_for_each_service_but_the_kinds_iam_and_route_53() {
    let host = Host::new();
    let built = plan_of(OBJECTS, with_floci(&host)).unwrap();
    let vars = resolved(&built, "mxv-aws");
    let switches: BTreeMap<&str, &str> = vars
        .iter()
        .filter(|(name, _)| name.starts_with("FLOCI_SERVICES_") && name.ends_with("_ENABLED"))
        .map(|(name, value)| (name.as_str(), value.as_str()))
        .collect();
    let off: Vec<String> = FLOCI_2_7_0_SERVICES
        .iter()
        .filter(|service| !FLOCI_SERVED.contains(service))
        .map(|service| {
            format!(
                "FLOCI_SERVICES_{}_ENABLED",
                service.replace('-', "_").to_uppercase()
            )
        })
        .collect();
    let expected: BTreeMap<&str, &str> = off.iter().map(|name| (name.as_str(), "false")).collect();
    assert_eq!(switches, expected);
    assert_eq!(
        expected.len(),
        FLOCI_2_7_0_SERVICES.len() - FLOCI_SERVED.len()
    );
    for (name, value) in [
        ("FLOCI_DNS_BRIDGE_LISTENER_ENABLED", "false"),
        ("FLOCI_TLS_ENABLED", "false"),
    ] {
        assert_eq!(vars.get(name).map(String::as_str), Some(value), "{name}");
    }
}

#[test]
fn a_kind_added_to_the_manifest_leaves_the_plan_of_mxv_aws_on_floci_unchanged() {
    let host = Host::new();
    let one = "[service.files]\nkind = \"s3\"\nbuckets = [\"mxv-test-files\"]\n";
    let two = format!("{one}\n[service.tokens]\nkind = \"sts\"\n");
    let before = plan_of(one, with_floci(&host)).unwrap();
    let after = plan_of(&two, with_floci(&host)).unwrap();
    assert_eq!(
        before.plan.app(&app("mxv-aws")).unwrap(),
        after.plan.app(&app("mxv-aws")).unwrap()
    );
    assert_eq!(resolved(&before, "mxv-aws"), resolved(&after, "mxv-aws"));
}

#[test]
fn floci_runs_in_its_service_data_folder_so_no_file_of_the_checkout_configures_it() {
    let host = Host::new();
    let built = plan_of(OBJECTS, with_floci(&host)).unwrap();
    let plan = built.plan.app(&app("mxv-aws")).unwrap();
    assert_eq!(
        plan.source,
        phase::Source::checkout(host.path("data/aws"), None)
    );
    assert_eq!(main_of(&built, "mxv-aws").cwd, None);
}

#[test]
fn floci_keeps_its_java_temporary_files_in_the_service_data() {
    let host = Host::new();
    let built = plan_of(OBJECTS, with_floci(&host)).unwrap();
    let program = host.path("bin/floci-aws").display().to_string();
    let tmpdir = format!("-Djava.io.tmpdir={}", host.path("data/aws/tmp").display());
    assert_eq!(
        main_of(&built, "mxv-aws").run,
        [program.as_str(), tmpdir.as_str()]
    );
}

#[test]
fn floci_runs_in_the_sandbox_with_its_own_folder_its_own_port_and_no_connection() {
    let host = Host::new();
    let built = plan_of(OBJECTS, with_floci(&host)).unwrap();
    let plan = built.plan.app(&app("mxv-aws")).unwrap();
    let mut expected = Permissions::default();
    expected.write = ["state".to_owned(), "tmp".to_owned()].into();
    expected.listen = ["mxv-aws".parse().unwrap()].into();
    assert_eq!(plan.permissions, Some(expected));
    assert_eq!(plan.own_server, Some(OwnServer::new(true)));
    for other in built.plan.apps() {
        if other.name.as_str() != "mxv-aws" {
            assert_eq!(other.own_server, None, "{}", other.name);
        }
    }
}

#[test]
fn a_docker_host_of_the_users_shell_does_not_reach_floci() {
    let host = Host::new();
    let caller = CallerEnvironment::from_vars([
        (OsString::from("PATH"), host.path("bin").into_os_string()),
        (
            OsString::from("DOCKER_HOST"),
            OsString::from("unix:///var/run/docker.sock"),
        ),
        (
            OsString::from("DOCKER_CONTEXT"),
            OsString::from("desktop-linux"),
        ),
    ]);
    let built = plan_from(OBJECTS, with_floci(&host), &caller).unwrap();
    let vars = resolved(&built, "mxv-aws");
    let docker: Vec<(&str, &str)> = vars
        .iter()
        .filter(|(name, _)| name.starts_with("DOCKER"))
        .map(|(name, value)| (name.as_str(), value.as_str()))
        .collect();
    let nowhere = format!("unix://{}", host.path("data/aws/docker.sock").display());
    assert_eq!(docker, [("DOCKER_HOST", nowhere.as_str())]);
}

/// The plan of `mxv-aws` on Rustack, as mxv wrote it before Floci ran in the
/// sandbox, with `{program}` in place of the path of `rustack`.
const RUSTACK_PLAN: &str = r#"{"name":"mxv-aws","runner":"host","source":{"checkout":{"dir":"/work/triage/app","build":null}},"ports":{"mxv-aws":41006},"processes":[{"name":"main","kind":"long-running","run":["{program}"],"depends":[],"cwd":null,"env":["GATEWAY_LISTEN","SERVICES"],"inputs":{"services":"dynamodb,s3,sqs,kms,ses,sts","version":"0.12.2"},"port":"mxv-aws","publish":{},"volumes":{},"ready":{"check":{"http":{"path":"/_localstack/health"}},"period_ms":10000,"timeout_ms":1000,"success_threshold":1,"failure_threshold":3},"ready_timeout_ms":180000,"restart":{"policy":"no"},"stop":{"signal":"TERM","grace_ms":5000}}],"depends":[],"permissions":null,"overrides":[],"container":{"mounts":[],"caches":{},"user":null}}"#;

#[test]
fn the_plan_of_rustack_stays_byte_for_byte_as_it_was_and_runs_outside_the_sandbox() {
    let host = Host::new();
    host.rustack("0.12.2");
    let built = plan_of(OBJECTS, host.native_of(OBJECTS)).unwrap();
    let program = host.path("bin/rustack").display().to_string();
    assert_eq!(
        serde_json::to_string(built.plan.app(&app("mxv-aws")).unwrap()).unwrap(),
        RUSTACK_PLAN.replace("{program}", &program)
    );
}

#[test]
fn a_machine_without_a_sandbox_refuses_floci_before_any_unit_starts_and_names_rustack() {
    let host = Host::new();
    host.rustack("0.12.2");
    host.program("floci-aws", "Floci 2.7.0");
    let reason = "the kernel offers no Landlock";
    let look = |dirs: &[PathBuf]| {
        super::lookup_with(Some(reason.to_owned()), dirs, &[], &host.path("work"))
    };
    let native = Native {
        aws: Some(look(&[host.path("bin")])),
        data: Some(host.data()),
        ..Native::default()
    };
    let unrunnable = refusal(plan_of(OBJECTS, native));
    assert_eq!(
        binary_refusal(&unrunnable),
        (BinaryRefusalCode::NoSandbox, "floci-aws")
    );
    assert_eq!(
        BinaryRefusalCode::NoSandbox.as_str(),
        "mxv::service::sandbox_unavailable"
    );
    assert_eq!(unrunnable.unit.as_deref(), Some("mxv-aws"));
    for says in [reason, "take `floci-aws` off PATH", "`rustack`"] {
        assert!(
            unrunnable.message.contains(says),
            "{says} in {}",
            unrunnable.message
        );
    }

    // The next step that the message names works: without the `floci-aws`,
    // the same machine runs Rustack.
    std::fs::remove_file(host.path("bin/floci-aws")).unwrap();
    assert_eq!(
        look(&[host.path("bin")]).unwrap().server,
        HostServer::Rustack
    );
}

#[test]
fn no_manifest_can_ask_for_what_the_sandbox_allows_mxvs_own_server() {
    let parsed = |permissions: &str, key: &str| {
        let text = format!(
            "[processes.web]\nargv = [\"web\"]\n{key}\n[processes.web.permissions]\n{permissions}\n"
        );
        Manifest::parse(&text, Path::new("/repo/mxv.toml"))
    };
    assert!(parsed("", "").is_ok());
    for key in ["own_server = true", "graalvm_signals = true"] {
        assert!(parsed(key, "").is_err(), "{key}");
        assert!(parsed("", key).is_err(), "{key}");
    }
}

#[test]
fn a_manifest_that_names_flocis_folder_as_a_write_path_is_refused() {
    let host = Host::new();
    let folder = host.path("data/aws/state").display().to_string();
    let text = format!(
        "{OBJECTS}\n[processes.writer]\nargv = [\"writer\"]\npermissions = {{ write = [{folder:?}] }}\n"
    );
    assert!(
        Manifest::parse(&text, Path::new("/repo/mxv.toml")).is_err(),
        "{text}"
    );
}
