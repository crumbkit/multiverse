//! End-to-end tests of `mxv-aws` on Floci 2.7.0: two workspaces side by
//! side, the sockets on which it listens in the sandbox, KMS's keys, a
//! domain's SES identity, the sent mail at `/_aws/ses`, the sessions that STS
//! gives for a role, and the roles that a manifest declares. Each test uses
//! the `floci-aws` that the test runner's PATH holds, and skips with a line
//! that says so when it holds none, unless `MXV_REQUIRE_HOST_BINARIES` is
//! set, as CI sets it after it installs Floci.

#![cfg(test)]
#![expect(
    clippy::disallowed_methods,
    reason = "the tests read the files that the code under test writes, read the test runner's PATH, run curl, run sh and id to read the account's home, run ss or lsof to list a process's sockets, bind a port to check that it is free, and wait between sends while Floci's DNS cache expires"
)]
#![expect(
    clippy::disallowed_macros,
    reason = "the tests print on standard output why they skip, which the test runner shows"
)]

#[path = "support/aws_workspace.rs"]
#[expect(
    dead_code,
    reason = "the workspace also serves the tests of Rustack in services.rs"
)]
mod aws_workspace;
#[path = "support/build_dir.rs"]
mod build_dir;
#[path = "support/grants.rs"]
mod grants;
#[path = "floci/roles.rs"]
mod roles;
#[path = "support/git.rs"]
mod support;
#[path = "support/ports.rs"]
mod test_ports;

use std::net::{IpAddr, TcpListener, UdpSocket};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::aws_workspace::{Setup, curl, host_directory, row};

/// A manifest with one service of each kind that `mxv-aws` serves.
const EVERY_KIND: &str = r#"[service.files]
kind = "s3"
buckets = ["mxv-test-shared"]

[service.jobs]
kind = "sqs"
queues.mxv-test-jobs = {}

[service.keys]
kind = "kms"
keys = ["mxv-test-key"]

[service.outbound]
kind = "ses"

[service.tokens]
kind = "sts"
"#;

/// Returns the folder where a native Floci keeps its state when nothing
/// names one: a folder in the account's home, which Floci reads from the
/// account's entry in the user database (Java's `user.home`) and not from
/// `HOME`. The shell reads that entry too when it expands `~` followed by
/// the account's name, which `id -un` reads from the same database, so the
/// test needs no unsafe call of `getpwuid`, and `HOME` plays no part.
fn floci_default_state() -> PathBuf {
    let output = std::process::Command::new("sh")
        .args(["-c", r#"eval "printf %s ~$(id -un)""#])
        .env_remove("HOME")
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let home = PathBuf::from(String::from_utf8(output.stdout).unwrap());
    assert!(home.is_absolute(), "the account has no home: {home:?}");
    if cfg!(target_os = "macos") {
        home.join("Library/Application Support/floci-aws")
    } else {
        home.join(".local/share/floci-aws")
    }
}

/// Returns every path under `dir` whose name holds `floci`.
fn floci_paths_under(dir: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut pending = vec![dir.to_path_buf()];
    while let Some(next) = pending.pop() {
        for entry in std::fs::read_dir(&next).into_iter().flatten().flatten() {
            let path = entry.path();
            if entry.file_name().to_string_lossy().contains("floci") {
                found.push(path.clone());
            }
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                pending.push(path);
            }
        }
    }
    found
}

/// Asserts that `setup`'s Floci logged, in the `Storage:` line that it
/// writes as it starts, that its state path is a folder of the workspace,
/// and that it wrote nothing in the workspace's `HOME`.
fn assert_floci_keeps_its_state_in_the_workspace(setup: &Setup) {
    let log = setup.log("mxv-aws");
    let line = log
        .lines()
        .find(|line| line.contains("Storage:") && line.contains("Path:"))
        .unwrap_or_else(|| panic!("no storage line in the log of mxv-aws: {log}"));
    let root = setup.root().display().to_string();
    assert!(
        line.contains(&root) && line.contains("/aws/state"),
        "Floci keeps its state outside the workspace {root}: {line}"
    );
    assert_eq!(floci_paths_under(&setup.home()), Vec::<PathBuf>::new());
}

/// Returns the addresses, as `<address>:<port>`, on which the process `pid`
/// listens for TCP connections: from `ss` on Linux and from `lsof`
/// elsewhere. An IPv4 address that a socket of IPv6 holds is written as the
/// IPv4 address.
fn listening(pid: u64) -> Vec<String> {
    let (program, args): (&str, Vec<String>) = if cfg!(target_os = "linux") {
        ("ss", vec!["-Hltnp".to_owned()])
    } else {
        (
            "/usr/sbin/lsof",
            ["-nP", "-a", "-iTCP", "-sTCP:LISTEN", "-Fn", "-p"]
                .into_iter()
                .map(str::to_owned)
                .chain([pid.to_string()])
                .collect(),
        )
    };
    let output = std::process::Command::new(program)
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "{program}: {output:?}");
    let text = String::from_utf8(output.stdout).unwrap();
    let own = format!("pid={pid},");
    let mut found: Vec<String> = text
        .lines()
        .filter_map(|line| {
            if cfg!(target_os = "linux") {
                line.contains(&own)
                    .then(|| line.split_whitespace().nth(3))?
            } else {
                line.strip_prefix('n')
            }
        })
        .map(|address| address.replace("[::ffff:127.0.0.1]", "127.0.0.1"))
        .collect();
    found.sort();
    found.dedup();
    found
}

/// Returns an address of this machine that is not a loopback address: the
/// one it would send from towards a documentation address, which no packet
/// reaches, or `None` when it has no route.
fn outward_address() -> Option<IpAddr> {
    let socket = UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.connect("192.0.2.1:9").ok()?;
    let address = socket.local_addr().ok()?.ip();
    (!address.is_loopback() && !address.is_unspecified()).then_some(address)
}

/// Returns the `Authorization` header of a request to `service`, in the
/// form that the AWS SDKs send, with a placeholder for the signature.
fn signed_for(service: &str) -> String {
    format!(
        "Authorization: AWS4-HMAC-SHA256 Credential=test/20260101/us-east-1/{service}/aws4_request, SignedHeaders=host, Signature=0"
    )
}

/// Posts `body` of `content_type` to `url` as a request to `service`, and
/// returns the HTTP status and the body of the answer.
fn post(url: &str, service: &str, content_type: &str, body: &str) -> (String, String) {
    curl(&[
        "--max-time",
        "30",
        "-X",
        "POST",
        "-H",
        &format!("Content-Type: {content_type}"),
        "-H",
        &signed_for(service),
        "--data-binary",
        body,
        url,
    ])
}

/// Posts the JSON `body` to KMS's operation `target` at `aws`, asserts
/// that it succeeded, and returns the answer.
fn kms(aws: &str, target: &str, body: &str) -> Value {
    let (status, answer) = curl(&[
        "-X",
        "POST",
        "-H",
        &format!("X-Amz-Target: TrentService.{target}"),
        "-H",
        "Content-Type: application/x-amz-json-1.1",
        "-H",
        &signed_for("kms"),
        "-d",
        body,
        aws,
    ]);
    assert_eq!(status, "200", "{target}: {answer}");
    serde_json::from_str(&answer).unwrap()
}

/// The alphabet of standard base64.
const BASE64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Returns `bytes` in standard base64 with padding.
fn base64(bytes: &[u8]) -> String {
    let mut text = String::new();
    for chunk in bytes.chunks(3) {
        let word = chunk.iter().enumerate().fold(0_usize, |word, (at, byte)| {
            word | usize::from(*byte) << (16 - 8 * at)
        });
        for at in 0..4 {
            if at <= chunk.len() {
                text.push(char::from(BASE64[(word >> (18 - 6 * at)) & 63]));
            } else {
                text.push('=');
            }
        }
    }
    text
}

/// Returns the bytes of the standard base64 `text`.
fn unbase64(text: &str) -> Vec<u8> {
    let values: Vec<usize> = text
        .bytes()
        .filter(|byte| *byte != b'=')
        .map(|byte| BASE64.iter().position(|letter| *letter == byte).unwrap())
        .collect();
    let mut bytes = Vec::new();
    for chunk in values.chunks(4) {
        let word = chunk
            .iter()
            .enumerate()
            .fold(0, |word, (at, value)| word | value << (18 - 6 * at));
        for at in 0..chunk.len() - 1 {
            bytes.push(u8::try_from((word >> (16 - 8 * at)) & 0xff).unwrap());
        }
    }
    bytes
}

/// Returns the decoded `RawData` of each message that `/_aws/ses` of `aws`
/// lists, as Floci gives it in base64.
fn sent_raw(aws: &str) -> Vec<String> {
    let (status, body) = curl(&[&format!("{aws}/_aws/ses")]);
    assert_eq!(status, "200", "{body}");
    let sent: Value = serde_json::from_str(&body).unwrap();
    sent["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|message| message["RawData"].as_str())
        .map(|raw| String::from_utf8(unbase64(raw)).unwrap())
        .collect()
}

#[test]
fn the_test_base64_round_trips_every_length_of_padding() {
    for text in [
        "",
        "a",
        "ab",
        "abc",
        "abcd",
        "In-Reply-To: <m1@example.test>",
    ] {
        assert_eq!(unbase64(&base64(text.as_bytes())), text.as_bytes());
    }
    assert_eq!(base64(b"ab"), "YWI=");
}

#[test]
fn two_workspaces_on_floci_each_answer_on_their_own_loopback_port_and_share_no_bucket() {
    let Some(floci) = host_directory("floci-aws", "two_workspaces_on_floci") else {
        return;
    };
    let default_state = floci_default_state();
    let had_default_state = default_state.exists();
    let first = Setup::new("mxvtest-floci-first", EVERY_KIND, Some(&floci));
    let second = Setup::new("mxvtest-floci-second", EVERY_KIND, Some(&floci));
    first.up();
    second.up();
    let (one, two) = (first.aws(), second.aws());
    assert_ne!(one, two);

    let object = |aws: &str| format!("{aws}/mxv-test-shared/only-in-first");
    let (status, body) = curl(&["-X", "PUT", "--data-binary", "first", &object(&one)]);
    assert_eq!(status, "200", "{body}");
    assert_eq!(
        curl(&[&object(&one)]),
        ("200".to_owned(), "first".to_owned())
    );
    let (status, body) = curl(&[&object(&two)]);
    assert_eq!(status, "404", "{body}");
    assert!(body.contains("NoSuchKey"), "{body}");

    for setup in [&first, &second] {
        let port = setup.port("mxv-aws");
        let (status, body) = curl(&[&format!("http://127.0.0.1:{port}/_floci/health")]);
        assert_eq!(status, "200", "{body}");
        let refused = snapbox::cmd::Command::new("curl")
            .args([
                "-sS",
                "--max-time",
                "5",
                &format!("http://[::1]:{port}/_floci/health"),
            ])
            .env_clear()
            .env("PATH", support::PATH)
            .output()
            .unwrap();
        assert!(!refused.status.success(), "Floci answers on ::1:{port}");
        if let Some(address) = outward_address() {
            let refused = snapbox::cmd::Command::new("curl")
                .args([
                    "-sS",
                    "--max-time",
                    "5",
                    &format!("http://{address}:{port}/_floci/health"),
                ])
                .env_clear()
                .env("PATH", support::PATH)
                .output()
                .unwrap();
            assert!(
                !refused.status.success(),
                "Floci answers on {address}:{port}"
            );
        }
        assert_floci_keeps_its_state_in_the_workspace(setup);
    }
    for address in ["127.0.0.1:9169", "0.0.0.0:9169"] {
        assert!(
            TcpListener::bind(address).is_ok(),
            "something listens on {address} while two workspaces run"
        );
    }
    first.down();
    second.down();
    if !had_default_state {
        assert!(
            !default_state.exists(),
            "Floci wrote its state in the account's home, at {}",
            default_state.display()
        );
    }
}

#[test]
fn floci_runs_in_the_sandbox_and_listens_on_its_own_loopback_port_alone() {
    let Some(floci) = host_directory("floci-aws", "floci_runs_in_the_sandbox") else {
        return;
    };
    let setup = Setup::new("mxvtest-floci-sandbox", EVERY_KIND, Some(&floci));
    let shell = "unix:///var/run/docker.sock";
    let up = setup
        .command(&["up", "-w", &setup.name])
        .env("DOCKER_HOST", shell)
        .output()
        .unwrap();
    assert!(up.status.success(), "{up:?}");

    let (_, status) = setup.json(&["status", "-w", &setup.name, "--long"]);
    let aws = row(&status, "mxv-aws");
    let sandbox = aws["sandbox"].as_str().unwrap();
    let expected = if cfg!(target_os = "macos") {
        "seatbelt"
    } else {
        "phase still applies Landlock"
    };
    assert!(sandbox.contains(expected), "{sandbox}");
    let pid = aws["pid"].as_u64().unwrap();
    assert_eq!(
        listening(pid),
        [format!("127.0.0.1:{}", setup.port("mxv-aws"))]
    );

    // The `DOCKER_HOST` that `mxv up` was started with stays outside.
    #[cfg(target_os = "linux")]
    {
        let environment = std::fs::read(format!("/proc/{pid}/environ")).unwrap();
        let environment = String::from_utf8(environment).unwrap();
        let docker: Vec<&str> = environment
            .split('\0')
            .filter(|variable| variable.starts_with("DOCKER"))
            .collect();
        assert_eq!(docker.len(), 1, "{docker:?}");
        assert!(docker[0].ends_with("/aws/docker.sock"), "{docker:?}");
        assert!(!docker[0].contains(shell), "{docker:?}");
    }
}

/// The public name of AWS KMS's Ed25519 signing key type, one of the
/// documented values of `KeySpec` in `CreateKey`.
const ED25519_SPEC: &str = "ECC_NIST_EDWARDS25519";

#[test]
fn kms_on_floci_signs_with_an_ed25519_key_and_verifies_the_signature() {
    let Some(floci) = host_directory("floci-aws", "kms_on_floci_signs_with_an_ed25519_key") else {
        return;
    };
    let setup = Setup::new(
        "mxvtest-floci-kms",
        "[service.keys]\nkind = \"kms\"\nkeys = [\"mxv-test-key\"]\n",
        Some(&floci),
    );
    setup.up();
    let aws = setup.aws();

    let created = kms(
        &aws,
        "CreateKey",
        &serde_json::json!({"KeySpec": ED25519_SPEC, "KeyUsage": "SIGN_VERIFY"}).to_string(),
    );
    let key = created["KeyMetadata"]["KeyId"].as_str().unwrap().to_owned();
    let message = base64(b"mxv signs this");
    let signed = kms(
        &aws,
        "Sign",
        &format!(
            r#"{{"KeyId":"{key}","Message":"{message}","MessageType":"RAW","SigningAlgorithm":"ED25519_SHA_512"}}"#
        ),
    );
    let signature = signed["Signature"].as_str().unwrap();
    let verified = kms(
        &aws,
        "Verify",
        &format!(
            r#"{{"KeyId":"{key}","Message":"{message}","MessageType":"RAW","Signature":"{signature}","SigningAlgorithm":"ED25519_SHA_512"}}"#
        ),
    );
    assert_eq!(verified["SignatureValid"], true, "{verified}");
}

#[test]
fn kms_on_floci_decrypts_what_it_encrypted() {
    let Some(floci) = host_directory("floci-aws", "kms_on_floci_decrypts") else {
        return;
    };
    let setup = Setup::new(
        "mxvtest-floci-crypt",
        "[service.keys]\nkind = \"kms\"\nkeys = [\"mxv-test-key\"]\n",
        Some(&floci),
    );
    setup.up();
    let aws = setup.aws();
    let created = kms(&aws, "CreateKey", "{}");
    let key = created["KeyMetadata"]["KeyId"].as_str().unwrap().to_owned();
    let text = base64(b"mxv encrypts this");
    let encrypted = kms(
        &aws,
        "Encrypt",
        &serde_json::json!({"KeyId": key, "Plaintext": text}).to_string(),
    );
    let blob = encrypted["CiphertextBlob"].as_str().unwrap();
    assert_ne!(blob, text);
    let decrypted = kms(
        &aws,
        "Decrypt",
        &serde_json::json!({"KeyId": key, "CiphertextBlob": blob}).to_string(),
    );
    assert_eq!(decrypted["Plaintext"], text, "{decrypted}");
}

#[test]
fn a_raw_send_from_a_domain_is_refused_until_its_sesv2_identity_has_its_dkim_records_in_route_53() {
    let Some(floci) = host_directory("floci-aws", "a_raw_send_from_a_domain_is_refused") else {
        return;
    };
    let setup = Setup::new(
        "mxvtest-floci-domain",
        "[service.outbound]\nkind = \"ses\"\n",
        Some(&floci),
    );
    setup.up();
    let aws = setup.aws();
    let form = "application/x-www-form-urlencoded";
    let raw = base64(
        b"From: help@mxv-domain.test\r\nTo: person@example.test\r\nSubject: domain\r\n\r\nHello\r\n",
    );
    let send = || {
        post(
            &aws,
            "ses",
            form,
            &format!(
                "Action=SendRawEmail&RawMessage.Data={}",
                raw.replace('+', "%2B")
                    .replace('/', "%2F")
                    .replace('=', "%3D")
            ),
        )
    };

    // The domain is created once, through SESv2: Floci keeps one identity
    // store for both SES APIs, so a SES v1 VerifyDomainIdentity of the same
    // domain would make this create fail with AlreadyExistsException.
    let (status, body) = post(
        &format!("{aws}/v2/email/identities"),
        "ses",
        "application/json",
        r#"{"EmailIdentity":"mxv-domain.test"}"#,
    );
    assert_eq!(status, "200", "{body}");
    let (status, refused) = send();
    assert_eq!(status, "400", "{refused}");
    assert!(refused.contains("MessageRejected"), "{refused}");
    let identity: Value = serde_json::from_str(&body).unwrap();
    let tokens: Vec<&str> = identity["DkimAttributes"]["Tokens"]
        .as_array()
        .unwrap()
        .iter()
        .map(|token| token.as_str().unwrap())
        .collect();
    assert_eq!(tokens.len(), 3, "{body}");
    let xml = "application/xml";
    let (status, body) = post(
        &format!("{aws}/2013-04-01/hostedzone"),
        "route53",
        xml,
        r#"<CreateHostedZoneRequest xmlns="https://route53.amazonaws.com/doc/2013-04-01/"><Name>mxv-domain.test</Name><CallerReference>mxv</CallerReference></CreateHostedZoneRequest>"#,
    );
    assert_eq!(status, "201", "{body}");
    let zone = body
        .split("<Id>")
        .nth(1)
        .and_then(|rest| rest.split("</Id>").next())
        .unwrap()
        .trim_start_matches("/hostedzone/")
        .to_owned();
    let changes: String = tokens
        .iter()
        .map(|token| {
            format!(
                "<Change><Action>UPSERT</Action><ResourceRecordSet><Name>{token}._domainkey.mxv-domain.test</Name><Type>CNAME</Type><TTL>60</TTL><ResourceRecords><ResourceRecord><Value>{token}.dkim.amazonses.com</Value></ResourceRecord></ResourceRecords></ResourceRecordSet></Change>"
            )
        })
        .collect();
    let (status, body) = post(
        &format!("{aws}/2013-04-01/hostedzone/{zone}/rrset"),
        "route53",
        xml,
        &format!(
            r#"<ChangeResourceRecordSetsRequest xmlns="https://route53.amazonaws.com/doc/2013-04-01/"><ChangeBatch><Changes>{changes}</Changes></ChangeBatch></ChangeResourceRecordSetsRequest>"#
        ),
    );
    assert_eq!(status, "200", "{body}");

    // Floci keeps what each DKIM lookup found for 5 seconds (its
    // DKIM_LOOKUP_CACHE_TTL), and the refused send above found no records,
    // so the sends go on once a second for up to 20 seconds.
    let limit = Instant::now() + Duration::from_secs(20);
    let accepted = loop {
        if send().0 == "200" {
            break true;
        }
        if Instant::now() >= limit {
            break false;
        }
        std::thread::sleep(Duration::from_secs(1));
    };
    assert!(
        accepted,
        "the domain's sends stayed refused for 20 seconds: {}",
        send().1
    );
}

#[test]
fn an_sesv2_send_reaches_aws_ses_as_base64_raw_data_with_its_in_reply_to() {
    let Some(floci) = host_directory("floci-aws", "an_sesv2_send_reaches_aws_ses") else {
        return;
    };
    let setup = Setup::new(
        "mxvtest-floci-sesv2",
        "[service.outbound]\nkind = \"ses\"\n",
        Some(&floci),
    );
    setup.up();
    let aws = setup.aws();
    let (status, body) = post(
        &aws,
        "ses",
        "application/x-www-form-urlencoded",
        "Action=VerifyEmailIdentity&EmailAddress=sender%40example.test",
    );
    assert_eq!(status, "200", "{body}");

    let mime = "From: sender@example.test\r\nTo: person@example.test\r\nSubject: mxv-test-reply\r\nIn-Reply-To: <first@example.test>\r\nMIME-Version: 1.0\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nHello\r\n";
    let (status, body) = post(
        &format!("{aws}/v2/email/outbound-emails"),
        "ses",
        "application/json",
        &format!(
            r#"{{"FromEmailAddress":"sender@example.test","Destination":{{"ToAddresses":["person@example.test"]}},"Content":{{"Raw":{{"Data":"{}"}}}}}}"#,
            base64(mime.as_bytes())
        ),
    );
    assert_eq!(status, "200", "{body}");

    let sent = sent_raw(&aws);
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert!(
        sent[0].contains("In-Reply-To: <first@example.test>"),
        "{}",
        sent[0]
    );
    assert!(sent[0].contains("Subject: mxv-test-reply"), "{}", sent[0]);
}

/// The credentials that sign a request: an access key and, for a session,
/// its token.
struct Credentials {
    key: String,
    secret: String,
    token: Option<String>,
}

impl Credentials {
    /// Returns the `test` access key that mxv gives each process.
    fn of_mxv() -> Self {
        Self {
            key: "test".to_owned(),
            secret: "test".to_owned(),
            token: None,
        }
    }

    /// Sends the request that `args` describe to `service`, signed with
    /// these credentials, and returns the HTTP status and the body of the
    /// answer.
    fn send(&self, service: &str, args: &[&str]) -> (String, String) {
        let user = format!("{}:{}", self.key, self.secret);
        let scope = format!("aws:amz:us-east-1:{service}");
        let token = self
            .token
            .as_ref()
            .map(|token| format!("X-Amz-Security-Token: {token}"));
        let mut signed = vec!["--max-time", "30", "--user", &user, "--aws-sigv4", &scope];
        if let Some(token) = &token {
            signed.extend(["-H", token]);
        }
        signed.extend(args);
        curl(&signed)
    }

    /// Calls the operation `target` of KMS at `aws` with the JSON `body`,
    /// asserts that it succeeded, and returns the answer.
    fn kms(&self, aws: &str, target: &str, body: &Value) -> Value {
        let target = format!("X-Amz-Target: TrentService.{target}");
        let json = "Content-Type: application/x-amz-json-1.1";
        let body = body.to_string();
        let (status, answer) = self.send("kms", &["-H", &target, "-H", json, "-d", &body, aws]);
        assert_eq!(status, "200", "{target}: {answer}");
        serde_json::from_str(&answer).unwrap()
    }
}

/// Returns the text of the first `element` in the XML `document`.
fn text_of(document: &str, element: &str) -> String {
    document
        .split_once(&format!("<{element}>"))
        .and_then(|(_, rest)| rest.split_once(&format!("</{element}>")))
        .map(|(text, _)| text.to_owned())
        .unwrap_or_else(|| panic!("no {element} in {document}"))
}

/// Calls STS `AssumeRole` at `aws` for the role `mxv-test` with the session
/// tag `mxv-test-tag`, whose value is `tag`.
fn assume_role(aws: &str, tag: &str) -> (String, String) {
    assume_named_role(aws, "mxv-test", tag)
}

/// Calls STS `AssumeRole` at `aws` for the role `role` with the session tag
/// `mxv-test-tag`, whose value is `tag`.
fn assume_named_role(aws: &str, role: &str, tag: &str) -> (String, String) {
    let body = format!(
        "Action=AssumeRole&Version=2011-06-15&RoleArn=arn%3Aaws%3Aiam%3A%3A000000000000%3Arole%2F{role}&RoleSessionName=mxv-test&Tags.member.1.Key=mxv-test-tag&Tags.member.1.Value={tag}"
    );
    Credentials::of_mxv().send("sts", &["-d", &body, aws])
}

/// Returns the session of the `AssumeRole` that succeeds for `tag`.
fn session(aws: &str, tag: &str) -> Credentials {
    let (status, body) = assume_role(aws, tag);
    assert_eq!(status, "200", "{body}");
    Credentials {
        key: text_of(&body, "AccessKeyId"),
        secret: text_of(&body, "SecretAccessKey"),
        token: Some(text_of(&body, "SessionToken")),
    }
}

#[test]
fn sts_on_floci_gives_each_call_with_session_tags_its_own_keys_for_s3_and_kms_once_the_role_exists()
{
    let Some(floci) = host_directory("floci-aws", "sts_on_floci_gives_each_call") else {
        return;
    };
    let setup = Setup::new("mxvtest-floci-sts", EVERY_KIND, Some(&floci));
    setup.up();
    let aws = setup.aws();

    let (status, refused) = assume_role(&aws, "one");
    assert_eq!(status, "403", "{refused}");
    assert_eq!(text_of(&refused, "Code"), "AccessDenied");
    let trust = "%7B%22Version%22%3A%222012-10-17%22%2C%22Statement%22%3A%5B%7B%22Effect%22%3A%22Allow%22%2C%22Principal%22%3A%7B%22AWS%22%3A%22%2A%22%7D%2C%22Action%22%3A%5B%22sts%3AAssumeRole%22%2C%22sts%3ATagSession%22%5D%7D%5D%7D";
    let (status, body) = Credentials::of_mxv().send(
        "iam",
        &[
            "-d",
            &format!(
                "Action=CreateRole&Version=2010-05-08&RoleName=mxv-test&AssumeRolePolicyDocument={trust}"
            ),
            &aws,
        ],
    );
    assert_eq!(status, "200", "{body}");

    let (one, two) = (session(&aws, "one"), session(&aws, "two"));
    assert_ne!(one.key, two.key);
    assert_ne!(one.secret, two.secret);
    assert_ne!(one.token, two.token);

    for (name, session) in [("one", &one), ("two", &two)] {
        let (status, caller) = session.send(
            "sts",
            &["-d", "Action=GetCallerIdentity&Version=2011-06-15", &aws],
        );
        assert_eq!(status, "200", "{caller}");
        assert_eq!(
            text_of(&caller, "Arn"),
            "arn:aws:sts::000000000000:assumed-role/mxv-test/mxv-test"
        );

        let object = format!("{aws}/mxv-test-shared/{name}");
        let (status, body) = session.send("s3", &["-X", "PUT", "--data-binary", name, &object]);
        assert_eq!(status, "200", "{body}");
        assert_eq!(
            session.send("s3", &[&object]),
            ("200".to_owned(), name.to_owned())
        );

        let plain = base64(name.as_bytes());
        let sealed = session.kms(
            &aws,
            "Encrypt",
            &serde_json::json!({"KeyId": "alias/mxv-test-key", "Plaintext": plain}),
        );
        let opened = session.kms(
            &aws,
            "Decrypt",
            &serde_json::json!({"CiphertextBlob": sealed["CiphertextBlob"]}),
        );
        assert_eq!(opened["Plaintext"], plain, "{opened}");
    }
}
