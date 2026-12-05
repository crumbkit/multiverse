#![expect(
    clippy::disallowed_methods,
    reason = "the tests read the real clock and the files that the fake programs write"
)]

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use phase::{SecretRead, WorkspaceId};
use tempfile::TempDir;

use super::super::{Resolved, SecretProblem, SecretSource, UnitSecrets, of_unit};
use super::{HostReader, SourceFailure};
use crate::manifest::{AwsField, HostSource, Manifest};
use crate::name::WorkspaceName;
use crate::needs::Holder;
use crate::phase_plan::{CallerEnvironment, Inputs, ProxyUrls};
use crate::testing::write;

/// The fake token that the fake `gh` prints.
const FAKE_TOKEN: &str = "gho_faketoken0042";

/// The fake credentials that the fake `aws` prints, with a session token.
const FAKE_CREDENTIALS: &str = r#"{"Version": 1, "AccessKeyId": "AKIAFAKE0042", "SecretAccessKey": "fake-secret-0042", "SessionToken": "fake-session-0042", "Expiration": "2026-12-05T12:00:00Z"}"#;

/// Writes the executable shell script `body` as `name` in `bin`.
fn fake(bin: &Path, name: &str, body: &str) {
    std::fs::create_dir_all(bin).unwrap();
    let path = bin.join(name);
    write(&path, format!("#!/bin/sh\n{body}"));
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// Returns the caller's environment whose `PATH` is `bin` alone, with the
/// variables `vars`.
fn caller(bin: &Path, vars: &[(&str, &str)]) -> CallerEnvironment {
    let mut all = vec![(OsString::from("PATH"), bin.as_os_str().to_owned())];
    all.extend(
        vars.iter()
            .map(|(name, value)| (OsString::from(name), OsString::from(value))),
    );
    CallerEnvironment::from_vars(all)
}

fn soon() -> Instant {
    Instant::now() + Duration::from_secs(10)
}

fn github() -> HostSource {
    HostSource::GithubLogin {
        host: "github.com".to_owned(),
    }
}

fn aws(field: AwsField) -> HostSource {
    HostSource::AwsProfile {
        profile: "deploy".to_owned(),
        field,
    }
}

/// Returns the lines that the fake programs appended to `log`.
fn runs(log: &Path) -> Vec<String> {
    std::fs::read_to_string(log)
        .map(|text| text.lines().map(str::to_owned).collect())
        .unwrap_or_default()
}

#[test]
fn a_signed_in_gh_token_is_read_from_the_fake_gh_on_the_callers_path() {
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("bin");
    let log = dir.path().join("gh.log");
    fake(
        &bin,
        "gh",
        &format!(
            "echo \"$@\" >> '{}'\nprintf '%s\\n' '{FAKE_TOKEN}'\n",
            log.display()
        ),
    );
    let caller = caller(&bin, &[]);

    let token = HostReader::new(&caller).read(&github(), soon()).unwrap();

    assert_eq!(token.expose(), FAKE_TOKEN);
    assert_eq!(runs(&log), ["auth token --hostname github.com"]);
}

#[test]
fn a_gh_that_exits_with_an_error_fails_with_words_that_hold_none_of_its_output() {
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("bin");
    fake(
        &bin,
        "gh",
        &format!("echo 'leaked {FAKE_TOKEN}'\necho 'not logged in {FAKE_TOKEN}' >&2\nexit 1\n"),
    );
    let caller = caller(&bin, &[]);

    let failure = HostReader::new(&caller)
        .read(&github(), soon())
        .unwrap_err();

    assert_eq!(failure, SourceFailure::Failed);
    let reason = failure.reason(&github());
    assert_eq!(reason, "`gh auth token` exited with an error");
    let remedy = failure.remedy(&github(), "GH_TOKEN");
    assert_eq!(remedy, "sign in with `gh auth login --hostname github.com`");
}

#[test]
fn a_missing_gh_fails_as_not_installed_and_names_the_install() {
    let dir = tempfile::tempdir().unwrap();
    let caller = caller(&dir.path().join("empty"), &[]);

    let failure = HostReader::new(&caller)
        .read(&github(), soon())
        .unwrap_err();

    assert_eq!(failure, SourceFailure::NotInstalled);
    assert_eq!(failure.reason(&github()), "mxv found no `gh` on PATH");
    assert_eq!(
        failure.remedy(&github(), "GH_TOKEN"),
        "install the GitHub CLI, `gh`, and sign in with `gh auth login --hostname github.com`"
    );
}

#[test]
fn each_field_of_an_aws_profile_comes_from_one_run_of_aws() {
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("bin");
    let log = dir.path().join("aws.log");
    fake(
        &bin,
        "aws",
        &format!(
            "echo \"$@\" >> '{}'\nprintf '%s\\n' '{FAKE_CREDENTIALS}'\n",
            log.display()
        ),
    );
    let caller = caller(&bin, &[]);
    let reader = HostReader::new(&caller);

    let read = |field| {
        reader
            .read(&aws(field), soon())
            .unwrap()
            .expose()
            .to_owned()
    };

    assert_eq!(read(AwsField::AccessKeyId), "AKIAFAKE0042");
    assert_eq!(read(AwsField::SecretAccessKey), "fake-secret-0042");
    assert_eq!(read(AwsField::SessionToken), "fake-session-0042");
    assert_eq!(
        runs(&log),
        ["configure export-credentials --profile deploy --format process"]
    );
}

#[test]
fn an_aws_profile_without_a_session_token_fails_that_field_alone() {
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("bin");
    fake(
        &bin,
        "aws",
        "printf '%s' '{\"Version\": 1, \"AccessKeyId\": \"AKIAFAKE0042\", \"SecretAccessKey\": \"fake-secret-0042\"}'\n",
    );
    let caller = caller(&bin, &[]);
    let reader = HostReader::new(&caller);

    let failure = reader
        .read(&aws(AwsField::SessionToken), soon())
        .unwrap_err();

    assert_eq!(failure, SourceFailure::NoField(AwsField::SessionToken));
    let source = aws(AwsField::SessionToken);
    assert_eq!(
        failure.reason(&source),
        "the profile gives no session token"
    );
    assert_eq!(
        failure.remedy(&source, "AWS_SESSION_TOKEN"),
        "give the profile deploy temporary credentials, or make AWS_SESSION_TOKEN optional in starmap.toml"
    );
    assert!(reader.read(&aws(AwsField::AccessKeyId), soon()).is_ok());
}

#[test]
fn aws_output_that_is_not_its_json_is_unreadable_and_never_quoted() {
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("bin");
    fake(&bin, "aws", "printf '%s' 'AKIAFAKE0042 not json'\n");
    let caller = caller(&bin, &[]);

    let failure = HostReader::new(&caller)
        .read(&aws(AwsField::AccessKeyId), soon())
        .unwrap_err();

    assert_eq!(failure, SourceFailure::Unreadable);
    let reason = failure.reason(&aws(AwsField::AccessKeyId));
    assert!(!reason.contains("AKIAFAKE0042"), "{reason}");
    assert_eq!(
        reason,
        "`aws configure export-credentials` printed output that mxv could not read"
    );
}

#[test]
fn an_expired_aws_profile_names_its_sso_sign_in() {
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("bin");
    fake(
        &bin,
        "aws",
        "echo 'Error loading SSO Token' >&2\nexit 255\n",
    );
    let caller = caller(&bin, &[]);
    let source = aws(AwsField::AccessKeyId);

    let failure = HostReader::new(&caller).read(&source, soon()).unwrap_err();

    assert_eq!(failure, SourceFailure::Failed);
    assert_eq!(
        failure.reason(&source),
        "`aws configure export-credentials` exited with an error"
    );
    assert_eq!(
        failure.remedy(&source, "AWS_ACCESS_KEY_ID"),
        "sign in with `aws sso login --profile deploy`"
    );
}

#[test]
fn an_env_source_reads_the_callers_variable() {
    let dir = tempfile::tempdir().unwrap();
    let caller = caller(dir.path(), &[("NPM_TOKEN", "npm_fake0042")]);
    let source = HostSource::Env {
        variable: "NPM_TOKEN".to_owned(),
    };

    let value = HostReader::new(&caller).read(&source, soon()).unwrap();

    assert_eq!(value.expose(), "npm_fake0042");
}

#[test]
fn an_unset_env_source_fails_as_unset_and_names_the_variable_to_set() {
    let dir = tempfile::tempdir().unwrap();
    let caller = caller(dir.path(), &[]);
    let source = HostSource::Env {
        variable: "NPM_TOKEN".to_owned(),
    };

    let failure = HostReader::new(&caller).read(&source, soon()).unwrap_err();

    assert_eq!(failure, SourceFailure::Unset);
    assert_eq!(failure.reason(&source), "it is not set");
    assert_eq!(
        failure.remedy(&source, "NPM_TOKEN"),
        "set NPM_TOKEN in the shell you run mxv from"
    );
}

#[test]
fn a_gh_that_outlives_the_deadline_times_out_and_its_child_is_killed_with_it() {
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("bin");
    let pid = dir.path().join("child.pid");
    fake(
        &bin,
        "gh",
        &format!("sleep 30 &\necho $! > '{}'\nwait\n", pid.display()),
    );
    let caller = caller(&bin, &[]);

    let failure = HostReader::new(&caller)
        .read(&github(), Instant::now() + Duration::from_secs(1))
        .unwrap_err();

    assert_eq!(failure, SourceFailure::TimedOut);
    assert_eq!(
        failure.reason(&github()),
        "`gh auth token` did not answer within 20 seconds"
    );
    let child = std::fs::read_to_string(&pid).unwrap();
    #[expect(
        clippy::disallowed_methods,
        reason = "the test asks whether the fake gh's child still runs"
    )]
    let alive = std::process::Command::new("kill")
        .args(["-0", child.trim()])
        .status()
        .unwrap()
        .success();
    assert!(!alive, "the fake gh's child still runs");
}

/// The starmap file that the units read: a required GitHub token with no
/// bind, which the login Keychain would otherwise keep.
const SPEC: &str = "[variables.GH_TOKEN]\npurpose = \"The token the unit calls GitHub with.\"\ntype = \"string\"\nunset = \"required\"\nshow = \"withheld\"\nsource = \"secret\"\n";

/// A workspace of the checkouts `web` and `api`, each of whose one unit
/// reads [`SPEC`], and whose merged manifest holds `sources` under their
/// holders.
struct Workspace {
    /// The workspace's directory, which holds both checkouts.
    dir: TempDir,
    /// The merged manifest.
    manifest: Manifest,
}

impl Workspace {
    fn new(sources: &[(Holder, &str, HostSource)]) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let mut manifest = Manifest::parse(
            "[processes.web]\nargv = [\"web\"]\n\n[processes.api]\nargv = [\"api\"]\n",
            Path::new("/repo/mxv.toml"),
        )
        .unwrap();
        for unit in ["web", "api"] {
            std::fs::create_dir_all(root.join(unit)).unwrap();
            write(root.join(unit).join("starmap.toml"), SPEC);
            // A merged manifest gives each process the absolute directory
            // of its checkout.
            manifest.processes.get_mut(unit).unwrap().cwd = root.join(unit);
        }
        for (holder, name, source) in sources {
            manifest
                .secret_sources
                .entry(holder.clone())
                .or_default()
                .insert((*name).to_owned(), source.clone());
        }
        Self { dir, manifest }
    }

    fn root(&self) -> PathBuf {
        self.dir.path().canonicalize().unwrap()
    }

    /// Returns the secrets of the unit `name`.
    fn unit(&self, name: &str) -> UnitSecrets {
        let root = self.root();
        let workspace = WorkspaceName::try_from("triage".to_owned()).unwrap();
        let id = id();
        let ports = BTreeMap::new();
        let caller = CallerEnvironment::default();
        let inputs = Inputs {
            manifest: &self.manifest,
            workspace: &workspace,
            id: &id,
            checkout: &root,
            roots: vec![root.join("web"), root.join("api"), root.clone()],
            ports: &ports,
            workspace_dir: Some((&root, "mxv.toml")),
            grace: Duration::from_secs(5),
            caller: &caller,
            own_command: None,
            urls: ProxyUrls::default(),
            read_starmaps: true,
            origins: Vec::new(),
            native: Default::default(),
        };
        let process = self.manifest.processes.get(name).unwrap();
        of_unit(&inputs, name, process).unwrap().unwrap()
    }
}

fn id() -> WorkspaceId {
    WorkspaceId::try_from("0a1b2c3d4e5f60718293a4b5c6d7e8f9".to_owned()).unwrap()
}

#[test]
fn a_checkout_source_table_does_not_reach_another_checkouts_unit() {
    let workspace = Workspace::new(&[(Holder::Checkout("web".to_owned()), "GH_TOKEN", github())]);

    let web = workspace.unit("web");
    let api = workspace.unit("api");

    assert_eq!(
        web.reads(),
        [SecretRead::new("GH_TOKEN", "github-login", "github.com")]
    );
    assert_eq!(api.reads(), Vec::<SecretRead>::new());
    let asked = web.asked(&web.reads());
    assert_eq!(asked[0].file, workspace.root().join("web/mxv.toml"));
    assert_eq!(asked[0].source, SecretSource::Host(github()));
}

#[test]
fn a_workspace_source_table_reaches_every_unit() {
    let workspace = Workspace::new(&[(Holder::Workspace, "GH_TOKEN", github())]);

    for unit in ["web", "api"] {
        let secrets = workspace.unit(unit);

        assert_eq!(
            secrets.reads(),
            [SecretRead::new("GH_TOKEN", "github-login", "github.com")],
            "{unit}"
        );
        let asked = secrets.asked(&secrets.reads());
        assert_eq!(asked[0].file, workspace.root().join("mxv.toml"), "{unit}");
    }
}

#[test]
fn a_checkouts_own_table_wins_over_the_workspace_table_for_its_units() {
    let enterprise = HostSource::GithubLogin {
        host: "github.example.com".to_owned(),
    };
    let workspace = Workspace::new(&[
        (Holder::Workspace, "GH_TOKEN", github()),
        (Holder::Checkout("web".to_owned()), "GH_TOKEN", enterprise),
    ]);

    assert_eq!(
        workspace.unit("web").reads(),
        [SecretRead::new(
            "GH_TOKEN",
            "github-login",
            "github.example.com"
        )]
    );
    assert_eq!(
        workspace.unit("api").reads(),
        [SecretRead::new("GH_TOKEN", "github-login", "github.com")]
    );
}

/// Resolves `unit` with no starmap resolver and the fake `gh` of `bin`,
/// under `granted`.
fn resolve(unit: &UnitSecrets, bin: &Path, granted: &[SecretRead]) -> Resolved {
    let caller = caller(bin, &[]);
    let reader = HostReader::new(&caller);
    let manifest = Manifest::default();
    unit.resolve(&id(), &[], &reader, granted, soon(), &manifest)
}

#[test]
fn an_ungranted_source_is_never_read_and_fails_its_unit_as_not_granted() {
    let workspace = Workspace::new(&[(Holder::Workspace, "GH_TOKEN", github())]);
    let bin = workspace.root().join("bin");
    let log = workspace.root().join("gh.log");
    fake(
        &bin,
        "gh",
        &format!(
            "echo \"$@\" >> '{}'\nprintf '%s' '{FAKE_TOKEN}'\n",
            log.display()
        ),
    );

    let resolved = resolve(&workspace.unit("web"), &bin, &[]);

    let Resolved::Failed(failure) = resolved else {
        panic!("the unit started without a grant: {resolved:?}");
    };
    assert_eq!(failure.problem, SecretProblem::NotGranted);
    assert_eq!(failure.source, SecretSource::Host(github()));
    assert!(runs(&log).is_empty(), "mxv ran gh without a grant");
}

#[test]
fn a_source_granted_for_another_store_with_the_same_reference_is_never_read() {
    let profile = HostSource::GithubLogin {
        host: "deploy".to_owned(),
    };
    let workspace = Workspace::new(&[(Holder::Workspace, "GH_TOKEN", profile)]);
    let bin = workspace.root().join("bin");
    let log = workspace.root().join("gh.log");
    fake(
        &bin,
        "gh",
        &format!(
            "echo \"$@\" >> '{}'\nprintf '%s' '{FAKE_TOKEN}'\n",
            log.display()
        ),
    );

    let resolved = resolve(
        &workspace.unit("web"),
        &bin,
        &[SecretRead::new("GH_TOKEN", "aws-profile", "deploy")],
    );

    assert!(
        matches!(&resolved, Resolved::Failed(failure) if failure.problem == SecretProblem::NotGranted),
        "{resolved:?}"
    );
    assert!(runs(&log).is_empty(), "mxv ran gh without a grant");
}

#[test]
fn a_granted_source_gives_the_unit_its_value_in_place_of_the_starmap_bind() {
    let workspace = Workspace::new(&[(Holder::Workspace, "GH_TOKEN", github())]);
    let bin = workspace.root().join("bin");
    fake(&bin, "gh", &format!("printf '%s\\n' '{FAKE_TOKEN}'\n"));

    let resolved = resolve(
        &workspace.unit("web"),
        &bin,
        &[SecretRead::new("GH_TOKEN", "github-login", "github.com")],
    );

    let Resolved::Ready { values, notes } = resolved else {
        panic!("the unit failed: {resolved:?}");
    };
    assert!(notes.is_empty(), "{notes:?}");
    let values: Vec<(&str, &str)> = values
        .iter()
        .map(|(name, secret)| (name.as_str(), secret.expose()))
        .collect();
    assert_eq!(values, [("GH_TOKEN", FAKE_TOKEN)]);
}

#[test]
fn a_granted_source_that_cannot_be_read_fails_its_unit_with_the_source_failure() {
    let workspace = Workspace::new(&[(Holder::Workspace, "GH_TOKEN", github())]);
    let bin = workspace.root().join("bin");
    fake(&bin, "gh", "exit 1\n");

    let resolved = resolve(
        &workspace.unit("web"),
        &bin,
        &[SecretRead::new("GH_TOKEN", "github-login", "github.com")],
    );

    let Resolved::Failed(failure) = resolved else {
        panic!("the unit started: {resolved:?}");
    };
    assert_eq!(
        failure.problem,
        SecretProblem::Source(SourceFailure::Failed)
    );
    assert_eq!(failure.file, workspace.root().join("mxv.toml"));
}
