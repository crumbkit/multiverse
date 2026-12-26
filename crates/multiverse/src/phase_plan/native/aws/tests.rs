//! The tests of `mxv-aws` on Floci, and of the choice between Floci and
//! Rustack.

use std::collections::BTreeMap;

use phase::{ProbeCheck, StopSignal};

use super::super::Native;
use super::super::tests::{
    APP, CACHE_AND_MAIL, Host, OBJECTS, SHOP, app, binary_refusal, input, main_of, plan_of,
    refusal, resolved, resolved_process,
};
use crate::host_binary::{BinaryRefusalCode, BinaryVersion, FoundBinary, HostServer};
use crate::phase_plan::{Built, PHASE_SETS};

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
const FLOCI_SERVED: &[&str] = &["s3", "sqs", "kms", "ses", "iam", "route53"];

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
        "s3,sqs,kms,ses,iam,route53"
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
        ("TMPDIR", aws.join("tmp").display().to_string()),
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
