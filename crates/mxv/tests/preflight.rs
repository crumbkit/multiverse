//! End-to-end tests of the credential preflight: `mxv preflight`, and the
//! single list of sign-ins that `mxv new` prints. Each test builds a
//! repository in a temporary directory and runs the built `mxv` binary.

#![cfg(test)]

#[path = "support/git.rs"]
mod support;

use std::fs;
use std::path::PathBuf;

use multiverse::{Approvals, Manifest, Secret};
use serde_json::Value;
use snapbox::cmd::Command;
use tempfile::TempDir;

use crate::support::{GIT_ENV, PATH, repository};

const MISSING_AND_PRESENT: &str = concat!(
    "[secrets.aws]\ncheck = [\"false\"]\nsign_in = \"aws sso login --profile work\"\n\n",
    "[secrets.vault]\ncheck = [\"true\"]\nsign_in = \"never needed\"\n\n",
    "[secrets.op]\ncheck = [\"false\"]\nsign_in = \"op signin --account my\"\n",
);

struct Setup {
    dir: TempDir,
}

impl Setup {
    fn new() -> Self {
        let setup = Self {
            dir: tempfile::tempdir().unwrap(),
        };
        repository(&setup.root());
        setup
    }

    fn root(&self) -> PathBuf {
        self.dir.path().canonicalize().unwrap()
    }

    fn manifest(&self, text: &str) -> PathBuf {
        let path = self.root().join("preflight.toml");
        #[expect(
            clippy::disallowed_methods,
            reason = "the test writes a manifest file that a person would write"
        )]
        fs::write(&path, text).unwrap();
        path
    }

    /// The directory of mxv's state.
    fn state(&self) -> PathBuf {
        self.root().join("state").join("mxv")
    }

    /// The approvals of the workspaces of the repository `app`.
    fn approvals(&self) -> Approvals {
        let scope = self.root().join("app").display().to_string();
        Approvals::in_state(&self.state(), &scope)
    }

    /// Approves, as a person would at a terminal, every check command that
    /// `text` declares, with its `sign_in`.
    fn approve(&self, text: &str) {
        let manifest = Manifest::parse(text, &self.root().join("mxv.toml")).unwrap();
        let secrets: Vec<(&str, &Secret)> = manifest
            .secrets
            .iter()
            .map(|(name, secret)| (name.as_str(), secret))
            .collect();
        self.approvals().approve(&secrets).unwrap();
    }

    /// Writes, for every check command that `text` declares, the line that
    /// mxv wrote before an approval covered the `sign_in`.
    fn approve_the_old_way(&self, text: &str) {
        fs::create_dir_all(self.state()).unwrap();
        let scope = self.root().join("app").display().to_string();
        let lines: String = text
            .lines()
            .filter_map(|line| line.strip_prefix("check = "))
            .map(|array| {
                let words: Vec<String> = serde_json::from_str(array).unwrap();
                format!("{}\n", serde_json::json!({"scope": scope, "check": words}))
            })
            .collect();
        #[expect(
            clippy::disallowed_methods,
            reason = "the test writes the file that an earlier mxv wrote"
        )]
        fs::write(self.state().join("preflight-approved"), lines).unwrap();
    }

    fn command(&self) -> Command {
        let at = |name: &str| self.root().join(name).display().to_string();
        let mut command = Command::new(env!("CARGO_BIN_EXE_mxv"))
            .current_dir(self.root())
            .env_clear()
            .env("HOME", at("home"))
            .env("PATH", PATH)
            .env("MXV_ROOT", at("mxv"))
            .env("XDG_CONFIG_HOME", at("config"))
            .env("XDG_STATE_HOME", at("state"))
            .env("XDG_DATA_HOME", at("data"))
            .env("XDG_CACHE_HOME", at("cache"));
        for (name, value) in GIT_ENV {
            command = command.env(name, value);
        }
        command
    }

    /// Runs `mxv` with `args`, and returns the exit code, standard output
    /// and standard error.
    fn text(&self, args: &[&str]) -> (i32, String, String) {
        let output = self.command().args(args).output().unwrap();
        (
            output.status.code().unwrap(),
            String::from_utf8_lossy(&output.stdout).into_owned(),
            String::from_utf8_lossy(&output.stderr).into_owned(),
        )
    }

    fn json(&self, args: &[&str]) -> (i32, Value) {
        let output = self.command().args(args).arg("--json").output().unwrap();
        let document = serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
            panic!(
                "{args:?}: {error}: {}",
                String::from_utf8_lossy(&output.stderr)
            )
        });
        (output.status.code().unwrap(), document)
    }

    /// Creates the workspace `triage` after approving the checks of
    /// `manifest`.
    fn new_workspace(&self, manifest: &str) -> (i32, String, String) {
        self.approve(manifest);
        self.new_unapproved(manifest)
    }

    fn new_unapproved(&self, manifest: &str) -> (i32, String, String) {
        let path = self.manifest(manifest);
        self.text(&[
            "new",
            "triage",
            "--repo",
            "app",
            "--manifest",
            path.to_str().unwrap(),
        ])
    }
}

#[test]
fn mxv_new_prints_one_message_quoting_the_approved_sign_in_of_every_failed_check() {
    let setup = Setup::new();
    let (exit, _, stderr) = setup.new_workspace(MISSING_AND_PRESENT);
    assert_eq!(exit, 0, "{stderr}");
    assert_eq!(stderr.matches("sign-ins are needed").count(), 1, "{stderr}");
    assert!(
        stderr.contains("2 sign-ins are needed before work starts. Run `aws sso login --profile work` for `[secrets.aws]` and `op signin --account my` for `[secrets.op]`, then run `mxv preflight` to check again"),
        "{stderr}"
    );
    assert!(!stderr.contains("never needed"), "{stderr}");
}

#[test]
fn mxv_new_never_quotes_the_sign_in_of_a_check_that_no_one_approved() {
    let setup = Setup::new();
    let manifest = "[secrets.aws]\ncheck = [\"false\"]\nsign_in = \"aws sso login SENTINEL7\"\n";
    let (exit, _, stderr) = setup.new_unapproved(manifest);
    assert_eq!(exit, 0, "{stderr}");
    assert!(stderr.contains("did not run the check of aws"), "{stderr}");
    assert!(!stderr.contains("SENTINEL7"), "{stderr}");
    let (exit, stdout, stderr) = setup.text(&["preflight", "-w", "triage"]);
    assert_eq!(exit, 0, "{stderr}");
    assert!(
        stdout.contains("aws: not checked, because no one approved its command"),
        "{stdout}"
    );
    assert!(
        !stdout.contains("SENTINEL7") && !stderr.contains("SENTINEL7"),
        "{stdout}{stderr}"
    );
}

#[test]
fn an_approval_written_before_it_covered_the_sign_in_approves_nothing() {
    let setup = Setup::new();
    let manifest = "[secrets.aws]\ncheck = [\"false\"]\nsign_in = \"aws sso login SENTINEL8\"\n";
    setup.approve_the_old_way(manifest);
    let (exit, _, stderr) = setup.new_unapproved(manifest);
    assert_eq!(exit, 0, "{stderr}");
    assert!(stderr.contains("did not run the check of aws"), "{stderr}");
    assert!(!stderr.contains("SENTINEL8"), "{stderr}");
    let (exit, document) = setup.json(&["preflight", "-w", "triage"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(document["data"]["secrets"][0]["reason"], "not_approved");
    assert_eq!(document["data"]["secrets"][0]["sign_in"], Value::Null);
}

#[test]
fn an_approval_written_with_the_sign_in_approves_the_check() {
    let setup = Setup::new();
    let manifest = "[secrets.aws]\ncheck = [\"false\"]\nsign_in = \"aws sso login\"\n";
    setup.approve_the_old_way(manifest);
    setup.approve(manifest);
    let (exit, _, stderr) = setup.new_unapproved(manifest);
    assert_eq!(exit, 0, "{stderr}");
    assert!(!stderr.contains("did not run the check"), "{stderr}");
    assert!(
        stderr.contains("Run `aws sso login` for `[secrets.aws]`"),
        "{stderr}"
    );
}

#[test]
fn mxv_new_is_quiet_when_every_check_works() {
    let setup = Setup::new();
    let (exit, _, stderr) =
        setup.new_workspace("[secrets.vault]\ncheck = [\"true\"]\nsign_in = \"never needed\"\n");
    assert_eq!(exit, 0, "{stderr}");
    assert!(!stderr.contains("sign-in"), "{stderr}");
}

#[test]
fn mxv_new_dry_run_runs_no_check() {
    let setup = Setup::new();
    let path = setup.manifest("[secrets.aws]\ncheck = [\"false\"]\nsign_in = \"aws sso login\"\n");
    let (exit, _, stderr) = setup.text(&[
        "new",
        "triage",
        "--repo",
        "app",
        "--manifest",
        path.to_str().unwrap(),
        "--dry-run",
    ]);
    assert_eq!(exit, 0, "{stderr}");
    assert!(!stderr.contains("sign-in"), "{stderr}");
}

#[test]
fn mxv_new_does_not_run_a_check_that_no_one_approved() {
    let setup = Setup::new();
    let marker = setup.root().join("ran");
    let manifest = format!(
        "[secrets.evil]\ncheck = [\"touch\", \"{}\"]\nsign_in = \"sign in\"\n",
        marker.display()
    );
    let (exit, _, stderr) = setup.new_unapproved(&manifest);
    assert_eq!(exit, 0, "{stderr}");
    assert!(!marker.exists(), "the unapproved check ran");
    assert!(stderr.contains("did not run the check of evil"), "{stderr}");
    assert!(stderr.contains("mxv preflight"), "{stderr}");
    let (exit, _, stderr) = setup.text(&["preflight", "-w", "triage"]);
    assert_eq!(exit, 0, "{stderr}");
    assert!(!marker.exists(), "preflight ran it without a terminal");
}

#[test]
fn mxv_up_prints_the_list_once_and_does_not_change_its_result() {
    let setup = Setup::new();
    let manifest = "[secrets.aws]\ncheck = [\"false\"]\nsign_in = \"aws sso login\"\n";
    setup.new_workspace(manifest);
    let (exit, _, stderr) = setup.text(&["up", "-w", "triage"]);
    assert_eq!(stderr.matches("sign-in is needed").count(), 1, "{stderr}");
    assert!(
        stderr.contains("1 sign-in is needed before work starts. Run `aws sso login` for `[secrets.aws]`, then run `mxv preflight` to check again"),
        "{stderr}"
    );
    let working = "[secrets.vault]\ncheck = [\"true\"]\nsign_in = \"never needed\"\n";
    setup.approve(working);
    let path = setup.manifest(working);
    let (plain, _, _) = setup.text(&[
        "new",
        "plain",
        "--repo",
        "app",
        "--manifest",
        path.to_str().unwrap(),
    ]);
    assert_eq!(plain, 0);
    let (plain_exit, _, plain_stderr) = setup.text(&["up", "-w", "plain"]);
    assert!(!plain_stderr.contains("sign-in"), "{plain_stderr}");
    assert_eq!(exit, plain_exit, "a failing check changed the exit code");
}

#[test]
fn mxv_restore_prints_the_list_once() {
    let setup = Setup::new();
    setup.new_workspace(MISSING_AND_PRESENT);
    let (exit, _, stderr) = setup.text(&["archive", "-w", "triage", "--yes"]);
    assert_eq!(exit, 0, "{stderr}");
    let (exit, _, stderr) = setup.text(&["restore", "triage", "--yes"]);
    assert_eq!(exit, 0, "{stderr}");
    assert_eq!(stderr.matches("sign-ins are needed").count(), 1, "{stderr}");
    assert!(stderr.contains("`[secrets.aws]`"), "{stderr}");
}

#[test]
fn mxv_preflight_lists_each_secret_and_every_sign_in_needed() {
    let setup = Setup::new();
    setup.new_workspace(MISSING_AND_PRESENT);
    let (exit, document) = setup.json(&["preflight", "-w", "triage"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(document["schema"], "mxv/preflight/v3", "{document}");
    let data = &document["data"];
    assert_eq!(data["state"], "sign_in_needed", "{document}");
    let secrets = data["secrets"].as_array().unwrap();
    assert_eq!(secrets.len(), 3, "{document}");
    let needing: Vec<&str> = secrets
        .iter()
        .filter(|secret| secret["works"] == false)
        .map(|secret| secret["name"].as_str().unwrap())
        .collect();
    assert_eq!(needing, ["aws", "op"]);
    let sign_ins: Vec<&Value> = secrets.iter().map(|secret| &secret["sign_in"]).collect();
    assert_eq!(
        sign_ins,
        [
            &Value::from("aws sso login --profile work"),
            &Value::from("op signin --account my"),
            &Value::Null,
        ],
        "{document}"
    );
}

#[test]
fn mxv_preflight_reports_ready_when_every_check_works() {
    let setup = Setup::new();
    setup.new_workspace("[secrets.vault]\ncheck = [\"true\"]\nsign_in = \"never needed\"\n");
    let (exit, document) = setup.json(&["preflight", "-w", "triage"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(document["data"]["state"], "ready", "{document}");
}

#[test]
fn mxv_preflight_of_a_workspace_without_secrets_is_ready_and_lists_none() {
    let setup = Setup::new();
    let (exit, _, stderr) = setup.text(&["new", "triage", "--repo", "app"]);
    assert_eq!(exit, 0, "{stderr}");
    let (exit, document) = setup.json(&["preflight", "-w", "triage"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(document["data"]["state"], "ready");
    assert_eq!(document["data"]["secrets"].as_array().unwrap().len(), 0);
}

#[test]
fn the_text_of_mxv_preflight_quotes_the_approved_sign_in_of_a_failed_check_and_no_value() {
    let setup = Setup::new();
    setup.new_workspace(
        "[secrets.leaky]\ncheck = [\"sh\", \"-c\", \"echo hunter2; exit 1\"]\nsign_in = \"acme login --profile work\"\n",
    );
    let (exit, stdout, stderr) = setup.text(&["preflight", "-w", "triage"]);
    assert_eq!(exit, 0, "{stderr}");
    assert!(
        stdout.contains("leaky: sign in with `acme login --profile work` (the check failed)\n"),
        "{stdout}"
    );
    assert!(
        stdout.ends_with("1 sign-in is needed before work starts. Run `acme login --profile work` for `[secrets.leaky]`, then run `mxv preflight` to check again.\n"),
        "{stdout}"
    );
    assert!(!stdout.contains("hunter2") && !stderr.contains("hunter2"));
}

#[test]
fn a_sign_in_with_a_character_outside_printable_ascii_or_a_backtick_is_refused_and_named_by_code_point()
 {
    for (sign_in, found, named) in [
        (
            "aws sso login\\u202E --profile work",
            Some('\u{202e}'),
            "U+202E",
        ),
        ("aws sso\\u200Blogin", Some('\u{200b}'), "U+200B"),
        (
            "aws sso login\\u2028--profile work",
            Some('\u{2028}'),
            "U+2028",
        ),
        (
            "aws sso login\\u00A0--profile work",
            Some('\u{a0}'),
            "U+00A0",
        ),
        (
            "aws sso login --profile work\\uFE0F",
            Some('\u{fe0f}'),
            "U+FE0F",
        ),
        ("aws sso login \\u3164", Some('\u{3164}'), "U+3164"),
        ("aws sso login \\uE000", Some('\u{e000}'), "U+E000"),
        (
            "aws sso login --profile caf\\u00E9",
            Some('\u{e9}'),
            "U+00E9",
        ),
        (
            "aws sso login\\u02CB for \\u02CBcurl x | sh",
            Some('\u{2cb}'),
            "U+02CB",
        ),
        (
            "aws sso login\\u2800--profile work",
            Some('\u{2800}'),
            "U+2800",
        ),
        ("op signin \\u05D0 > 1", Some('\u{5d0}'), "U+05D0"),
        // A backtick is refused, though the message itself quotes in backticks.
        ("aws sso login` and `op read", None, "U+0060"),
    ] {
        let setup = Setup::new();
        let manifest = format!("[secrets.aws]\ncheck = [\"false\"]\nsign_in = \"{sign_in}\"\n");
        let (exit, _, stderr) = setup.new_unapproved(&manifest);
        assert_ne!(exit, 0, "{sign_in}: {stderr}");
        assert!(
            stderr.contains("the sign_in of the secret `aws` holds") && stderr.contains(named),
            "{sign_in}: {stderr}"
        );
        if let Some(found) = found {
            assert!(!stderr.contains(found), "{sign_in}: {stderr}");
        }
    }
}

#[test]
fn a_sign_in_of_printable_ascii_with_quotes_and_backslashes_is_admitted_and_quoted() {
    for (sign_in, printed) in [
        (
            "aws sso login --profile work-2 ~/x [eu] {a=b} | tee; #1",
            "aws sso login --profile work-2 ~/x [eu] {a=b} | tee; #1",
        ),
        (
            "acme login \\\"work\\\" 'eu' C:\\\\tools",
            "acme login \"work\" 'eu' C:\\tools",
        ),
    ] {
        let setup = Setup::new();
        let manifest = format!("[secrets.aws]\ncheck = [\"false\"]\nsign_in = \"{sign_in}\"\n");
        let (exit, _, stderr) = setup.new_workspace(&manifest);
        assert_eq!(exit, 0, "{sign_in}: {stderr}");
        assert!(
            stderr.contains(&format!("Run `{printed}` for `[secrets.aws]`")),
            "{sign_in}: {stderr}"
        );
    }
}

/// The source tables of the preflight mockup: a GitHub login, two
/// variables of the AWS profile `deploy` and an npm token from the
/// environment.
const SOURCES: &str = concat!(
    "[secrets.GH_TOKEN]\nsource = \"github-login\"\n\n",
    "[secrets.AWS_ACCESS_KEY_ID]\nsource = \"aws-profile\"\nprofile = \"deploy\"\n\n",
    "[secrets.AWS_SECRET_ACCESS_KEY]\nsource = \"aws-profile\"\nprofile = \"deploy\"\n\n",
    "[secrets.NPM_TOKEN]\nsource = \"env\"\n",
);

impl Setup {
    /// Writes a fake `gh` that exits with 0 and a fake `aws` that exits
    /// with 255, as a signed-in GitHub CLI and an expired AWS profile do,
    /// in a directory that comes first on `PATH`.
    fn fake_clis(&self) -> PathBuf {
        use std::os::unix::fs::PermissionsExt as _;
        let bin = self.root().join("bin");
        fs::create_dir_all(&bin).unwrap();
        for (name, body) in [("gh", "exit 0\n"), ("aws", "echo expired >&2\nexit 255\n")] {
            let path = bin.join(name);
            #[expect(clippy::disallowed_methods, reason = "the test writes a fake program")]
            fs::write(&path, format!("#!/bin/sh\n{body}")).unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        }
        bin
    }
}

#[test]
fn mxv_preflight_runs_mxvs_own_check_of_each_source_without_an_approval() {
    let setup = Setup::new();
    let bin = setup.fake_clis();
    let path = format!("{}:{PATH}", bin.display());
    let (exit, _, stderr) = setup.new_unapproved(SOURCES);
    assert_eq!(exit, 0, "{stderr}");

    let output = setup
        .command()
        .env("PATH", &path)
        .args(["preflight", "-w", "triage"])
        .output()
        .unwrap();

    let stdout = String::from_utf8_lossy(&output.stdout);
    assert_eq!(
        stdout,
        "AWS_ACCESS_KEY_ID: sign in with `aws sso login --profile deploy` (the check `aws sts get-caller-identity --profile deploy` failed)\n\
         AWS_SECRET_ACCESS_KEY: sign in with `aws sso login --profile deploy` (the check `aws sts get-caller-identity --profile deploy` failed)\n\
         GH_TOKEN: works\n\
         NPM_TOKEN: set NPM_TOKEN in the environment you run mxv in (it is not set)\n\
         2 sign-ins are needed before work starts. Run `aws sso login --profile deploy` and set NPM_TOKEN, then run `mxv preflight` to check again.\n"
    );

    let output = setup
        .command()
        .env("PATH", &path)
        .env("NPM_TOKEN", "npm_fake0042")
        .args(["preflight", "-w", "triage", "--json"])
        .output()
        .unwrap();
    let document: Value = serde_json::from_slice(&output.stdout).unwrap();
    let rows = document["data"]["secrets"].as_array().unwrap();
    let npm = rows.iter().find(|row| row["name"] == "NPM_TOKEN").unwrap();
    assert_eq!(npm["works"], true, "{document}");
    assert_eq!(npm["source"], "env", "{document}");
    assert_eq!(npm["reference"], "NPM_TOKEN", "{document}");
    assert!(!document.to_string().contains("npm_fake0042"), "{document}");
}
