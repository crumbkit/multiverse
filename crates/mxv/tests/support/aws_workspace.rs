//! A workspace of end-to-end tests of the local AWS services, with its own
//! repository, state and config directories and block of host ports, and
//! the lookups of the AWS servers on the test runner's PATH. The tests of
//! Rustack and of Floci share it.
//!
//! A test that needs a server uses the one that the test runner's PATH
//! holds, and skips with a line that says so when it holds none, unless
//! `MXV_REQUIRE_HOST_BINARIES` is set, as CI sets it after it installs the
//! servers.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;
use snapbox::cmd::Command;
use tempfile::TempDir;

use crate::grants;
use crate::support::{GIT_ENV, PATH, repository};
use crate::test_ports::PortBlock;

/// Writes `text` to the file at `path`, as a person working in a checkout
/// would.
pub(crate) fn write(path: &Path, text: &str) {
    fs::write(path, text).unwrap();
}

/// Returns the directory of the test runner's PATH that holds `program`,
/// or `None`, and says that `test` skips, when none does and
/// `MXV_REQUIRE_HOST_BINARIES` is unset.
pub(crate) fn host_directory(program: &str, test: &str) -> Option<PathBuf> {
    let found = directory_of(program);
    if found.is_none() {
        assert!(
            std::env::var_os("MXV_REQUIRE_HOST_BINARIES").is_none(),
            "{test}: no directory of PATH holds {program}"
        );
        println!("skipping {test}: no directory of PATH holds {program}");
    }
    found
}

/// Returns the directory of the test runner's PATH that holds `rustack`,
/// for a test of Rustack's own behaviour, or `None`, and says that `test`
/// skips, when none does or when that directory also holds a `floci-aws`,
/// which `mxv-aws` would run in Rustack's place.
pub(crate) fn rustack_directory(test: &str) -> Option<PathBuf> {
    let found = host_directory("rustack", test)?;
    if found.join("floci-aws").is_file() {
        println!(
            "skipping {test}: {} holds floci-aws beside rustack, and mxv-aws runs floci-aws",
            found.display()
        );
        return None;
    }
    Some(found)
}

/// Returns the directory of the test runner's PATH that holds `floci-aws`, or
/// without one the directory that holds `rustack`, as `mxv-aws` chooses
/// between them, or `None`, and says that `test` skips, when neither is
/// there and `MXV_REQUIRE_HOST_BINARIES` is unset.
pub(crate) fn aws_directory(test: &str) -> Option<PathBuf> {
    directory_of("floci-aws").or_else(|| host_directory("rustack", test))
}

/// Returns the first directory of the test runner's PATH that holds a file
/// named `program`.
fn directory_of(program: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path).find(|dir| dir.join(program).is_file())
}

/// A temporary directory with a repository, a workspace root, state and
/// config directories, an empty home directory and a temporary directory
/// for the workspace's apps, and one workspace, which it stops when it
/// drops.
pub(crate) struct Setup {
    /// The temporary directory.
    pub(crate) dir: TempDir,
    /// The workspace's name.
    pub(crate) name: String,
    /// The PATH of each run of mxv: the directory of the host's `floci-aws` or
    /// `rustack`, when the test uses one, then git's.
    pub(crate) path: String,
    /// The block of host ports that the state directory allocates from.
    pub(crate) ports: PortBlock,
}

impl Setup {
    /// Creates the workspace `name` with `manifest` as its `mxv.toml`, whose
    /// runs of mxv find their AWS server in `server`, when it is given.
    pub(crate) fn new(name: &str, manifest: &str, server: Option<&Path>) -> Self {
        // The sandbox denies the per-user temporary directory, so the
        // test's files lie in the build's target directory.
        let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
        repository(&dir.path().canonicalize().unwrap());
        let path = server.map_or_else(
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
        fs::create_dir_all(setup.home()).unwrap();
        write(&config, &setup.ports.config_line());
        let (exit, document) = setup.json(&["new", name, "--repo", "app"]);
        assert_eq!(exit, 0, "{document}");
        setup.write_manifest(manifest);
        setup
    }

    pub(crate) fn root(&self) -> PathBuf {
        self.dir.path().canonicalize().unwrap()
    }

    pub(crate) fn checkout(&self) -> PathBuf {
        self.root().join("workspaces").join(&self.name).join("app")
    }

    /// The `HOME` of each run of mxv, an empty directory that no other
    /// file of the test lies in.
    pub(crate) fn home(&self) -> PathBuf {
        self.root().join("home")
    }

    /// The `TMPDIR` of each run of mxv, which `mxv-aws` receives.
    pub(crate) fn tmp(&self) -> PathBuf {
        self.root().join("tmp")
    }

    pub(crate) fn write_manifest(&self, manifest: &str) {
        write(&self.checkout().join("mxv.toml"), manifest);
    }

    /// Returns the command `mxv <args>` with temporary XDG directories and
    /// an AWS profile and access key in its environment, which no process
    /// of the workspace may receive.
    pub(crate) fn command(&self, args: &[&str]) -> Command {
        let root = self.root();
        grants::before(&root.join("state/mxv"), args);
        Command::new(env!("CARGO_BIN_EXE_mxv"))
            .args(args)
            .current_dir(&root)
            .env_clear()
            .env("PATH", &self.path)
            .envs(GIT_ENV.iter().copied())
            .env("HOME", self.home())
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
    pub(crate) fn json(&self, args: &[&str]) -> (i32, Value) {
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
    pub(crate) fn up(&self) -> Value {
        let (exit, document) = self.json(&["up", "-w", &self.name]);
        assert_eq!(exit, 0, "{document}");
        document
    }

    /// Runs `mxv down` and asserts that it succeeded.
    pub(crate) fn down(&self) -> Value {
        let (exit, document) = self.json(&["down", "-w", &self.name]);
        assert_eq!(exit, 0, "{document}");
        document
    }

    /// Returns the host port that the workspace holds for `port`.
    pub(crate) fn port(&self, port: &str) -> u16 {
        let (_, shown) = self.json(&["show", &self.name]);
        u16::try_from(shown["data"][0]["ports"][port].as_u64().unwrap()).unwrap()
    }

    /// Returns the log of the app `name`, whose path its status row names.
    pub(crate) fn log(&self, name: &str) -> String {
        let (_, status) = self.json(&["status", "-w", &self.name, "--long"]);
        let path = row(&status, name)["log"].as_str().unwrap().to_owned();
        fs::read_to_string(path).unwrap()
    }

    /// Returns `http://127.0.0.1:<port>` of the workspace's `mxv-aws`.
    pub(crate) fn aws(&self) -> String {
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
pub(crate) fn curl(args: &[&str]) -> (String, String) {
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

/// Returns the row of `name` in `document`.
pub(crate) fn row<'a>(document: &'a Value, name: &str) -> &'a Value {
    document["data"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["name"] == name)
        .unwrap_or_else(|| panic!("no row {name} in {document}"))
}

/// Returns `text` as a TOML basic string.
pub(crate) fn toml_string(text: &str) -> String {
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

/// The script of a process that saves its environment and asks STS for a
/// session, with a session tag, of the role whose ARN its variable
/// `ORDERS_ROLE_ARN` holds. It fails when STS refuses the session.
const ASSUME_DECLARED: &str = r#"set -e
env | sort > env.txt
curl -sSf -X POST "$AWS_ENDPOINT_URL_STS" -H 'Authorization: AWS4-HMAC-SHA256 Credential=test/20260101/us-east-1/sts/aws4_request, SignedHeaders=host, Signature=0' -d 'Action=AssumeRole&Version=2011-06-15&RoleSessionName=mxv-test&Tags.member.1.Key=mxv-test-tag&Tags.member.1.Value=one' --data-urlencode "RoleArn=$ORDERS_ROLE_ARN" > sts.xml
echo ready
trap 'exit 0' TERM
sleep 600 & wait"#;

/// Returns a manifest whose sts service declares the role `orders-account`
/// and whose process `server` assumes it and is ready once it has a session.
pub(crate) fn assumes_declared_role() -> String {
    format!(
        "[service.identity]\nkind = \"sts\"\nroles.orders-account = {{}}\nenv = {{ ORDERS_ROLE_ARN = \"{{role_arn.orders-account}}\" }}\n\n[processes.server]\nargv = [\"sh\", \"-c\", {}]\nneeds = [\"identity\"]\nready = {{ log = \"^ready$\", timeout_seconds = 120 }}\n",
        toml_string(ASSUME_DECLARED)
    )
}
