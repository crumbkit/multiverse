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

use super::super::{
    Allowed, Resolved, SECRET_WAIT, SecretProblem, SecretSource, UnitSecrets, Unlock, of_unit,
    renew,
};
use super::{HostReader, SourceFailure};
use crate::manifest::{AwsField, HostSource, Manifest};
use crate::name::WorkspaceName;
use crate::needs::Holder;
use crate::phase_plan::{CallerEnvironment, Inputs, ProxyUrls};
use crate::runs::ProcessNote;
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
/// variables `vars`. A fake therefore names any program it runs by its
/// absolute path, such as `/bin/sleep`, and no real `gh` or `aws` is found.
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
        &format!("/bin/sleep 30 &\necho $! > '{}'\nwait\n", pid.display()),
    );
    let caller = caller(&bin, &[]);

    let failure = HostReader::new(&caller)
        .read(&github(), Instant::now() + Duration::from_secs(1))
        .unwrap_err();

    assert_eq!(failure, SourceFailure::TimedOut);
    assert_eq!(
        failure.reason(&github()),
        "`gh auth token` did not answer before the unit's 20 seconds to read its secrets ran out"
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
        Self::with_spec(SPEC, sources)
    }

    /// Returns the workspace whose units each read the starmap file `spec`.
    fn with_spec(spec: &str, sources: &[(Holder, &str, HostSource)]) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let mut manifest = Manifest::parse(
            "[processes.web]\nargv = [\"web\"]\n\n[processes.api]\nargv = [\"api\"]\n",
            Path::new("/repo/mxv.toml"),
        )
        .unwrap();
        for unit in ["web", "api"] {
            std::fs::create_dir_all(root.join(unit)).unwrap();
            write(root.join(unit).join("starmap.toml"), spec);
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
    let asked = web.asked(&web.reads().into());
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
        let asked = secrets.asked(&secrets.reads().into());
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
    unit.resolve(
        &id(),
        &[],
        &reader,
        &Allowed {
            granted: granted.to_vec(),
            ..Allowed::default()
        },
        &Unlock::new(SECRET_WAIT),
        &manifest,
    )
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

#[test]
fn a_gh_on_a_relative_path_entry_is_never_run_and_fails_as_not_installed() {
    let dir = tempfile::tempdir_in(".").unwrap();
    let log = std::fs::canonicalize(dir.path()).unwrap().join("gh.log");
    fake(
        dir.path(),
        "gh",
        &format!(
            "echo ran >> '{}'\nprintf '%s\\n' '{FAKE_TOKEN}'\n",
            log.display()
        ),
    );
    let relative = PathBuf::from(dir.path().file_name().unwrap());
    let caller = caller(&relative, &[]);

    let failure = HostReader::new(&caller)
        .read(&github(), soon())
        .unwrap_err();

    assert_eq!(failure, SourceFailure::NotInstalled);
    assert!(
        runs(&log).is_empty(),
        "mxv ran the gh of a relative PATH entry"
    );
}

#[test]
fn a_gh_on_an_absolute_path_entry_after_a_relative_one_is_run() {
    let dir = tempfile::tempdir_in(".").unwrap();
    fake(
        dir.path(),
        "gh",
        &format!("printf '%s\\n' '{FAKE_TOKEN}'\n"),
    );
    let relative = PathBuf::from(dir.path().file_name().unwrap());
    let absolute = std::fs::canonicalize(dir.path()).unwrap();
    let path = std::env::join_paths([relative, absolute]).unwrap();
    let caller = CallerEnvironment::from_vars([(OsString::from("PATH"), path)]);

    let token = HostReader::new(&caller).read(&github(), soon()).unwrap();

    assert_eq!(token.expose(), FAKE_TOKEN);
}

#[test]
fn a_timed_out_read_is_kept_for_the_run_and_the_next_unit_says_an_earlier_read_timed_out() {
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("bin");
    let log = dir.path().join("gh.log");
    fake(
        &bin,
        "gh",
        &format!("echo ran >> '{}'\n/bin/sleep 30\n", log.display()),
    );
    let caller = caller(&bin, &[]);
    let reader = HostReader::new(&caller);

    let first = reader
        .read(&github(), Instant::now() + Duration::from_millis(500))
        .unwrap_err();
    let started = Instant::now();
    let second = reader.read(&github(), soon()).unwrap_err();

    assert_eq!(first, SourceFailure::TimedOut);
    assert_eq!(second, SourceFailure::TimedOutBefore);
    assert!(started.elapsed() < Duration::from_secs(2));
    assert_eq!(runs(&log).len(), 1);
    assert_eq!(
        second.reason(&github()),
        "`gh auth token` did not answer for an earlier unit of this run, so mxv did not run it again"
    );
}

#[test]
fn a_failed_read_is_kept_so_the_next_unit_does_not_run_gh_again() {
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("bin");
    let log = dir.path().join("gh.log");
    fake(
        &bin,
        "gh",
        &format!("echo ran >> '{}'\nexit 1\n", log.display()),
    );
    let caller = caller(&bin, &[]);
    let reader = HostReader::new(&caller);

    for _ in 0..2 {
        assert_eq!(
            reader.read(&github(), soon()).unwrap_err(),
            SourceFailure::Failed
        );
    }

    assert_eq!(runs(&log).len(), 1);
}

#[test]
fn an_aws_grant_names_the_field_so_another_field_is_another_reference() {
    let secret = SecretSource::Host(aws(AwsField::SecretAccessKey));
    let key = SecretSource::Host(aws(AwsField::AccessKeyId));

    assert_eq!(
        secret.reference().as_deref(),
        Some("deploy#SecretAccessKey")
    );
    assert_eq!(key.reference().as_deref(), Some("deploy#AccessKeyId"));
    assert_eq!(
        secret.granted_words(),
        "the secret access key of the AWS profile deploy, through `aws configure export-credentials`"
    );
}

#[test]
fn a_grant_for_one_aws_field_does_not_cover_another_and_aws_never_runs() {
    let workspace = Workspace::new(&[(
        Holder::Workspace,
        "GH_TOKEN",
        aws(AwsField::SecretAccessKey),
    )]);
    let bin = workspace.root().join("bin");
    let log = workspace.root().join("aws.log");
    fake(
        &bin,
        "aws",
        &format!(
            "echo \"$@\" >> '{}'\nprintf '%s' '{FAKE_CREDENTIALS}'\n",
            log.display()
        ),
    );

    let resolved = resolve(
        &workspace.unit("web"),
        &bin,
        &[SecretRead::new(
            "GH_TOKEN",
            "aws-profile",
            "deploy#AccessKeyId",
        )],
    );

    assert!(
        matches!(&resolved, Resolved::Failed(failure) if failure.problem == SecretProblem::NotGranted),
        "{resolved:?}"
    );
    assert!(runs(&log).is_empty(), "mxv ran aws without a grant");
}

#[test]
fn a_grant_for_the_aws_field_the_table_names_gives_the_unit_that_field() {
    let workspace = Workspace::new(&[(
        Holder::Workspace,
        "GH_TOKEN",
        aws(AwsField::SecretAccessKey),
    )]);
    let bin = workspace.root().join("bin");
    fake(&bin, "aws", &format!("printf '%s' '{FAKE_CREDENTIALS}'\n"));

    let resolved = resolve(
        &workspace.unit("web"),
        &bin,
        &[SecretRead::new(
            "GH_TOKEN",
            "aws-profile",
            "deploy#SecretAccessKey",
        )],
    );

    let Resolved::Ready { values, .. } = resolved else {
        panic!("the unit failed: {resolved:?}");
    };
    assert_eq!(values[0].1.expose(), "fake-secret-0042");
}

/// A starmap file whose GH_TOKEN the host generates, optional so the unit
/// starts without a store.
const GENERATED_SPEC: &str = "[variables.GH_TOKEN]\npurpose = \"A key the host makes.\"\ntype = \"string\"\nunset = \"optional\"\nshow = \"withheld\"\nsource = \"generated\"\n";

/// A starmap file whose GH_TOKEN is a setting, beside an optional secret.
const SETTING_SPEC: &str = "[variables.GH_TOKEN]\npurpose = \"A setting.\"\ntype = \"string\"\nunset = { default = \"plain\" }\nshow = \"shown\"\nsource = \"setting\"\n\n[variables.NPM_TOKEN]\npurpose = \"A token.\"\ntype = \"string\"\nunset = \"optional\"\nshow = \"withheld\"\nsource = \"secret\"\n";

/// Returns the messages of the warnings that resolving the unit `web` of
/// `workspace` gave.
fn warnings(workspace: &Workspace) -> Vec<String> {
    let bin = workspace.root().join("bin");
    match resolve(&workspace.unit("web"), &bin, &[]) {
        Resolved::Ready { notes, .. } => {
            notes.iter().map(|note| note.message().to_owned()).collect()
        }
        Resolved::Failed(failure) => panic!("the unit failed: {failure:?}"),
    }
}

#[test]
fn a_source_table_for_a_generated_variable_is_ignored_with_a_warning() {
    let workspace =
        Workspace::with_spec(GENERATED_SPEC, &[(Holder::Workspace, "GH_TOKEN", github())]);

    let unit = workspace.unit("web");
    assert_eq!(unit.reads(), Vec::<SecretRead>::new());
    let warnings = warnings(&workspace);
    assert!(
        warnings.iter().any(|warning| warning
            == "mxv ignored the source of `[secrets.GH_TOKEN]` because the starmap file of web generates GH_TOKEN"),
        "{warnings:?}"
    );
}

#[test]
fn a_source_table_for_a_variable_the_unit_does_not_keep_secret_is_ignored_with_a_warning() {
    let workspace =
        Workspace::with_spec(SETTING_SPEC, &[(Holder::Workspace, "GH_TOKEN", github())]);

    let warnings = warnings(&workspace);
    assert!(
        warnings.iter().any(|warning| warning
            == "mxv ignored the source of `[secrets.GH_TOKEN]` because the starmap file of web does not declare GH_TOKEN a secret"),
        "{warnings:?}"
    );
}

/// Writes a fake `aws` in `bin` that starts the program `helper` by its
/// bare name, as a profile's `credential_process` does, and then prints
/// [`FAKE_CREDENTIALS`].
fn aws_with_helper(bin: &Path) {
    fake(
        bin,
        "aws",
        &format!("helper\nprintf '%s' '{FAKE_CREDENTIALS}'\n"),
    );
}

/// Writes the helper in `dir`, which appends the directory it runs in to
/// `log`.
fn helper(dir: &Path, log: &Path) {
    fake(dir, "helper", &format!("pwd >> '{}'\n", log.display()));
}

#[test]
fn a_helper_that_aws_starts_by_name_from_a_relative_path_entry_does_not_run() {
    let work = tempfile::tempdir().unwrap();
    let bin = work.path().canonicalize().unwrap().join("bin");
    aws_with_helper(&bin);
    let repository = tempfile::tempdir_in(".").unwrap();
    let log = std::fs::canonicalize(repository.path())
        .unwrap()
        .join("helper.log");
    helper(repository.path(), &log);
    let relative = PathBuf::from(repository.path().file_name().unwrap());
    let path = std::env::join_paths([relative, PathBuf::new(), bin]).unwrap();
    let caller = CallerEnvironment::from_vars([(OsString::from("PATH"), path)]);

    let value = HostReader::new(&caller)
        .read(&aws(AwsField::AccessKeyId), soon())
        .unwrap();

    assert_eq!(value.expose(), "AKIAFAKE0042");
    assert!(
        runs(&log).is_empty(),
        "aws ran a helper from a relative PATH entry"
    );
}

#[test]
fn a_helper_that_aws_starts_by_name_from_an_absolute_path_entry_runs_outside_any_checkout() {
    let work = tempfile::tempdir().unwrap();
    let root = work.path().canonicalize().unwrap();
    aws_with_helper(&root.join("bin"));
    let log = root.join("helper.log");
    helper(&root.join("tools"), &log);
    let path = std::env::join_paths([root.join("tools"), root.join("bin")]).unwrap();
    let caller = CallerEnvironment::from_vars([(OsString::from("PATH"), path)]);

    HostReader::new(&caller)
        .read(&aws(AwsField::AccessKeyId), soon())
        .unwrap();

    assert_eq!(runs(&log), ["/"]);
}

#[test]
fn op_is_never_taken_from_a_relative_path_entry() {
    let repository = tempfile::tempdir_in(".").unwrap();
    fake(repository.path(), "op", "exit 0\n");
    let relative = PathBuf::from(repository.path().file_name().unwrap());
    let caller = CallerEnvironment::from_vars([(
        OsString::from("PATH"),
        std::env::join_paths([relative, PathBuf::new()]).unwrap(),
    )]);

    let program = super::super::op_program(&caller);

    assert!(program.is_absolute(), "{}", program.display());
    assert!(!program.exists(), "{}", program.display());
}

#[test]
fn op_is_taken_from_an_absolute_path_entry() {
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().canonicalize().unwrap().join("bin");
    fake(&bin, "op", "exit 0\n");
    let caller = caller(&bin, &[]);

    assert_eq!(super::super::op_program(&caller), bin.join("op"));
}

/// A starmap file whose only variable, GH_TOKEN, is a setting.
const SETTING_ONLY_SPEC: &str = "[variables.GH_TOKEN]\npurpose = \"A setting.\"\ntype = \"string\"\nunset = { default = \"plain\" }\nshow = \"shown\"\nsource = \"setting\"\n";

#[test]
fn a_source_table_for_a_unit_with_no_secret_at_all_still_warns() {
    let workspace = Workspace::with_spec(
        SETTING_ONLY_SPEC,
        &[(Holder::Workspace, "GH_TOKEN", github())],
    );

    let warnings = warnings(&workspace);
    assert_eq!(
        warnings,
        [
            "mxv ignored the source of `[secrets.GH_TOKEN]` because the starmap file of web does not declare GH_TOKEN a secret"
        ]
    );
}

/// The variables that the real `gh auth token` prints in place of a
/// stored login.
const GH_TOKEN_VARIABLES: [&str; 4] = [
    "GH_TOKEN",
    "GITHUB_TOKEN",
    "GH_ENTERPRISE_TOKEN",
    "GITHUB_ENTERPRISE_TOKEN",
];

/// A fake `gh` that prints the first of [`GH_TOKEN_VARIABLES`] that is
/// set, as the real `gh` does, and otherwise its stored login's token.
const GH_THAT_PREFERS_THE_ENVIRONMENT: &str = "for token in \"$GH_TOKEN\" \"$GITHUB_TOKEN\" \"$GH_ENTERPRISE_TOKEN\" \"$GITHUB_ENTERPRISE_TOKEN\"; do\n  if [ -n \"$token\" ]; then printf '%s\\n' \"$token\"; exit 0; fi\ndone\nprintf '%s\\n' 'gho_faketoken0042'\n";

fn enterprise() -> HostSource {
    HostSource::GithubLogin {
        host: "ghe.acme.example".to_owned(),
    }
}

#[test]
fn a_github_login_read_never_returns_a_token_from_the_environment_mxv_runs_in() {
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("bin");
    fake(&bin, "gh", GH_THAT_PREFERS_THE_ENVIRONMENT);

    for variable in GH_TOKEN_VARIABLES {
        let caller = caller(&bin, &[(variable, "env_token_0042")]);

        let token = HostReader::new(&caller)
            .read(&enterprise(), soon())
            .unwrap();

        assert_eq!(token.expose(), FAKE_TOKEN, "{variable} reached gh");
    }
}

#[test]
fn a_github_login_read_returns_the_stored_login_and_gh_still_receives_its_other_variables() {
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("bin");
    let config = dir.path().join("gh-config");
    std::fs::create_dir_all(&config).unwrap();
    write(config.join("token"), format!("{FAKE_TOKEN}\n"));
    fake(&bin, "gh", "/bin/cat \"$GH_CONFIG_DIR/token\"\n");
    let config_dir = config.display().to_string();
    let caller = caller(&bin, &[("GH_CONFIG_DIR", config_dir.as_str())]);

    let token = HostReader::new(&caller)
        .read(&enterprise(), soon())
        .unwrap();

    assert_eq!(token.expose(), FAKE_TOKEN);
}

#[test]
fn a_read_that_starts_after_the_units_deadline_does_not_run_and_a_later_unit_runs_it() {
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("bin");
    let log = dir.path().join("aws.log");
    fake(&bin, "gh", "/bin/sleep 30\n");
    fake(
        &bin,
        "aws",
        &format!(
            "echo ran >> '{}'\nprintf '%s\\n' '{FAKE_CREDENTIALS}'\n",
            log.display()
        ),
    );
    let caller = caller(&bin, &[]);
    let reader = HostReader::new(&caller);
    let deadline = Instant::now() + Duration::from_millis(500);

    let token = reader.read(&github(), deadline).unwrap_err();
    let key = reader
        .read(&aws(AwsField::AccessKeyId), deadline)
        .unwrap_err();

    assert_eq!(token, SourceFailure::TimedOut);
    assert_eq!(key, SourceFailure::TimedOut);
    assert!(runs(&log).is_empty(), "aws ran after the deadline");

    let later = reader.read(&aws(AwsField::AccessKeyId), soon()).unwrap();

    assert_eq!(later.expose(), "AKIAFAKE0042");
    assert_eq!(runs(&log), ["ran"]);
    assert_eq!(
        reader.read(&github(), soon()).unwrap_err(),
        SourceFailure::TimedOutBefore
    );
}

#[test]
fn a_secret_source_re_parse_failure_names_codes_only() {
    // The group lists GH_TOKEN, so removing GH_TOKEN, whose value the
    // `[secrets.*]` table's source gives, leaves a group that names a
    // variable the file no longer declares.
    let spec = starmap::Spec::parse(
        r#"[variables.GH_TOKEN]
purpose = "The token that the app calls GitHub with."
type = "string"
unset = "optional"
show = "withheld"
source = "secret"
bind = { one-password = "op://acme-vault/harness-client/token" }

[variables.GH_USER]
purpose = "The login that the token belongs to."
type = "string"
unset = "optional"
show = "shown"
source = "setting"

[groups.github]
variables = ["GH_TOKEN", "GH_USER"]
"#,
    )
    .unwrap();
    let declared = [super::super::Declared {
        name: "GH_TOKEN".parse().unwrap(),
        source: SecretSource::Host(github()),
        fallback: super::super::Fallback::Optional,
        chosen_by: "/work/triage/mxv.toml".into(),
    }];

    let failure = super::without("web", spec, &declared).unwrap_err();

    assert_eq!(
        failure.message,
        "the secret sources of mxv.toml cannot replace the binds of the starmap file of `web`: starmap rejected the result (starmap::spec::group_undeclared); check the manifest's secret sources and the starmap binds"
    );
    for part in ["acme-vault", "harness-client", "op://"] {
        assert!(!failure.message.contains(part), "{}", failure.message);
    }
}

/// Returns what the unit `web` receives, by variable, when `aws` prints `first`
/// before a build and runs the shell text `then` after it. A session token is
/// optional. Beside the values it returns the text of each warning. The second
/// read has 1 second.
fn after_a_build(first: &str, then: &str) -> (Vec<(String, String)>, Vec<String>) {
    let profile = |field| HostSource::AwsProfile {
        profile: "deploy".to_owned(),
        field,
    };
    let sources = [
        ("AWS_ACCESS_KEY_ID", AwsField::AccessKeyId),
        ("AWS_SECRET_ACCESS_KEY", AwsField::SecretAccessKey),
        ("AWS_SESSION_TOKEN", AwsField::SessionToken),
    ]
    .map(|(name, field)| (Holder::Workspace, name, profile(field)));
    let spec: String = sources
        .iter()
        .map(|(_, name, _)| {
            let spec = SPEC.replace("GH_TOKEN", name);
            if name.ends_with("TOKEN") {
                spec.replace("\"required\"", "\"optional\"")
            } else {
                spec
            }
        })
        .collect();
    let workspace = Workspace::with_spec(&spec, &sources);
    let unit = workspace.unit("web");
    let bin = tempfile::tempdir().unwrap();
    fake(bin.path(), "aws", &format!("printf '%s' '{first}'\n"));
    let Resolved::Ready { mut values, .. } = resolve(&unit, bin.path(), &unit.reads()) else {
        panic!("the first read gives credentials");
    };
    fake(bin.path(), "aws", then);
    let caller = caller(bin.path(), &[]);

    let deadline = Instant::now() + Duration::from_secs(1);
    let notes = renew(
        &unit,
        &HostReader::new(&caller),
        &unit.reads(),
        &mut values,
        deadline,
    );

    let mut values: Vec<(String, String)> = values
        .into_iter()
        .map(|(name, value)| (name, value.expose().to_owned()))
        .collect();
    values.sort();
    assert!(notes.iter().all(ProcessNote::is_warning), "{notes:?}");
    let notes = notes.iter().map(|note| note.message().to_owned());
    (values, notes.collect())
}

/// The warning about credentials that could not be read again.
const KEPT: &str = "could not read the AWS profile deploy again after the builds, so web starts with the credentials read before the builds, which may have expired; `aws sso login --profile deploy` signs in again";

/// Returns the values of [`FAKE_CREDENTIALS`] by variable.
fn first_credentials() -> Vec<(String, String)> {
    [
        ("AWS_ACCESS_KEY_ID", "AKIAFAKE0042"),
        ("AWS_SECRET_ACCESS_KEY", "fake-secret-0042"),
        ("AWS_SESSION_TOKEN", "fake-session-0042"),
    ]
    .map(|(name, value)| (name.to_owned(), value.to_owned()))
    .into()
}

#[test]
fn an_expired_aws_profile_after_the_build_keeps_the_first_value() {
    for then in [
        "echo 'session of LEAKED has expired' >&2\nexit 255\n",
        "/bin/sleep 5\n",
        "printf 'no json'\n",
        // Long-term credentials cannot stand beside the first session token.
        "printf '%s' '{\"AccessKeyId\": \"AKIAOTHER\", \"SecretAccessKey\": \"other\"}'\n",
    ] {
        assert_eq!(
            after_a_build(FAKE_CREDENTIALS, then),
            (first_credentials(), vec![KEPT.to_owned()]),
            "{then}"
        );
    }
}

#[test]
fn the_credentials_that_an_aws_profile_gives_after_the_build_replace_the_first_ones_together() {
    let later = FAKE_CREDENTIALS.replace("0042", "0043");

    let (values, notes) = after_a_build(FAKE_CREDENTIALS, &format!("printf '%s' '{later}'\n"));

    let expected: Vec<(String, String)> = first_credentials()
        .into_iter()
        .map(|(name, value)| (name, value.replace("0042", "0043")))
        .collect();
    assert_eq!(values, expected);
    assert_eq!(notes, Vec::<String>::new());
}

#[test]
fn a_session_token_that_only_the_later_credentials_have_replaces_nothing() {
    let first = "{\"AccessKeyId\": \"AKIAFAKE0042\", \"SecretAccessKey\": \"fake-secret-0042\"}";

    let (values, notes) = after_a_build(first, &format!("printf '%s' '{FAKE_CREDENTIALS}'\n"));

    assert_eq!(values, first_credentials()[..2]);
    assert_eq!(notes, [KEPT]);
}
