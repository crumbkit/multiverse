//! End-to-end tests of a manifest's local AWS services: `up` starts
//! `mxv-services`, which serves DynamoDB in memory on the host, and
//! `mxv-aws`, which runs the host's `rustack` for S3, SQS, KMS, SES and
//! STS on one port, provisions the declared resources, and gives a process that
//! needs the services the AWS SDKs' variables. No test needs Docker. The
//! tests that need Rustack use the `rustack` that the test runner's PATH
//! holds, and skip with a line that says so when it holds none, unless
//! `MXV_REQUIRE_HOST_BINARIES` is set, as CI sets it after it installs
//! Rustack.

#![cfg(test)]
#![expect(
    clippy::disallowed_methods,
    reason = "the tests read the files and directories that they and the code under test write, read the test runner's PATH, run curl and connect to ports that they or the code under test listen on"
)]
#![expect(
    clippy::disallowed_macros,
    reason = "the tests print on standard output why they skip, which the test runner shows"
)]

#[path = "support/grants.rs"]
mod grants;
#[path = "support/git.rs"]
mod support;
#[path = "support/ports.rs"]
mod test_ports;

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;
use snapbox::cmd::Command;
use tempfile::TempDir;

use crate::support::{GIT_ENV, PATH, repository};
use crate::test_ports::PortBlock;

/// Writes `text` to the file at `path`, as a person working in a checkout
/// would.
fn write(path: &Path, text: &str) {
    fs::write(path, text).unwrap();
}

/// Returns the directory of the test runner's PATH that holds `rustack`,
/// or `None`, and says that the test skips, when none does and
/// `MXV_REQUIRE_HOST_BINARIES` is unset.
fn rustack_directory(test: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let found = std::env::split_paths(&path).find(|dir| dir.join("rustack").is_file());
    if found.is_none() {
        assert!(
            std::env::var_os("MXV_REQUIRE_HOST_BINARIES").is_none(),
            "{test}: no directory of PATH holds rustack"
        );
        println!("skipping {test}: no directory of PATH holds rustack");
    }
    found
}

/// A temporary directory with a repository, a workspace root, state and
/// config directories, a temporary directory for the workspace's apps, and
/// one workspace, which it stops when it drops.
struct Setup {
    /// The temporary directory.
    dir: TempDir,
    /// The workspace's name.
    name: String,
    /// The PATH of each run of mxv: the directory of the host's `rustack`,
    /// when the test uses one, then git's.
    path: String,
    /// The block of host ports that the state directory allocates from.
    ports: PortBlock,
}

impl Setup {
    /// Creates the workspace `name` with `manifest` as its `mxv.toml`, whose
    /// runs of mxv find `rustack` in `rustack`, when it is given.
    fn new(name: &str, manifest: &str, rustack: Option<&Path>) -> Self {
        // The sandbox denies the per-user temporary directory, so the
        // test's files lie in the build's target directory.
        let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
        repository(&dir.path().canonicalize().unwrap());
        let path = rustack.map_or_else(
            || PATH.to_owned(),
            |dir| format!("{}:{PATH}", dir.display()),
        );
        let setup = Self {
            dir,
            name: name.to_owned(),
            path,
            ports: PortBlock::claim(),
        };
        let config = setup.root().join("config/mxv/config.toml");
        fs::create_dir_all(config.parent().unwrap()).unwrap();
        fs::create_dir_all(setup.tmp()).unwrap();
        write(&config, &setup.ports.config_line());
        let (exit, document) = setup.json(&["new", name, "--repo", "app"]);
        assert_eq!(exit, 0, "{document}");
        setup.write_manifest(manifest);
        setup
    }

    fn root(&self) -> PathBuf {
        self.dir.path().canonicalize().unwrap()
    }

    fn checkout(&self) -> PathBuf {
        self.root().join("workspaces").join(&self.name).join("app")
    }

    /// The `TMPDIR` of each run of mxv, which `mxv-aws` receives.
    fn tmp(&self) -> PathBuf {
        self.root().join("tmp")
    }

    fn write_manifest(&self, manifest: &str) {
        write(&self.checkout().join("mxv.toml"), manifest);
    }

    /// Returns the command `mxv <args>` with temporary XDG directories and
    /// an AWS profile and access key in its environment, which no process
    /// of the workspace may receive.
    fn command(&self, args: &[&str]) -> Command {
        let root = self.root();
        grants::before(&root.join("state/mxv"), args);
        Command::new(env!("CARGO_BIN_EXE_mxv"))
            .args(args)
            .current_dir(&root)
            .env_clear()
            .env("PATH", &self.path)
            .envs(GIT_ENV.iter().copied())
            .env("HOME", &root)
            .env("TMPDIR", self.tmp())
            .env("XDG_CONFIG_HOME", root.join("config"))
            .env("XDG_STATE_HOME", root.join("state"))
            .env("XDG_DATA_HOME", root.join("data"))
            .env("MXV_ROOT", root.join("workspaces"))
            .env("AWS_PROFILE", "production")
            .env("AWS_ACCESS_KEY_ID", "not-a-real-key")
            .env("AWS_REGION", "eu-west-1")
    }

    /// Runs `mxv` with `args` and `--json`, and returns the exit code and
    /// the JSON document.
    fn json(&self, args: &[&str]) -> (i32, Value) {
        let output = self.command(args).arg("--json").output().unwrap();
        let document = serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
            panic!(
                "{args:?} printed no JSON ({error}): {}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            )
        });
        (output.status.code().unwrap(), document)
    }

    /// Runs `mxv up` and asserts that it succeeded.
    fn up(&self) -> Value {
        let (exit, document) = self.json(&["up", "-w", &self.name]);
        assert_eq!(exit, 0, "{document}");
        document
    }

    /// Runs `mxv down` and asserts that it succeeded.
    fn down(&self) -> Value {
        let (exit, document) = self.json(&["down", "-w", &self.name]);
        assert_eq!(exit, 0, "{document}");
        document
    }

    /// Returns the host port that the workspace holds for `port`.
    fn port(&self, port: &str) -> u16 {
        let (_, shown) = self.json(&["show", &self.name]);
        u16::try_from(shown["data"][0]["ports"][port].as_u64().unwrap()).unwrap()
    }

    /// Returns `http://127.0.0.1:<port>` of the workspace's `mxv-aws`.
    fn aws(&self) -> String {
        format!("http://127.0.0.1:{}", self.port("mxv-aws"))
    }
}

impl Drop for Setup {
    fn drop(&mut self) {
        let _ = self.json(&["down", "-w", &self.name]);
    }
}

/// Runs `curl -sS` with `args` and returns the HTTP status it wrote with
/// `-w '%{http_code}'` and the body.
fn curl(args: &[&str]) -> (String, String) {
    let output = Command::new("curl")
        .args(["-sS", "-o", "-", "-w", "\n%{http_code}"])
        .args(args)
        .env_clear()
        .env("PATH", PATH)
        .output()
        .unwrap();
    assert!(output.status.success(), "curl {args:?}: {output:?}");
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    let (body, status) = text.rsplit_once('\n').unwrap();
    (status.to_owned(), body.to_owned())
}

/// Returns the `ETag` of the object at `url`, as `HEAD` answers it.
fn etag(url: &str) -> String {
    let (status, head) = curl(&["-I", url]);
    assert_eq!(status, "200", "{head}");
    head.lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("etag")
                .then(|| value.trim().to_owned())
        })
        .unwrap_or_else(|| panic!("no ETag in {head}"))
}

/// A manifest of one s3 service with the bucket `mxv-test-files`.
const FILES: &str = "[service.files]\nkind = \"s3\"\nbuckets = [\"mxv-test-files\"]\n";

/// Returns the row of `name` in `document`.
fn row<'a>(document: &'a Value, name: &str) -> &'a Value {
    document["data"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["name"] == name)
        .unwrap_or_else(|| panic!("no row {name} in {document}"))
}

/// The script of the process `check`, which saves its environment and
/// reaches each backend with plain HTTP through curl: DynamoDB with a date
/// and an `Authorization` header that carries no real signature, as an
/// SDK sends them, and Rustack with no header at all.
const CHECK: &str = r#"set -e
env | sort > env.txt
curl -sSf -X POST "$AWS_ENDPOINT_URL_DYNAMODB" -H 'X-Amz-Date: 20260101T000000Z' -H 'Authorization: AWS4-HMAC-SHA256 Credential=test/20260101/us-east-1/dynamodb/aws4_request, SignedHeaders=host, Signature=0' -H 'X-Amz-Target: DynamoDB_20120810.DescribeTimeToLive' -H 'Content-Type: application/x-amz-json-1.0' -d "{\"TableName\":\"$STORE_TABLE\"}" > dynamodb.json
curl -sSf -o /dev/null -w '%{http_code}' -I "$AWS_ENDPOINT_URL_S3/$FILES_BUCKET" > s3.txt
curl -sSf -X POST "$AWS_ENDPOINT_URL_SQS" -H 'X-Amz-Target: AmazonSQS.GetQueueAttributes' -H 'Content-Type: application/x-amz-json-1.0' -d "{\"QueueUrl\":\"$JOBS_URL\",\"AttributeNames\":[\"VisibilityTimeout\"]}" > sqs.json
curl -sSf -X POST "$AWS_ENDPOINT_URL_KMS" -H 'X-Amz-Target: TrentService.DescribeKey' -H 'Content-Type: application/x-amz-json-1.1' -d "{\"KeyId\":\"$KEY_ALIAS\"}" > kms.json
echo checked
trap 'exit 0' TERM
sleep 600 & wait"#;

/// Returns a manifest with one service of each kind and the process
/// `check`, which needs all four, with `buckets` as the s3 service's
/// buckets.
fn manifest(buckets: &str) -> String {
    format!(
        r#"[service.store]
kind = "dynamodb"
tables.mxv-test-items = {{ hash = "pk:S", range = "sk:S", ttl = "expires" }}
env = {{ STORE_TABLE = "{{table.mxv-test-items}}", STORE_PORT = "{{port}}" }}

[service.files]
kind = "s3"
buckets = [{buckets}]
env = {{ FILES_BUCKET = "{{bucket.mxv-test-files}}", FILES_HOST = "{{host_port}}" }}

[service.jobs]
kind = "sqs"
queues.mxv-test-jobs = {{ visibility_timeout_seconds = 45 }}
env = {{ JOBS_URL = "{{queue_url.mxv-test-jobs}}" }}

[service.keys]
kind = "kms"
keys = ["mxv-test-key"]
env = {{ KEY_ALIAS = "{{key.mxv-test-key}}" }}

[processes.check]
argv = ["sh", "-c", {script}]
needs = ["store", "files", "jobs", "keys"]
ready = {{ log = "^checked$", timeout_seconds = 120 }}
"#,
        script = toml_string(CHECK)
    )
}

/// Returns `text` as a TOML basic string.
fn toml_string(text: &str) -> String {
    let mut quoted = String::from("\"");
    for character in text.chars() {
        match character {
            '"' => quoted.push_str("\\\""),
            '\\' => quoted.push_str("\\\\"),
            '\n' => quoted.push_str("\\n"),
            other => quoted.push(other),
        }
    }
    quoted.push('"');
    quoted
}

/// Returns the variables that `check` saved, by name.
fn saved_environment(setup: &Setup) -> Vec<(String, String)> {
    fs::read_to_string(setup.checkout().join("env.txt"))
        .unwrap()
        .lines()
        .filter_map(|line| line.split_once('='))
        .map(|(name, value)| (name.to_owned(), value.to_owned()))
        .collect()
}

/// Returns the log of the app `name`, whose path its status row names.
fn log_of(setup: &Setup, name: &str) -> String {
    let (_, status) = setup.json(&["status", "-w", &setup.name, "--long"]);
    let path = row(&status, name)["log"].as_str().unwrap().to_owned();
    fs::read_to_string(path).unwrap()
}

#[test]
fn up_starts_the_backends_provisions_every_resource_and_gives_a_process_only_mxvs_aws_variables() {
    let Some(rustack) = rustack_directory("up_starts_the_backends") else {
        return;
    };
    let name = "mxvtest-services";
    let setup = Setup::new(name, &manifest(r#""mxv-test-files""#), Some(&rustack));

    let (exit, document) = setup.json(&["up", "-w", name]);
    assert_eq!(exit, 0, "{document}");
    let names: Vec<&str> = document["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["mxv-services", "mxv-aws", "mxv-provision", "check"]);
    assert_eq!(row(&document, "mxv-services")["kind"], "process");
    assert_eq!(row(&document, "mxv-aws")["kind"], "process");
    assert_eq!(row(&document, "mxv-provision")["state"], "exited");
    assert_eq!(row(&document, "mxv-provision")["code"], 0);
    assert_eq!(row(&document, "check")["state"], "running");

    let dynamodb = setup.port("mxv-dynamodb");
    let aws = setup.port("mxv-aws");
    let environment = saved_environment(&setup);
    let aws_variables: Vec<(&str, &str)> = environment
        .iter()
        .filter(|(variable, _)| variable.starts_with("AWS_"))
        .map(|(variable, value)| (variable.as_str(), value.as_str()))
        .collect();
    let dynamodb_endpoint = format!("http://127.0.0.1:{dynamodb}");
    let aws_endpoint = format!("http://127.0.0.1:{aws}");
    assert_eq!(
        aws_variables,
        [
            ("AWS_ACCESS_KEY_ID", "test"),
            ("AWS_CONFIG_FILE", "/dev/null"),
            ("AWS_EC2_METADATA_DISABLED", "true"),
            ("AWS_ENDPOINT_URL", "http://127.0.0.1:9"),
            ("AWS_ENDPOINT_URL_DYNAMODB", dynamodb_endpoint.as_str()),
            ("AWS_ENDPOINT_URL_KMS", aws_endpoint.as_str()),
            ("AWS_ENDPOINT_URL_S3", aws_endpoint.as_str()),
            ("AWS_ENDPOINT_URL_SQS", aws_endpoint.as_str()),
            ("AWS_REGION", "us-east-1"),
            ("AWS_SECRET_ACCESS_KEY", "test"),
            ("AWS_SHARED_CREDENTIALS_FILE", "/dev/null"),
        ]
    );
    let value = |variable: &str| {
        environment
            .iter()
            .find(|(name, _)| name == variable)
            .map(|(_, value)| value.clone())
    };
    assert_eq!(value("STORE_TABLE").as_deref(), Some("mxv-test-items"));
    assert_eq!(value("STORE_PORT"), Some(dynamodb.to_string()));
    assert_eq!(value("FILES_BUCKET").as_deref(), Some("mxv-test-files"));
    assert_eq!(value("FILES_HOST"), Some(format!("127.0.0.1:{aws}")));
    assert_eq!(
        value("JOBS_URL"),
        Some(format!("http://127.0.0.1:{aws}/000000000000/mxv-test-jobs"))
    );
    assert_eq!(value("KEY_ALIAS").as_deref(), Some("alias/mxv-test-key"));

    // The process reached each backend and found each resource that
    // mxv-provision created.
    let read = |file: &str| fs::read_to_string(setup.checkout().join(file)).unwrap();
    let ttl: Value = serde_json::from_str(&read("dynamodb.json")).unwrap();
    assert_eq!(ttl["TimeToLiveDescription"]["TimeToLiveStatus"], "ENABLED");
    assert_eq!(ttl["TimeToLiveDescription"]["AttributeName"], "expires");
    assert_eq!(read("s3.txt"), "200");
    let queue: Value = serde_json::from_str(&read("sqs.json")).unwrap();
    assert_eq!(queue["Attributes"]["VisibilityTimeout"], "45");
    let key: Value = serde_json::from_str(&read("kms.json")).unwrap();
    assert_eq!(key["KeyMetadata"]["KeySpec"], "SYMMETRIC_DEFAULT");

    let provisioned = log_of(&setup, "mxv-provision");
    assert!(
        provisioned.contains("created the table mxv-test-items, with expiry on `expires`"),
        "{provisioned}"
    );
    assert!(
        provisioned.contains("created the key alias/mxv-test-key"),
        "{provisioned}"
    );

    // `show` lists each service's variables with the ports `up` gave.
    let (_, shown) = setup.json(&["show", name, "--long"]);
    assert_eq!(
        shown["data"][0]["services"]["jobs"]["AWS_ENDPOINT_URL_SQS"],
        aws_endpoint
    );

    // A second `up` finds everything running and changes nothing.
    let (exit, document) = setup.json(&["up", "-w", name]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(row(&document, "mxv-provision")["state"], "exited");
    assert_eq!(row(&document, "mxv-provision")["code"], 0);

    // A changed resource list runs the provisioning again, which finds the
    // resources it made before and creates only the new bucket.
    setup.write_manifest(&manifest(r#""mxv-test-files", "mxv-test-more""#));
    let (exit, document) = setup.json(&["up", "-w", name]);
    assert_eq!(exit, 0, "{document}");
    let provisioned = log_of(&setup, "mxv-provision");
    for line in [
        "the table mxv-test-items exists already",
        "the bucket mxv-test-files exists already",
        "created the bucket mxv-test-more",
        "the queue mxv-test-jobs exists already, and has the declared attributes",
        "the key alias/mxv-test-key exists already",
    ] {
        assert!(provisioned.contains(line), "{line}: {provisioned}");
    }

    setup.down();
    let (_, status) = setup.json(&["status", "-w", name]);
    assert_eq!(row(&status, "mxv-aws")["state"], "stopped", "{status}");
    assert!(
        std::net::TcpStream::connect(("127.0.0.1", aws)).is_err(),
        "port {aws} still answers after down"
    );
}

#[test]
fn up_starts_a_manifest_of_services_alone_without_a_warning() {
    let Some(rustack) = rustack_directory("up_starts_a_manifest_of_services_alone") else {
        return;
    };
    let name = "mxvtest-services-alone";
    let setup = Setup::new(name, FILES, Some(&rustack));
    let output = setup
        .command(&["up", "-w", name, "--json"])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "{stderr}");
    assert!(!stderr.contains("started nothing"), "{stderr}");
    let document: Value = serde_json::from_slice(&output.stdout).unwrap();
    let names: Vec<&str> = document["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["mxv-aws", "mxv-provision"]);
    let document = setup.down();
    assert_eq!(row(&document, "mxv-aws")["kind"], "process");
}

#[test]
fn up_refuses_an_s3_service_when_no_rustack_is_on_path_and_starts_nothing() {
    let name = "mxvtest-services-no-rustack";
    let setup = Setup::new(name, FILES, None);
    let (exit, document) = setup.json(&["up", "-w", name]);
    assert_eq!(exit, 1, "{document}");
    assert_eq!(
        document["code"], "mxv::service::binary_missing",
        "{document}"
    );
    let message = document["message"].as_str().unwrap_or_default();
    assert!(
        message.contains("`rustack`") && message.contains("cargo install rustack-cli"),
        "{document}"
    );
    let (_, status) = setup.json(&["status", "-w", name]);
    for unit in status["data"].as_array().cloned().unwrap_or_default() {
        assert_eq!(unit["state"], "stopped", "{status}");
    }
}

#[test]
fn a_kind_added_to_a_running_workspace_keeps_mxv_aws_and_its_objects_and_up_provisions_it() {
    let Some(rustack) = rustack_directory("a_kind_added_to_a_running_workspace") else {
        return;
    };
    let name = "mxvtest-services-added";
    let setup = Setup::new(name, FILES, Some(&rustack));
    setup.up();
    let object = format!("{}/mxv-test-files/kept.txt", setup.aws());
    let (status, body) = curl(&["-X", "PUT", "--data-binary", "kept", &object]);
    assert_eq!(status, "200", "{body}");

    setup.write_manifest(&format!(
        "{FILES}\n[service.jobs]\nkind = \"sqs\"\nqueues.mxv-test-added = {{}}\n"
    ));
    setup.up();
    let provisioned = log_of(&setup, "mxv-provision");
    assert!(
        provisioned.contains("created the queue mxv-test-added"),
        "{provisioned}"
    );
    assert_eq!(curl(&[&object]), ("200".to_owned(), "kept".to_owned()));
}

#[test]
fn adding_dynamodb_beside_s3_keeps_s3_objects() {
    let Some(rustack) = rustack_directory("adding_dynamodb_beside_s3_keeps_s3_objects") else {
        return;
    };
    let name = "mxvtest-services-beside";
    let setup = Setup::new(name, FILES, Some(&rustack));
    setup.up();
    let object = format!("{}/mxv-test-files/kept.txt", setup.aws());
    let (status, body) = curl(&["-X", "PUT", "--data-binary", "kept", &object]);
    assert_eq!(status, "200", "{body}");

    setup.write_manifest(&format!(
        "{FILES}\n[service.store]\nkind = \"dynamodb\"\ntables.mxv-test-beside = {{ hash = \"pk:S\" }}\n"
    ));
    let document = setup.up();
    assert_eq!(row(&document, "mxv-services")["state"], "running");
    assert_eq!(curl(&[&object]), ("200".to_owned(), "kept".to_owned()));
}

#[test]
fn a_put_with_a_stale_if_match_fails_with_412_and_keeps_the_object() {
    let Some(rustack) = rustack_directory("a_put_with_a_stale_if_match") else {
        return;
    };
    let setup = Setup::new("mxvtest-services-stale", FILES, Some(&rustack));
    setup.up();
    let object = format!("{}/mxv-test-files/note.txt", setup.aws());
    curl(&["-X", "PUT", "--data-binary", "first", &object]);
    let first = etag(&object);
    curl(&["-X", "PUT", "--data-binary", "second", &object]);

    let stale = format!("If-Match: {first}");
    let (status, body) = curl(&["-X", "PUT", "-H", &stale, "--data-binary", "third", &object]);

    assert_eq!(status, "412", "{body}");
    assert_eq!(curl(&[&object]), ("200".to_owned(), "second".to_owned()));
}

#[test]
fn a_put_with_a_matching_if_match_replaces_the_object() {
    let Some(rustack) = rustack_directory("a_put_with_a_matching_if_match") else {
        return;
    };
    let setup = Setup::new("mxvtest-services-match", FILES, Some(&rustack));
    setup.up();
    let object = format!("{}/mxv-test-files/note.txt", setup.aws());
    curl(&["-X", "PUT", "--data-binary", "first", &object]);
    let current = format!("If-Match: {}", etag(&object));

    let (status, body) = curl(&[
        "-X",
        "PUT",
        "-H",
        &current,
        "--data-binary",
        "second",
        &object,
    ]);

    assert_eq!(status, "200", "{body}");
    assert_eq!(curl(&[&object]), ("200".to_owned(), "second".to_owned()));
}

#[test]
fn a_created_queue_url_carries_the_workspace_port() {
    let Some(rustack) = rustack_directory("a_created_queue_url_carries_the_workspace_port") else {
        return;
    };
    let setup = Setup::new(
        "mxvtest-services-queue",
        "[service.jobs]\nkind = \"sqs\"\nqueues.mxv-test-jobs = {}\n",
        Some(&rustack),
    );
    setup.up();
    let aws = setup.aws();

    let (status, body) = curl(&[
        "-X",
        "POST",
        "-H",
        "X-Amz-Target: AmazonSQS.CreateQueue",
        "-H",
        "Content-Type: application/x-amz-json-1.0",
        "-d",
        r#"{"QueueName":"mxv-test-made"}"#,
        &aws,
    ]);

    assert_eq!(status, "200", "{body}");
    let created: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(
        created["QueueUrl"],
        format!("{aws}/000000000000/mxv-test-made")
    );
}

#[test]
fn an_ses_service_accepts_a_verify_request_and_lists_sent_mail() {
    let Some(rustack) = rustack_directory("an_ses_service_accepts_a_verify_request") else {
        return;
    };
    let setup = Setup::new(
        "mxvtest-services-ses",
        "[service.outbound]\nkind = \"ses\"\n",
        Some(&rustack),
    );
    setup.up();
    let aws = setup.aws();
    // Rustack routes an SES request by the service its Authorization
    // header names, and checks no signature.
    let ses = |form: &str| {
        curl(&[
            "-X",
            "POST",
            "-H",
            "Content-Type: application/x-www-form-urlencoded",
            "-H",
            "Authorization: AWS4-HMAC-SHA256 Credential=test/20260101/us-east-1/ses/aws4_request, SignedHeaders=host, Signature=0",
            "-d",
            form,
            &aws,
        ])
    };

    let (status, body) = ses("Action=VerifyEmailIdentity&EmailAddress=sender%40example.test");
    assert_eq!(status, "200", "{body}");
    let (status, body) = ses(
        "Action=SendEmail&Source=sender%40example.test&Destination.ToAddresses.member.1=person%40example.test&Message.Subject.Data=mxv-test-subject&Message.Body.Text.Data=Hello",
    );
    assert_eq!(status, "200", "{body}");

    let (status, body) = curl(&[&format!("{aws}/_aws/ses")]);
    assert_eq!(status, "200", "{body}");
    let sent: Value = serde_json::from_str(&body).unwrap();
    let messages = sent["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 1, "{body}");
    assert_eq!(messages[0]["subject"], "mxv-test-subject", "{body}");
    assert_eq!(messages[0]["source"], "sender@example.test", "{body}");
}

/// The script of a process that saves its environment and asks STS for a
/// session with a session tag. Rustack routes the request by the service
/// that its Authorization header names, and checks no signature.
const ASSUME: &str = r#"set -e
env | sort > env.txt
curl -sSf -X POST "$AWS_ENDPOINT_URL_STS" -H 'Authorization: AWS4-HMAC-SHA256 Credential=test/20260101/us-east-1/sts/aws4_request, SignedHeaders=host, Signature=0' -H 'Content-Type: application/x-www-form-urlencoded' -d 'Action=AssumeRole&Version=2011-06-15&RoleArn=arn%3Aaws%3Aiam%3A%3A000000000000%3Arole%2Fmxv-test&RoleSessionName=mxv-test&Tags.member.1.Key=mxv-test-tag&Tags.member.1.Value=one' > sts.xml
echo ready
trap 'exit 0' TERM
sleep 600 & wait"#;

/// Returns a manifest with the s3 service of [`FILES`], an sts service and
/// the process `assumes`, which needs both.
fn files_and_tokens() -> String {
    format!(
        "{FILES}\n[service.tokens]\nkind = \"sts\"\n\n[processes.assumes]\nargv = [\"sh\", \"-c\", {}]\nneeds = [\"files\", \"tokens\"]\nready = {{ log = \"^ready$\", timeout_seconds = 120 }}\n",
        toml_string(ASSUME)
    )
}

#[test]
fn a_process_that_needs_sts_assumes_a_role_with_a_session_tag_at_the_sts_endpoint() {
    let Some(rustack) = rustack_directory("a_process_that_needs_sts_assumes_a_role") else {
        return;
    };
    let setup = Setup::new("mxvtest-services-sts", &files_and_tokens(), Some(&rustack));

    setup.up();

    let environment = saved_environment(&setup);
    let endpoint = ("AWS_ENDPOINT_URL_STS".to_owned(), setup.aws());
    assert!(environment.contains(&endpoint), "{environment:?}");
    let session = fs::read_to_string(setup.checkout().join("sts.xml")).unwrap();
    for element in ["AccessKeyId", "SecretAccessKey", "SessionToken"] {
        let value = session
            .split_once(&format!("<{element}>"))
            .and_then(|(_, rest)| rest.split_once(&format!("</{element}>")))
            .map(|(value, _)| value);
        assert!(value.is_some_and(|value| !value.is_empty()), "{session}");
    }
}

/// The script of a process that asks STS for a session of the role whose ARN
/// its variable `ORDERS_ROLE_ARN` holds.
const ASSUME_DECLARED: &str = r#"set -e
env | sort > env.txt
curl -sSf -X POST "$AWS_ENDPOINT_URL_STS" -H 'Authorization: AWS4-HMAC-SHA256 Credential=test/20260101/us-east-1/sts/aws4_request, SignedHeaders=host, Signature=0' -d 'Action=AssumeRole&Version=2011-06-15&RoleSessionName=mxv-test' --data-urlencode "RoleArn=$ORDERS_ROLE_ARN" > sts.xml
echo ready
trap 'exit 0' TERM
sleep 600 & wait"#;

#[test]
fn a_process_assumes_its_declared_role_through_the_arn_that_its_variable_holds() {
    let Some(rustack) = rustack_directory("a_process_assumes_its_declared_role") else {
        return;
    };
    let manifest = format!(
        "[service.identity]\nkind = \"sts\"\nroles.orders-account = {{}}\nenv = {{ ORDERS_ROLE_ARN = \"{{role_arn.orders-account}}\" }}\n\n[processes.server]\nargv = [\"sh\", \"-c\", {}]\nneeds = [\"identity\"]\nready = {{ log = \"^ready$\", timeout_seconds = 120 }}\n",
        toml_string(ASSUME_DECLARED)
    );
    let setup = Setup::new("mxvtest-services-role", &manifest, Some(&rustack));

    setup.up();

    let arn = (
        "ORDERS_ROLE_ARN".to_owned(),
        "arn:aws:iam::000000000000:role/orders-account".to_owned(),
    );
    let environment = saved_environment(&setup);
    assert!(environment.contains(&arn), "{environment:?}");
    let session = fs::read_to_string(setup.checkout().join("sts.xml")).unwrap();
    assert!(
        session.contains("assumed-role/orders-account/mxv-test"),
        "{session}"
    );
}

/// A Rustack built without STS exits at once when `SERVICES` names sts. The
/// stand-in does what Rustack 0.12.2 built with `--no-default-features
/// --features s3,sqs,kms,ses` does.
#[test]
fn up_with_a_rustack_built_without_sts_fails_and_says_how_to_install_one_with_it() {
    use std::os::unix::fs::PermissionsExt as _;

    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let program = dir.path().join("rustack");
    write(
        &program,
        "#!/bin/sh\nif [ \"$1\" = --version ]; then echo 'rustack 0.12.2'; exit 0; fi\ncase \",$SERVICES,\" in\n*,sts,*) echo \"Error: requested service 'sts' is unknown or not compiled in; see rustack --help\" >&2; exit 1 ;;\nesac\nexec sleep 600\n",
    );
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
    let setup = Setup::new("mxvtest-services-no-sts", FILES, Some(dir.path()));

    let (exit, document) = setup.json(&["up", "-w", &setup.name]);

    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["code"], "mxv::process::exited", "{document}");
    assert_eq!(document["fields"]["process"], "mxv-aws", "{document}");
    let repair = document["alternatives"][0]["repair"].as_str().unwrap();
    assert!(
        repair.contains("`sts`") && repair.contains("`cargo install --force rustack-cli`"),
        "{document}"
    );
    let log = fs::read_to_string(document["fields"]["log"].as_str().unwrap()).unwrap();
    assert!(log.contains("not compiled in"), "{log}");
}

#[test]
fn an_sts_service_added_to_a_running_workspace_keeps_mxv_aws_and_its_objects() {
    let Some(rustack) = rustack_directory("an_sts_service_added_to_a_running_workspace") else {
        return;
    };
    let setup = Setup::new("mxvtest-services-sts-added", FILES, Some(&rustack));
    setup.up();
    let object = format!("{}/mxv-test-files/kept.txt", setup.aws());
    let (status, body) = curl(&["-X", "PUT", "--data-binary", "kept", &object]);
    assert_eq!(status, "200", "{body}");

    setup.write_manifest(&files_and_tokens());
    let document = setup.up();

    assert_eq!(row(&document, "assumes")["state"], "running", "{document}");
    assert_eq!(curl(&[&object]), ("200".to_owned(), "kept".to_owned()));
}

/// Pins Rustack's answer to SESv2, which `AWS_ENDPOINT_URL_SESV2` points
/// at: every request under `/v2/email` fails at once with a JSON
/// `InternalError` that names SES v2 as not implemented. A Rustack that
/// starts to serve SESv2, or that stops answering, fails this test, and
/// the README's SES paragraph then changes with it.
#[test]
fn an_sesv2_request_to_an_ses_service_fails_at_once_as_not_implemented() {
    let Some(rustack) = rustack_directory("an_sesv2_request_to_an_ses_service_fails") else {
        return;
    };
    let setup = Setup::new(
        "mxvtest-services-sesv2",
        "[service.outbound]\nkind = \"ses\"\n",
        Some(&rustack),
    );
    setup.up();
    let aws = setup.aws();

    let (status, body) = curl(&[
        "--max-time",
        "30",
        "-X",
        "POST",
        "-H",
        "Content-Type: application/json",
        "-H",
        "Authorization: AWS4-HMAC-SHA256 Credential=test/20260101/us-east-1/ses/aws4_request, SignedHeaders=host, Signature=0",
        "-d",
        r#"{"FromEmailAddress":"sender@example.test","Destination":{"ToAddresses":["person@example.test"]},"Content":{"Simple":{"Subject":{"Data":"mxv-test-subject"},"Body":{"Text":{"Data":"Hello"}}}}}"#,
        &format!("{aws}/v2/email/outbound-emails"),
    ]);

    assert_eq!(status, "500", "{body}");
    let error: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(error["__type"], "InternalError", "{body}");
    assert_eq!(
        error["message"], "Operation SES v2 is not yet implemented",
        "{body}"
    );
    let (status, body) = curl(&[&format!("{aws}/_aws/ses")]);
    assert_eq!(status, "200", "{body}");
    let sent: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(sent["messages"].as_array().unwrap().len(), 0, "{body}");
}

/// A program that holds the `mxv-aws` port, such as the LocalStack
/// container of an older mxv, fails `up` with `mxv::port::taken` before
/// Rustack starts, and `up` starts `mxv-aws` once the port is free.
#[test]
fn mxv_aws_whose_port_another_program_holds_fails_up_with_port_taken_and_starts_once_it_is_free() {
    let Some(rustack) = rustack_directory("mxv_aws_whose_port_another_program_holds") else {
        return;
    };
    let setup = Setup::new("mxvtest-services-taken", FILES, Some(&rustack));
    setup.up();
    let port = setup.port("mxv-aws");
    setup.down();
    let holder = std::net::TcpListener::bind(("127.0.0.1", port)).unwrap();

    let (exit, document) = setup.json(&["up", "-w", &setup.name]);

    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["code"], "mxv::port::taken", "{document}");
    assert_eq!(document["fields"]["number"], port, "{document}");
    drop(holder);
    setup.up();
    let (status, body) = curl(&[&format!("{}/mxv-test-files", setup.aws()), "-I"]);
    assert_eq!(status, "200", "{body}");
}

/// Returns the files in `dir` of at least `bytes` bytes.
fn files_of_at_least(dir: &Path, bytes: u64) -> Vec<PathBuf> {
    fs::read_dir(dir)
        .unwrap()
        .filter_map(Result::ok)
        .filter(|entry| {
            entry
                .metadata()
                .is_ok_and(|meta| meta.is_file() && meta.len() >= bytes)
        })
        .map(|entry| entry.path())
        .collect()
}

#[test]
fn an_object_over_512_kib_lives_in_tmpdir_until_down_deletes_it() {
    let Some(rustack) = rustack_directory("an_object_over_512_kib_lives_in_tmpdir") else {
        return;
    };
    let setup = Setup::new("mxvtest-services-spill", FILES, Some(&rustack));
    setup.up();
    let large = setup.root().join("large.bin");
    write(&large, &"x".repeat(600 * 1024));
    let object = format!("{}/mxv-test-files/large.bin", setup.aws());
    let upload = format!("@{}", large.display());

    let (status, body) = curl(&["-X", "PUT", "--data-binary", &upload, &object]);

    assert_eq!(status, "200", "{body}");
    let spilled = files_of_at_least(&setup.tmp(), 600 * 1024);
    assert_eq!(spilled.len(), 1, "{spilled:?}");
    setup.down();
    assert!(
        !spilled[0].exists(),
        "{} outlived down",
        spilled[0].display()
    );
}

#[test]
fn a_table_whose_keys_change_fails_up_with_the_provisioning_log_until_down_resets_it() {
    let name = "mxvtest-services-changed";
    let table = |hash: &str| {
        format!(
            "[service.store]\nkind = \"dynamodb\"\ntables.mxv-test-changed = {{ hash = \"{hash}\" }}\n"
        )
    };
    let setup = Setup::new(name, &table("pk:S"), None);
    let (exit, document) = setup.json(&["up", "-w", name]);
    assert_eq!(exit, 0, "{document}");

    setup.write_manifest(&table("pk:N"));
    let (exit, document) = setup.json(&["up", "-w", name]);
    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["code"], "mxv::process::exited", "{document}");
    assert_eq!(document["fields"]["process"], "mxv-provision", "{document}");
    let log = document["fields"]["log"]
        .as_str()
        .unwrap_or_else(|| panic!("{document}"));
    assert!(log.ends_with("mxv-provision.main.log"), "{log}");
    assert_eq!(
        document["recovery"]["call"],
        format!("mxv logs --workspace {name} mxv-provision"),
        "{document}"
    );
    assert_eq!(
        document["alternatives"][0]["then"]["kind"], "retry",
        "{document}"
    );
    let provisioned = fs::read_to_string(log).unwrap();
    assert!(
        provisioned.contains("the table mxv-test-changed exists with keys, attribute types or indexes other than the manifest declares")
            && provisioned.contains("run `mxv down`"),
        "{provisioned}"
    );

    let (exit, document) = setup.json(&["down", "-w", name]);
    assert_eq!(exit, 0, "{document}");
    let (exit, document) = setup.json(&["up", "-w", name]);
    assert_eq!(exit, 0, "{document}");
    let (exit, document) = setup.json(&["down", "-w", name]);
    assert_eq!(exit, 0, "{document}");
}

/// The script of the process `check` of [`dynamodb_only`], which saves its
/// environment and asks DynamoDB for the expiry of its table.
const CHECK_DYNAMODB: &str = r#"set -e
env | sort > env.txt
curl -sSf -X POST "$AWS_ENDPOINT_URL_DYNAMODB" -H 'X-Amz-Date: 20260101T000000Z' -H 'Authorization: AWS4-HMAC-SHA256 Credential=test/20260101/us-east-1/dynamodb/aws4_request, SignedHeaders=host, Signature=0' -H 'X-Amz-Target: DynamoDB_20120810.DescribeTimeToLive' -H 'Content-Type: application/x-amz-json-1.0' -d "{\"TableName\":\"$STORE_TABLE\"}" > dynamodb.json
echo checked
trap 'exit 0' TERM
sleep 600 & wait"#;

/// Returns a manifest with one dynamodb service and the process `check`,
/// which needs it.
fn dynamodb_only() -> String {
    format!(
        r#"[service.store]
kind = "dynamodb"
tables.mxv-test-items = {{ hash = "pk:S", ttl = "expires" }}
env = {{ STORE_TABLE = "{{table.mxv-test-items}}" }}

[processes.check]
argv = ["sh", "-c", {script}]
needs = ["store"]
ready = {{ log = "^checked$", timeout_seconds = 60 }}
"#,
        script = toml_string(CHECK_DYNAMODB)
    )
}

#[test]
fn up_serves_dynamodb_from_the_host_app_mxv_services_and_down_stops_it() {
    let name = "mxvtest-services-native";
    let setup = Setup::new(name, &dynamodb_only(), None);

    let (exit, document) = setup.json(&["up", "-w", name]);
    assert_eq!(exit, 0, "{document}");
    let names: Vec<&str> = document["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["mxv-services", "mxv-provision", "check"]);
    assert_eq!(row(&document, "mxv-services")["kind"], "process");
    assert_eq!(row(&document, "mxv-services")["state"], "running");
    assert_eq!(row(&document, "mxv-provision")["code"], 0);
    assert_eq!(row(&document, "check")["state"], "running");

    let port = setup.port("mxv-dynamodb");
    let served = log_of(&setup, "mxv-services");
    assert!(
        served.contains(&format!(
            "mxv-services: dynamodb listens on http://127.0.0.1:{port}"
        )) && served.contains("mxv-services ready"),
        "{served}"
    );
    let environment = saved_environment(&setup);
    let value = |variable: &str| {
        environment
            .iter()
            .find(|(name, _)| name == variable)
            .map(|(_, value)| value.clone())
    };
    assert_eq!(
        value("AWS_ENDPOINT_URL_DYNAMODB"),
        Some(format!("http://127.0.0.1:{port}"))
    );
    assert_eq!(value("AWS_ACCESS_KEY_ID").as_deref(), Some("test"));
    assert_eq!(value("STORE_TABLE").as_deref(), Some("mxv-test-items"));
    let ttl: Value =
        serde_json::from_str(&fs::read_to_string(setup.checkout().join("dynamodb.json")).unwrap())
            .unwrap();
    assert_eq!(ttl["TimeToLiveDescription"]["TimeToLiveStatus"], "ENABLED");
    assert_eq!(ttl["TimeToLiveDescription"]["AttributeName"], "expires");

    let (exit, document) = setup.json(&["down", "-w", name]);
    assert_eq!(exit, 0, "{document}");
    let (_, status) = setup.json(&["status", "-w", name]);
    assert_eq!(row(&status, "mxv-services")["state"], "stopped", "{status}");
    assert!(
        std::net::TcpStream::connect(("127.0.0.1", port)).is_err(),
        "port {port} still answers after down"
    );
}

#[cfg(target_os = "macos")]
#[test]
fn a_sandboxed_process_that_needs_a_service_reaches_its_backend() {
    let Some(rustack) =
        rustack_directory("a_sandboxed_process_that_needs_a_service_reaches_its_backend")
    else {
        return;
    };
    let name = "mxvtest-services-sandboxed";
    let script = "set -e; curl -sSf -o /dev/null -w '%{http_code}' -I \
        \"$AWS_ENDPOINT_URL_S3/mxv-test-sandboxed\" > out/s3.txt; echo checked; exec sleep 600";
    let setup = Setup::new(
        name,
        &format!(
            r#"[service.files]
kind = "s3"
buckets = ["mxv-test-sandboxed"]

[processes.check]
argv = ["/bin/sh", "-c", {script}]
needs = ["files"]
ready = {{ log = "^checked$", timeout_seconds = 120 }}
permissions = {{ write = ["out"] }}
"#,
            script = toml_string(script)
        ),
        Some(&rustack),
    );
    fs::create_dir_all(setup.checkout().join("out")).unwrap();

    let (exit, document) = setup.json(&["up", "-w", name]);
    assert_eq!(exit, 0, "{document}");
    let (_, status) = setup.json(&["status", "-w", name, "--long"]);
    let sandbox = &row(&status, "check")["sandbox"];
    assert!(
        sandbox
            .as_str()
            .is_some_and(|sandbox| sandbox.starts_with("seatbelt")),
        "{status}"
    );
    let checked = fs::read_to_string(setup.checkout().join("out/s3.txt")).unwrap();
    assert_eq!(checked, "200");

    let (exit, document) = setup.json(&["down", "-w", name]);
    assert_eq!(exit, 0, "{document}");
}

#[test]
fn exec_in_a_process_that_needs_a_service_receives_the_same_service_variables_as_the_process() {
    let Some(rustack) = rustack_directory("exec_in_a_process_that_needs_a_service") else {
        return;
    };
    let name = "mxvtest-services-exec";
    let setup = Setup::new(
        name,
        "[service.files]\nkind = \"s3\"\nbuckets = [\"mxv-test-exec\"]\nenv = { FILES_BUCKET = \"{bucket.mxv-test-exec}\" }\n\n[processes.worker]\nargv = [\"sh\", \"-c\", \"env | sort > env.txt; echo ready; exec sleep 600\"]\nneeds = [\"files\"]\nready = { log = \"^ready$\", timeout_seconds = 120 }\n",
        Some(&rustack),
    );
    let (exit, document) = setup.json(&["up", "-w", name]);
    assert_eq!(exit, 0, "{document}");

    let output = setup
        .command(&["exec", "-w", name, "worker", "--", "env"])
        .env("MXV_TEST_SECRET", "not-for-the-command")
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let service_lines = |text: &str| -> Vec<String> {
        let mut lines: Vec<String> = text
            .lines()
            .filter(|line| line.starts_with("AWS_") || line.starts_with("FILES_"))
            .map(str::to_owned)
            .collect();
        lines.sort();
        lines
    };
    let exec_env = String::from_utf8(output.stdout).unwrap();
    let process_env = fs::read_to_string(setup.checkout().join("env.txt")).unwrap();
    assert_eq!(service_lines(&exec_env), service_lines(&process_env));
    assert!(
        exec_env.contains("FILES_BUCKET=mxv-test-exec"),
        "{exec_env}"
    );
    assert!(!exec_env.contains("MXV_TEST_SECRET"), "{exec_env}");
    assert!(!exec_env.contains("AWS_PROFILE"), "{exec_env}");
    assert!(!exec_env.contains("not-a-real-key"), "{exec_env}");
    let (exit, document) = setup.json(&["down", "-w", name]);
    assert_eq!(exit, 0, "{document}");
}
