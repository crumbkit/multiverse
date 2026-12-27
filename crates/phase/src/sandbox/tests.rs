//! The sandbox's tests. The unit tests build specs and capability sets from
//! plans. The tests of a real sandbox start this test binary as the
//! launcher: its arguments run only the test
//! [`the_test_binary_runs_the_launcher_when_it_is_started_as_one`], which
//! finds `--sandboxed` among them and runs the launcher as the program that
//! links phase would.

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::num::NonZeroU16;
use std::path::{Path, PathBuf};

use tempfile::TempDir;

use super::{
    AppDirs, Context, LANDLOCK_UNSANDBOXED, Launcher, Platform, SandboxError, SandboxSpec,
    Sandboxing, UNDECLARED, WorkspacePaths, add_toolchain, developer_dir, homebrew_deny,
    homebrew_read, launch, launcher_command, sandboxing, spec, toolchain, usr_without_local_data,
    verify,
};
use crate::plan::{AppPlan, Permissions, ProcessPlan, RunnerKind};
use crate::record::testing::{app, workspace};
use crate::source::Source;

mod own_server;

/// The full name of the test that runs the launcher.
const ENTRY: &str = "sandbox::tests::the_test_binary_runs_the_launcher_when_it_is_started_as_one";

#[test]
fn the_test_binary_runs_the_launcher_when_it_is_started_as_one() {
    let args: Vec<OsString> = std::env::args_os().collect();
    let Some(at) = args.iter().position(|arg| arg == "--sandboxed") else {
        return;
    };
    // `launch` returns only when it fails, and then the process must end
    // with its status, which only an exit can give a test.
    if let Some(code) = launch(args.get(at..).unwrap()) {
        let code = if code == std::process::ExitCode::from(super::SANDBOX_REFUSED) {
            i32::from(super::SANDBOX_REFUSED)
        } else {
            1
        };
        #[expect(
            clippy::disallowed_methods,
            reason = "the test binary runs as the launcher, which must end with the launcher's status"
        )]
        std::process::exit(code);
    }
}

/// A workspace on disk for one test: a checkout, phase's state directory and
/// a home directory with `~/.ssh` and Cargo's directories. It lies in the
/// build's target directory, because macOS's per-user temporary directory,
/// where `tempfile` puts directories by default, is protected, and the
/// directory of this test binary, which runs as the launcher, may only be
/// read.
struct Fixture {
    /// The directory that holds everything, removed when the test ends.
    root: TempDir,
    /// The paths that the sandboxed apps of the plan may write, which a test
    /// with more than one app sets.
    writes: BTreeSet<PathBuf>,
}

impl Fixture {
    fn new() -> Self {
        let target = std::env::current_exe()
            .unwrap()
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("sandbox-fixtures");
        std::fs::create_dir_all(&target).unwrap();
        let root = tempfile::Builder::new()
            .prefix("sandbox-")
            .tempdir_in(target)
            .unwrap();
        let fixture = Self {
            root,
            writes: BTreeSet::new(),
        };
        for dir in [
            fixture.checkout(),
            fixture.state(),
            fixture.home().join(".ssh"),
            fixture.home().join(".cargo/bin"),
            fixture.home().join(".cargo/registry"),
            fixture.home().join(".rustup"),
        ] {
            std::fs::create_dir_all(dir).unwrap();
        }
        #[expect(
            clippy::disallowed_methods,
            reason = "the test writes the files that the sandbox reads or refuses"
        )]
        {
            std::fs::write(fixture.checkout().join("README"), "readable").unwrap();
            std::fs::write(fixture.home().join(".cargo/credentials.toml"), "test").unwrap();
            std::fs::write(fixture.workspace_dir().join("mxv.toml"), "").unwrap();
        }
        fixture
    }

    /// The resolved directory that holds everything.
    fn root_dir(&self) -> PathBuf {
        self.root.path().canonicalize().unwrap()
    }

    /// The workspace directory, which holds the checkout and the manifest.
    fn workspace_dir(&self) -> PathBuf {
        self.root.path().canonicalize().unwrap().join("ws")
    }

    fn checkout(&self) -> PathBuf {
        self.workspace_dir().join("api")
    }

    fn state(&self) -> PathBuf {
        self.root.path().canonicalize().unwrap().join("state")
    }

    fn home(&self) -> PathBuf {
        self.root.path().canonicalize().unwrap().join("home")
    }

    fn outside(&self) -> PathBuf {
        self.root.path().canonicalize().unwrap().join("outside")
    }

    /// Returns the host app `api` of the checkout, with one process that
    /// runs `run` and the port `http` on `port`, which it may listen on.
    fn app(&self, run: Vec<String>, port: u16) -> AppPlan {
        let mut api = AppPlan::new(
            app("api"),
            RunnerKind::Host,
            Source::checkout(self.checkout(), None),
        );
        api.ports
            .insert("http".parse().unwrap(), NonZeroU16::new(port).unwrap());
        let mut permissions = Permissions::default();
        permissions.listen.insert("http".parse().unwrap());
        api.permissions = Some(permissions);
        api.processes
            .push(ProcessPlan::new("server".parse().unwrap(), run));
        api
    }

    /// Returns the workspace's own directory and its protected manifest,
    /// as mxv gives them.
    fn workspace_paths(&self) -> WorkspacePaths {
        WorkspacePaths {
            dir: Some(self.workspace_dir()),
            protected: vec![self.workspace_dir().join("mxv.toml")],
        }
    }

    /// Returns the spec of the first process of `api`, with `PATH` set to
    /// `path` and `connect` as the ports of its dependencies.
    fn spec_of(
        &self,
        api: &AppPlan,
        path: &str,
        connect: BTreeSet<u16>,
    ) -> Result<SandboxSpec, SandboxError> {
        self.spec_with(api, path, connect, test_launcher(), &[])
    }

    /// Returns the spec of the first process of `api` as [`Fixture::spec_of`]
    /// does, with `launcher` as the launcher and `protected` as the host
    /// program's protected paths.
    fn spec_with(
        &self,
        api: &AppPlan,
        path: &str,
        connect: BTreeSet<u16>,
        launcher: Launcher,
        protected: &[PathBuf],
    ) -> Result<SandboxSpec, SandboxError> {
        self.with_context(
            &self.state(),
            path,
            connect,
            launcher,
            protected,
            |context| {
                spec(
                    api,
                    &api.processes[0],
                    api.permissions.as_ref().unwrap(),
                    context,
                )
            },
        )
    }

    /// Returns the app's own directories and the spec of the first process
    /// of `api`, before phase creates those directories, with `state` as
    /// phase's state directory.
    fn unmade(&self, api: &AppPlan, state: &Path) -> Result<(AppDirs, SandboxSpec), SandboxError> {
        self.with_context(
            state,
            "/usr/bin",
            BTreeSet::new(),
            test_launcher(),
            &[],
            |context| {
                super::unmade(
                    api,
                    &api.processes[0],
                    api.permissions.as_ref().unwrap(),
                    context,
                )
            },
        )
    }

    /// Returns what `build` returns for the fixture's context with `state`
    /// as phase's state directory.
    fn with_context<T>(
        &self,
        state: &Path,
        path: &str,
        connect: BTreeSet<u16>,
        launcher: Launcher,
        protected: &[PathBuf],
        build: impl FnOnce(&Context<'_>) -> T,
    ) -> T {
        let home = self.home();
        let id = workspace();
        let paths = self.workspace_paths();
        let context = Context {
            state_dir: state,
            workspace: &id,
            workspace_paths: &paths,
            path: Some(path),
            home: Some(&home),
            protected,
            writes: &self.writes,
            connect,
            launcher,
        };
        build(&context)
    }
}

/// Returns the launcher that runs this test binary as the launcher.
fn test_launcher() -> Launcher {
    Launcher {
        program: std::env::current_exe().unwrap(),
        words: vec![
            "--exact".into(),
            "--nocapture".into(),
            "--".into(),
            ENTRY.into(),
        ],
    }
}

/// Grants `spec` read of `program` as phase does for the only app of a plan.
fn grant_program(spec: &mut SandboxSpec, program: &str, dir: &Path) -> Result<(), SandboxError> {
    super::grant_program(spec, program, dir, &BTreeSet::new())
}

/// Returns the judge of `PATH` for an app that may write nothing and has no
/// protected path.
fn unlimited(writes: &BTreeSet<PathBuf>) -> super::path_entry::PathJudge<'_> {
    super::path_entry::PathJudge {
        writes,
        checkout: Path::new("/nowhere"),
        protected: &[],
    }
}

fn sh(script: &str) -> Vec<String> {
    vec!["/bin/sh".into(), "-c".into(), script.into()]
}

#[test]
fn a_launch_digest_ignores_the_order_of_a_specs_lists() {
    let fixture = Fixture::new();
    let api = fixture.app(sh("true"), 41_000);
    let built = fixture
        .spec_of(&api, "/usr/bin:/bin", BTreeSet::new())
        .unwrap();
    let mut reordered = built.clone();
    reordered.path_dirs.reverse();
    reordered.protected.reverse();
    assert!(built.protected.len() > 1, "{built:?}");

    assert_eq!(built.launch_digest(), reordered.launch_digest());
}

#[test]
fn a_launch_digest_changes_with_a_metadata_path_and_with_a_connect_port() {
    let fixture = Fixture::new();
    let api = fixture.app(sh("true"), 41_000);
    let built = fixture
        .spec_of(&api, "/usr/bin:/bin", BTreeSet::new())
        .unwrap();
    let mut metadata = built.clone();
    metadata.metadata.insert(PathBuf::from("/private/etc/link"));
    let mut connect = built.clone();
    connect.connect.insert(5432);

    assert_ne!(built.launch_digest(), metadata.launch_digest());
    assert_ne!(built.launch_digest(), connect.launch_digest());
}

#[test]
fn an_app_without_permissions_runs_unsandboxed_and_says_why() {
    let fixture = Fixture::new();
    let mut api = fixture.app(sh("true"), 41_000);
    api.permissions = None;

    assert_eq!(
        sandboxing(&api, &Platform::Available(Sandboxing::seatbelt())),
        Some(Sandboxing::Unsandboxed {
            reason: UNDECLARED.to_owned()
        })
    );
}

#[cfg(not(feature = "sandbox"))]
#[test]
fn a_build_without_the_sandbox_feature_runs_an_app_with_permissions_unsandboxed_and_says_why() {
    let fixture = Fixture::new();
    let api = fixture.app(sh("true"), 41_000);

    assert_eq!(
        sandboxing(&api, &super::platform()),
        Some(Sandboxing::Unsandboxed {
            reason: super::UNBUILT.to_owned()
        })
    );
}

#[test]
fn an_app_with_permissions_runs_unsandboxed_on_a_platform_without_a_sandbox_and_says_why() {
    let fixture = Fixture::new();
    let api = fixture.app(sh("true"), 41_000);
    let platform = Platform::Unavailable("the kernel offers no Landlock".to_owned());

    assert_eq!(
        sandboxing(&api, &platform),
        Some(Sandboxing::Unsandboxed {
            reason: "the kernel offers no Landlock".to_owned()
        })
    );
    assert_eq!(
        sandboxing(&api, &Platform::Available(Sandboxing::landlock())),
        Some(Sandboxing::landlock())
    );
}

#[test]
fn linux_reports_a_process_under_landlock_as_unsandboxed_and_says_why() {
    let landlock = Sandboxing::landlock();

    assert_eq!(
        landlock.to_string(),
        format!("unsandboxed ({LANDLOCK_UNSANDBOXED})")
    );
    assert!(LANDLOCK_UNSANDBOXED.contains("Unix sockets"));
    assert!(LANDLOCK_UNSANDBOXED.contains("Docker or D-Bus"));
    assert_eq!(
        serde_json::to_value(&landlock).unwrap(),
        serde_json::json!({ "kind": "unsandboxed", "reason": LANDLOCK_UNSANDBOXED })
    );
    assert_eq!(
        Sandboxing::seatbelt().to_string(),
        "seatbelt (partial: the sandbox cannot limit its listening ports to the loopback interface)"
    );
}

#[test]
fn a_container_app_has_no_sandbox_of_phase() {
    let db = AppPlan::new(
        app("db"),
        RunnerKind::Container,
        Source::Image {
            image: "postgres:17".parse().unwrap(),
        },
    );

    assert_eq!(
        sandboxing(&db, &Platform::Available(Sandboxing::seatbelt())),
        None
    );
}

#[test]
fn unsandboxed_status_says_why_in_json() {
    let row = Sandboxing::Unsandboxed {
        reason: UNDECLARED.to_owned(),
    };

    assert_eq!(
        serde_json::to_value(&row).unwrap(),
        serde_json::json!({ "kind": "unsandboxed", "reason": UNDECLARED })
    );
}

#[test]
fn a_spec_reads_the_checkout_and_writes_only_the_apps_own_directories() {
    let fixture = Fixture::new();
    let api = fixture.app(sh("true"), 41_000);

    let spec = fixture
        .spec_of(&api, "/usr/bin:/bin", BTreeSet::new())
        .unwrap();

    let dirs = AppDirs::of(&fixture.state(), &workspace(), &app("api"));
    assert!(spec.read.contains(&fixture.checkout()));
    assert_eq!(
        spec.write,
        BTreeSet::from([dirs.state.clone(), dirs.tmp.clone()])
    );
    assert_eq!(spec.tmp, dirs.tmp);
    assert!(dirs.state.is_dir() && dirs.tmp.is_dir());
    assert!(!spec.read.contains(&fixture.workspace_dir()));
    assert!(spec.deny.contains(&fixture.home().join(".ssh")));
}

#[test]
fn a_spec_reads_no_terminal_device_and_none_of_dev_but_the_nodes_toolchains_use() {
    let fixture = Fixture::new();
    let api = fixture.app(sh("true"), 41_000);

    let spec = fixture
        .spec_of(&api, "/usr/bin:/bin", BTreeSet::new())
        .unwrap();

    let dev: Vec<&PathBuf> = spec
        .read
        .iter()
        .filter(|path| path.starts_with("/dev"))
        .collect();
    assert!(!dev.is_empty());
    for path in dev {
        assert!(
            [
                "/dev/null",
                "/dev/zero",
                "/dev/random",
                "/dev/urandom",
                "/dev/fd",
                "/dev/dtracehelper"
            ]
            .iter()
            .any(|node| path == Path::new(node)),
            "{}",
            path.display()
        );
    }
}

#[cfg(target_os = "macos")]
#[test]
fn the_profile_denies_every_terminal_device_but_the_processs_own() {
    use crate::sandbox::seatbelt::{TERMINAL_DEVICES, rules};

    let fixture = Fixture::new();
    let api = fixture.app(sh("true"), 41_000);
    let spec = fixture
        .spec_of(&api, "/usr/bin:/bin", BTreeSet::new())
        .unwrap();
    let pattern = regex::Regex::new(TERMINAL_DEVICES).unwrap();

    assert!(rules(&spec).contains(&format!(
        "(deny file-read* file-write* file-ioctl (regex #\"{TERMINAL_DEVICES}\"))"
    )));
    for device in ["/dev/ttys004", "/dev/ttys1000", "/dev/ptyp0", "/dev/ttyp0"] {
        assert!(pattern.is_match(device), "{device}");
    }
    for device in [
        "/dev/tty",
        "/dev/ptmx",
        "/dev/null",
        "/dev/ttys",
        "/dev/ttys004x",
    ] {
        assert!(!pattern.is_match(device), "{device}");
    }
}

#[test]
fn a_spec_writes_the_state_directory_and_paths_inside_the_checkout_that_the_permissions_name() {
    let fixture = Fixture::new();
    let mut api = fixture.app(sh("true"), 41_000);
    api.permissions.as_mut().unwrap().write = ["$STATE".to_owned(), "target".to_owned()].into();

    let spec = fixture
        .spec_of(&api, "/usr/bin:/bin", BTreeSet::new())
        .unwrap();

    assert!(spec.write.contains(&fixture.checkout().join("target")));
    assert_eq!(spec.write.len(), 3);
}

#[test]
fn a_spec_listens_on_the_apps_ports_and_connects_only_to_its_dependencies_ports() {
    let fixture = Fixture::new();
    let api = fixture.app(sh("true"), 41_000);

    let spec = fixture
        .spec_of(&api, "/usr/bin:/bin", BTreeSet::from([41_005]))
        .unwrap();

    assert_eq!(spec.listen, BTreeSet::from([41_000]));
    assert_eq!(spec.connect, BTreeSet::from([41_005]));
}

#[test]
fn a_spec_reads_cargos_programs_and_crates_but_never_its_credentials() {
    let fixture = Fixture::new();
    let api = fixture.app(sh("true"), 41_000);
    let path = format!("{}:/usr/bin", fixture.home().join(".cargo/bin").display());

    let spec = fixture.spec_of(&api, &path, BTreeSet::new()).unwrap();

    let cargo = fixture.home().join(".cargo");
    assert!(spec.read.contains(&cargo.join("bin")));
    assert!(spec.read.contains(&cargo.join("registry")));
    assert!(spec.read.contains(&fixture.home().join(".rustup")));
    assert!(!spec.read.iter().any(|path| cargo.starts_with(path)));
}

#[test]
fn a_spec_ignores_a_path_entry_that_would_reach_a_protected_path() {
    let fixture = Fixture::new();
    let api = fixture.app(sh("true"), 41_000);
    let path = format!("{}:/usr/bin", fixture.home().display());

    let spec = fixture.spec_of(&api, &path, BTreeSet::new()).unwrap();

    assert!(!spec.read.contains(&fixture.home()));
}

#[test]
fn a_spec_refuses_a_write_that_reaches_the_ssh_directory() {
    let fixture = Fixture::new();
    let mut api = fixture.app(sh("true"), 41_000);
    api.permissions.as_mut().unwrap().write = [fixture.home().display().to_string()].into();

    assert_eq!(
        fixture.spec_of(&api, "/usr/bin", BTreeSet::new()),
        Err(SandboxError::Protected {
            allowed: fixture.home(),
            protected: fixture.home().join(".ssh"),
        })
    );
}

#[test]
fn a_spec_refuses_a_write_of_the_workspace_outside_the_checkout() {
    let fixture = Fixture::new();
    let mut api = fixture.app(sh("true"), 41_000);
    api.permissions.as_mut().unwrap().write =
        [fixture.workspace_dir().display().to_string()].into();

    assert!(matches!(
        fixture.spec_of(&api, "/usr/bin", BTreeSet::new()),
        Err(SandboxError::Protected { protected, .. }) if protected.starts_with(fixture.workspace_dir())
    ));
}

#[test]
fn a_spec_refuses_a_write_of_phases_state_directory() {
    let fixture = Fixture::new();
    let mut api = fixture.app(sh("true"), 41_000);
    api.permissions.as_mut().unwrap().write =
        [fixture.state().join("runs").display().to_string()].into();

    assert!(matches!(
        fixture.spec_of(&api, "/usr/bin", BTreeSet::new()),
        Err(SandboxError::Protected { protected, .. }) if protected == fixture.state()
    ));
}

#[test]
fn a_spec_refuses_an_app_that_runs_from_a_release() {
    let fixture = Fixture::new();
    let mut api = fixture.app(sh("true"), 41_000);
    api.source = Source::release(
        "v1.0.0".parse().unwrap(),
        crate::source::ReleaseSpec::new(
            "crumbkit/example-api".parse().unwrap(),
            "api-{target}.tar.gz".parse().unwrap(),
            PathBuf::from("api"),
            crate::source::Verification::Sha256,
        ),
    );

    assert_eq!(
        fixture.spec_of(&api, "/usr/bin", BTreeSet::new()),
        Err(SandboxError::Release)
    );
}

#[cfg(target_os = "macos")]
#[test]
fn a_spec_refuses_app_directories_inside_the_per_user_temporary_directory() {
    let fixture = Fixture::new();
    let api = fixture.app(sh("true"), 41_000);
    let state = tempfile::tempdir().unwrap();
    let state = state.path().canonicalize().unwrap();
    let home = fixture.home();
    let id = workspace();
    let paths = fixture.workspace_paths();
    let context = Context {
        state_dir: &state,
        workspace: &id,
        workspace_paths: &paths,
        path: Some("/usr/bin"),
        home: Some(&home),
        writes: &BTreeSet::new(),
        protected: &[],
        connect: BTreeSet::new(),
        launcher: test_launcher(),
    };

    assert!(matches!(
        spec(&api, &api.processes[0], api.permissions.as_ref().unwrap(), &context),
        Err(SandboxError::Protected { protected, .. }) if protected == std::path::Path::new("/private/var/folders")
    ));
}

#[test]
fn the_launcher_runs_only_when_its_flag_comes_first() {
    assert_eq!(launch(&["--workspace".into(), "x".into()]), None);
    assert_eq!(launch(&[]), None);
}

#[test]
fn a_launcher_that_cannot_read_its_sandbox_refuses_to_start_the_app() {
    let code = launch(&[
        "--sandboxed".into(),
        "{}".into(),
        "--".into(),
        "/bin/true".into(),
    ]);

    assert_eq!(
        code,
        Some(std::process::ExitCode::from(super::SANDBOX_REFUSED))
    );
}

#[cfg(not(feature = "sandbox"))]
#[test]
fn a_launcher_built_without_the_sandbox_feature_refuses_a_valid_sandbox() {
    let fixture = Fixture::new();
    let api = fixture.app(sh("true"), 41_000);
    let spec = fixture.spec_of(&api, "/usr/bin", BTreeSet::new()).unwrap();

    let code = launch(&[
        "--sandboxed".into(),
        serde_json::to_string(&spec).unwrap().into(),
        "--".into(),
        "/bin/true".into(),
    ]);

    assert_eq!(
        code,
        Some(std::process::ExitCode::from(super::SANDBOX_REFUSED))
    );
}

#[test]
fn the_launcher_command_passes_the_sandbox_and_then_the_apps_command() {
    let fixture = Fixture::new();
    let api = fixture.app(sh("true"), 41_000);
    let spec = fixture.spec_of(&api, "/usr/bin", BTreeSet::new()).unwrap();

    let command = launcher_command(&spec, &sh("true")).unwrap();

    let args: Vec<&std::ffi::OsStr> = command.get_args().collect();
    assert_eq!(command.get_program(), spec.launcher.program.as_os_str());
    assert_eq!(args[4], "--sandboxed");
    let read: SandboxSpec = serde_json::from_str(args[5].to_str().unwrap()).unwrap();
    assert_eq!(read, spec);
    assert_eq!(&args[6..], ["--", "/bin/sh", "-c", "true"]);
}

/// Returns the spec of `api` with `write` as its write entries.
fn writing(fixture: &Fixture, write: &[String], path: &str) -> Result<SandboxSpec, SandboxError> {
    let mut api = fixture.app(sh("true"), 41_000);
    api.permissions.as_mut().unwrap().write = write.iter().cloned().collect();
    fixture.spec_of(&api, path, BTreeSet::new())
}

#[test]
fn a_spec_refuses_a_write_that_covers_the_checkouts_git_directory() {
    let fixture = Fixture::new();

    assert_eq!(
        writing(
            &fixture,
            &[fixture.checkout().display().to_string()],
            "/usr/bin"
        ),
        Err(SandboxError::ReadOnly {
            allowed: fixture.checkout(),
            read_only: fixture.checkout().join(".git"),
        })
    );
}

#[test]
fn a_spec_refuses_a_write_of_the_launcher_programs_directory() {
    let fixture = Fixture::new();
    let launcher = std::env::current_exe().unwrap().canonicalize().unwrap();
    let dir = launcher.parent().unwrap().to_path_buf();

    assert!(matches!(
        writing(&fixture, &[dir.display().to_string()], "/usr/bin"),
        Err(SandboxError::ReadOnly { read_only, .. }) if read_only == dir || read_only == launcher
    ));
}

#[test]
fn a_spec_refuses_a_write_of_a_path_directory_or_a_toolchain_directory() {
    let fixture = Fixture::new();
    let bin = fixture.outside().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let registry = fixture.home().join(".cargo/registry");
    let path = format!(
        "{}:{}:/usr/bin",
        bin.display(),
        fixture.home().join(".cargo/bin").display()
    );

    for dir in [&bin, &registry] {
        assert_eq!(
            writing(&fixture, &[dir.display().to_string()], &path),
            Err(SandboxError::ReadOnly {
                allowed: dir.clone(),
                read_only: dir.clone(),
            }),
            "{}",
            dir.display()
        );
    }
}

#[test]
fn a_spec_refuses_a_write_of_a_credential_directory_in_the_home_directory() {
    let fixture = Fixture::new();

    for name in [
        ".aws",
        ".config/gh",
        ".docker",
        ".gnupg",
        ".claude",
        ".codex",
    ] {
        let dir = fixture.home().join(name);
        assert_eq!(
            writing(&fixture, &[dir.display().to_string()], "/usr/bin"),
            Err(SandboxError::Protected {
                allowed: dir.clone(),
                protected: dir.clone(),
            }),
            "{name}"
        );
    }
}

#[test]
fn a_spec_denies_the_home_directorys_credentials_and_startup_files() {
    let fixture = Fixture::new();
    let api = fixture.app(sh("true"), 41_000);

    let spec = fixture.spec_of(&api, "/usr/bin", BTreeSet::new()).unwrap();

    for name in [
        ".ssh",
        ".aws",
        ".netrc",
        ".git-credentials",
        ".cargo/credentials.toml",
        ".config/mise",
        ".zshrc",
        ".bashrc",
        ".profile",
        ".gitconfig",
        ".config/git",
        ".cargo/config.toml",
        ".npmrc",
        ".pypirc",
        ".kube",
        ".config/gcloud",
        ".azure",
    ] {
        assert!(spec.deny.contains(&fixture.home().join(name)), "{name}");
    }
}

#[test]
fn a_spec_refuses_an_app_whose_checkout_is_the_workspaces_own_directory() {
    let fixture = Fixture::new();
    let mut api = fixture.app(sh("true"), 41_000);
    api.source = Source::checkout(fixture.workspace_dir(), None);

    assert_eq!(
        fixture.spec_of(&api, "/usr/bin", BTreeSet::new()),
        Err(SandboxError::WorkspaceRoot(fixture.workspace_dir()))
    );
}

#[test]
fn a_spec_denies_the_workspace_manifest_that_the_host_program_protects() {
    let fixture = Fixture::new();
    let api = fixture.app(sh("true"), 41_000);

    let spec = fixture.spec_of(&api, "/usr/bin", BTreeSet::new()).unwrap();

    assert!(
        spec.deny
            .contains(&fixture.workspace_dir().join("mxv.toml"))
    );
    assert!(spec.deny.contains(&fixture.workspace_dir()));
}

#[test]
fn a_spec_sets_the_temporary_directory_readable_only_by_the_user_when_it_exists_already() {
    use std::os::unix::fs::PermissionsExt as _;
    let fixture = Fixture::new();
    let api = fixture.app(sh("true"), 41_000);
    let dirs = AppDirs::of(&fixture.state(), &workspace(), &app("api"));
    std::fs::create_dir_all(&dirs.tmp).unwrap();
    std::fs::set_permissions(&dirs.tmp, std::fs::Permissions::from_mode(0o755)).unwrap();

    fixture.spec_of(&api, "/usr/bin", BTreeSet::new()).unwrap();

    let mode = std::fs::metadata(&dirs.tmp).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o700);
}

#[test]
fn the_launchers_check_creates_a_write_directory_that_does_not_exist_yet() {
    let fixture = Fixture::new();
    let spec = writing(&fixture, &["target".to_owned()], "/usr/bin").unwrap();

    verify(&spec).unwrap();

    assert!(fixture.checkout().join("target").is_dir());
}

#[test]
fn the_launchers_check_refuses_a_write_directory_that_a_symbolic_link_moved_elsewhere() {
    let fixture = Fixture::new();
    let spec = writing(&fixture, &["target".to_owned()], "/usr/bin").unwrap();
    std::fs::create_dir_all(fixture.home().join(".ssh")).unwrap();
    std::os::unix::fs::symlink(
        fixture.home().join(".ssh"),
        fixture.checkout().join("target"),
    )
    .unwrap();

    assert!(
        matches!(
            verify(&spec),
            Err(SandboxError::Unusable { path, .. }) if path == fixture.checkout().join("target")
        ),
        "{:?}",
        verify(&spec)
    );
}

#[test]
fn the_launchers_check_refuses_a_spec_whose_write_reaches_a_protected_path() {
    let fixture = Fixture::new();
    let mut spec = writing(&fixture, &[], "/usr/bin").unwrap();
    spec.write.insert(fixture.home());

    assert_eq!(
        verify(&spec),
        Err(SandboxError::Protected {
            allowed: fixture.home(),
            protected: fixture.home().join(".ssh"),
        })
    );
}

#[test]
fn a_homebrew_path_entry_lets_the_app_read_its_programs_but_never_its_data_or_configuration() {
    let dirs = toolchain(std::path::Path::new("/opt/homebrew/bin"), None);

    assert!(dirs.contains(&PathBuf::from("/opt/homebrew/Cellar")));
    assert!(dirs.contains(&PathBuf::from("/opt/homebrew/bin")));
    assert!(
        !dirs
            .iter()
            .any(|dir| dir.ends_with("var") || dir.ends_with("etc"))
    );
    assert!(!dirs.contains(&PathBuf::from("/opt/homebrew")));
}

/// Makes a Homebrew prefix in `root` whose `etc` holds OpenSSL's
/// directories, each with its configuration, certificates, a private key
/// and a `cert.pem` link to the CA bundle in `etc/ca-certificates`, as
/// Homebrew lays them out, its system git configuration, and another
/// configuration directory, and returns it.
fn homebrew_prefix_in(root: &std::path::Path) -> PathBuf {
    let prefix = root.join("homebrew");
    for dir in ["etc/openssl@3", "etc/openssl"] {
        let dir = prefix.join(dir);
        std::fs::create_dir_all(dir.join("certs")).unwrap();
        std::fs::create_dir_all(dir.join("private")).unwrap();
        #[expect(
            clippy::disallowed_methods,
            reason = "the test writes the OpenSSL files that the sandbox may or may not read"
        )]
        {
            std::fs::write(dir.join("openssl.cnf"), "# config\n").unwrap();
            std::fs::write(dir.join("private/key.pem"), "# key\n").unwrap();
        }
    }
    std::fs::create_dir_all(prefix.join("etc/ca-certificates")).unwrap();
    #[expect(
        clippy::disallowed_methods,
        reason = "the test writes the CA bundle that the OpenSSL directories link to"
    )]
    std::fs::write(prefix.join("etc/ca-certificates/cert.pem"), "# bundle\n").unwrap();
    for dir in ["etc/openssl@3", "etc/openssl"] {
        std::os::unix::fs::symlink(
            prefix.join("etc/ca-certificates/cert.pem"),
            prefix.join(dir).join("cert.pem"),
        )
        .unwrap();
    }
    std::fs::create_dir_all(prefix.join("etc/other")).unwrap();
    std::fs::create_dir_all(prefix.join("etc/opensslish")).unwrap();
    #[expect(
        clippy::disallowed_methods,
        reason = "the test writes the system git configuration of the prefix"
    )]
    std::fs::write(prefix.join("etc/gitconfig"), "[core]\n").unwrap();
    prefix
}

#[test]
fn a_homebrew_prefix_lets_the_app_read_its_openssl_configuration_but_no_other_configuration() {
    let root = tempfile::tempdir().unwrap();
    let prefix = homebrew_prefix_in(root.path());

    let read = homebrew_read(&prefix);

    assert!(read.contains(&prefix.join("bin")));
    assert!(read.contains(&prefix.join("etc/gitconfig")));
    for dir in ["etc/openssl@3", "etc/openssl"] {
        for name in ["openssl.cnf", "cert.pem", "certs"] {
            assert!(read.contains(&prefix.join(dir).join(name)), "{dir}/{name}");
        }
        assert!(!read.contains(&prefix.join(dir)), "{dir}");
    }
    assert!(
        !read
            .iter()
            .any(|path| path.starts_with(prefix.join("etc/other"))
                || path.starts_with(prefix.join("etc/opensslish")))
    );
    assert!(!read.contains(&prefix.join("etc")));
}

#[test]
fn a_spec_records_each_toolchain_path_that_is_a_link_so_the_app_can_follow_it() {
    let fixture = Fixture::new();
    let api = fixture.app(sh("true"), 41_000);
    let prefix = homebrew_prefix_in(&fixture.outside());
    let mut spec = fixture.spec_of(&api, "/usr/bin", BTreeSet::new()).unwrap();

    add_toolchain(
        &mut spec.read,
        &mut spec.read_only,
        &mut spec.metadata,
        &homebrew_read(&prefix),
        &unlimited(&BTreeSet::new()),
    );

    let link = prefix.join("etc/openssl@3/cert.pem");
    assert!(spec.metadata.contains(&link), "{:?}", spec.metadata);
    assert!(
        spec.read
            .contains(&prefix.join("etc/ca-certificates/cert.pem"))
    );
    assert!(!spec.read.contains(&link));
    assert!(
        spec.read
            .contains(&prefix.join("etc/openssl@3/openssl.cnf"))
    );
    assert!(
        !spec
            .metadata
            .contains(&prefix.join("etc/openssl@3/openssl.cnf"))
    );
}

#[test]
fn a_spec_lets_the_app_stat_only_the_git_configuration_in_the_home_directory() {
    let fixture = Fixture::new();
    let api = fixture.app(sh("true"), 41_000);

    let spec = fixture.spec_of(&api, "/usr/bin", BTreeSet::new()).unwrap();

    for name in [".gitconfig", ".config/git", ".config/git/config"] {
        assert!(spec.metadata.contains(&fixture.home().join(name)), "{name}");
    }
    assert!(
        !spec
            .metadata
            .contains(&fixture.home().join(".cargo/config.toml"))
    );
    assert!(!spec.read.contains(&fixture.home().join(".gitconfig")));
}

#[test]
fn no_grant_of_a_homebrew_prefix_lets_the_app_read_an_openssl_private_directory() {
    let root = tempfile::tempdir().unwrap();
    let prefix = homebrew_prefix_in(root.path());

    let read = homebrew_read(&prefix);
    let deny = homebrew_deny(&prefix);

    for dir in ["etc/openssl@3", "etc/openssl"] {
        let private = prefix.join(dir).join("private");
        assert!(
            !read
                .iter()
                .any(|path| path.starts_with(&private) || private.starts_with(path)),
            "{dir}"
        );
        assert_eq!(
            deny.contains(&private),
            cfg!(target_os = "macos"),
            "{dir}: {deny:?}"
        );
    }
}

#[cfg(target_os = "macos")]
#[test]
fn a_spec_reads_only_the_toolchain_directories_of_library_and_denies_the_keychains() {
    let fixture = Fixture::new();
    let api = fixture.app(sh("true"), 41_000);

    let spec = fixture.spec_of(&api, "/usr/bin", BTreeSet::new()).unwrap();

    assert!(!spec.read.contains(&PathBuf::from("/Library")));
    assert!(spec.deny.contains(&PathBuf::from("/Library/Keychains")));
    assert!(spec.deny.contains(&PathBuf::from("/usr/local/var")));
    assert!(
        spec.deny
            .contains(&fixture.home().join("Library/Keychains"))
    );
    assert!(
        spec.deny
            .contains(&fixture.home().join("Library/LaunchAgents"))
    );
}

#[test]
fn a_spec_lets_an_app_use_its_own_directories_inside_a_directory_that_the_host_program_protects() {
    let fixture = Fixture::new();
    let api = fixture.app(sh("true"), 41_000);
    // mxv protects its state directory, which holds phase's state. The
    // fixture's parent directory also holds the checkout, so the test
    // protects phase's state directory itself.
    let host_state = fixture.state();

    let spec = fixture
        .spec_with(
            &api,
            "/usr/bin",
            BTreeSet::new(),
            test_launcher(),
            std::slice::from_ref(&host_state),
        )
        .unwrap();

    let dirs = AppDirs::of(&fixture.state(), &workspace(), &app("api"));
    assert!(spec.write.contains(&dirs.state));
    assert!(spec.deny.contains(&host_state));
}

#[test]
fn a_spec_keeps_the_directory_that_holds_an_apps_own_directories_protected() {
    let fixture = Fixture::new();
    let api = fixture.app(sh("true"), 41_000);
    let host_state = fixture.state();

    let spec = fixture
        .spec_with(
            &api,
            "/usr/bin",
            BTreeSet::new(),
            test_launcher(),
            std::slice::from_ref(&host_state),
        )
        .unwrap();

    let dirs = AppDirs::of(&fixture.state(), &workspace(), &app("api"));
    let reached =
        |path: &std::path::Path| spec.protected.iter().any(|found| found.reached_by(path));
    assert!(reached(&dirs.base));
    assert!(reached(&dirs.base.join("other")));
    assert!(!reached(&dirs.state));
    assert!(!reached(&dirs.tmp));
}

#[test]
fn a_spec_refuses_a_write_that_a_symbolic_link_in_the_checkout_leads_outside_it() {
    let fixture = Fixture::new();
    std::fs::create_dir_all(fixture.outside()).unwrap();
    std::os::unix::fs::symlink(fixture.outside(), fixture.checkout().join("target")).unwrap();

    assert_eq!(
        writing(&fixture, &["target".to_owned()], "/usr/bin"),
        Err(SandboxError::OutsideCheckout {
            path: fixture.outside(),
            checkout: fixture.checkout(),
        })
    );
}

/// Returns what refuses the write entry `entry`, which a symbolic link leads
/// to `now`.
fn linked(entry: &str, now: PathBuf) -> Result<SandboxSpec, SandboxError> {
    Err(SandboxError::Linked {
        entry: entry.to_owned(),
        now,
    })
}

/// Makes the symbolic link `link` in the fixture's checkout, which leads to
/// `target`, with the directory that holds it.
fn link_in_checkout(fixture: &Fixture, link: &str, target: impl AsRef<Path>) {
    let link = fixture.checkout().join(link);
    std::fs::create_dir_all(link.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(target, link).unwrap();
}

#[test]
fn a_spec_refuses_a_write_path_whose_last_part_a_symbolic_link_leads_to_another_folder() {
    let fixture = Fixture::new();
    std::fs::create_dir_all(fixture.checkout().join("src")).unwrap();
    link_in_checkout(&fixture, "target", "src");

    let result = writing(&fixture, &["target".to_owned()], "/usr/bin");

    let src = fixture.checkout().join("src");
    assert_eq!(result, linked("target", src.clone()));
    assert_eq!(
        result.unwrap_err().to_string(),
        format!(
            "the sandbox cannot let the app write \"target\", because a symbolic link leads it to \"{}\"; remove the link, or name the real path in `write`",
            src.display()
        )
    );
}

#[test]
fn a_spec_refuses_a_write_path_whose_middle_part_a_symbolic_link_leads_to_another_folder() {
    let fixture = Fixture::new();
    std::fs::create_dir_all(fixture.checkout().join("src/cache")).unwrap();
    link_in_checkout(&fixture, "web/build", "../src");

    // One of the entries exists behind the link, and the other does not yet.
    for (entry, now) in [
        ("web/build/cache", "src/cache"),
        ("web/build/new/cache", "src/new/cache"),
    ] {
        assert_eq!(
            writing(&fixture, &[entry.to_owned()], "/usr/bin"),
            linked(entry, fixture.checkout().join(now))
        );
    }
}

#[test]
fn a_spec_refuses_a_write_path_that_a_symbolic_link_leads_to_a_folder_beside_it() {
    let fixture = Fixture::new();
    std::fs::create_dir_all(fixture.checkout().join("target/release")).unwrap();
    link_in_checkout(&fixture, "target/debug", "release");

    assert_eq!(
        writing(&fixture, &["target/debug".to_owned()], "/usr/bin"),
        linked("target/debug", fixture.checkout().join("target/release"))
    );
}

#[test]
fn a_spec_accepts_a_write_path_that_holds_a_symbolic_link_inside_it() {
    let fixture = Fixture::new();
    std::fs::create_dir_all(fixture.checkout().join("target/release")).unwrap();
    link_in_checkout(&fixture, "target/debug", "release");

    let spec = writing(&fixture, &["target".to_owned()], "/usr/bin").unwrap();

    assert!(spec.write.contains(&fixture.checkout().join("target")));
}

#[test]
fn a_spec_refuses_a_write_path_through_a_symbolic_link_that_leads_nowhere_and_names_its_target() {
    let fixture = Fixture::new();
    link_in_checkout(&fixture, "target", "gone");
    link_in_checkout(&fixture, "web/cache", "../gone");

    for (entry, now) in [
        ("target", "gone"),
        ("target/debug", "gone/debug"),
        ("web/cache/new", "gone/new"),
    ] {
        assert_eq!(
            writing(&fixture, &[entry.to_owned()], "/usr/bin"),
            linked(entry, fixture.checkout().join(now))
        );
    }
    assert!(!fixture.checkout().join("gone").exists());
}

#[test]
fn a_spec_accepts_a_write_path_that_does_not_exist_yet() {
    let fixture = Fixture::new();
    std::fs::create_dir_all(fixture.checkout().join("web")).unwrap();

    let entries = ["./target".to_owned(), "web/node_modules/.vite".to_owned()];
    let spec = writing(&fixture, &entries, "/usr/bin").unwrap();

    for path in ["target", "web/node_modules/.vite"] {
        assert!(spec.write.contains(&fixture.checkout().join(path)));
    }
}

#[test]
fn a_spec_judges_a_write_path_in_another_case_by_whether_the_disk_ignores_case() {
    let fixture = Fixture::new();
    std::fs::create_dir_all(fixture.checkout().join("target")).unwrap();
    let ignores_case = fixture.checkout().join("TARGET").exists();
    let entries = ["Target/new".to_owned()];

    let spec = writing(&fixture, &entries, "/usr/bin").unwrap();

    let stored = if ignores_case { "target" } else { "Target" };
    assert!(
        spec.write
            .contains(&fixture.checkout().join(stored).join("new")),
        "{:?}",
        spec.write
    );
    if !ignores_case {
        // Two names that differ only in case are two folders here, so a link
        // from one to the other leads elsewhere.
        link_in_checkout(&fixture, "TARGET", "target");
        assert_eq!(
            writing(&fixture, &["TARGET".to_owned()], "/usr/bin"),
            linked("TARGET", fixture.checkout().join("target"))
        );
    }
}

#[test]
fn a_spec_refuses_a_write_path_that_names_a_symbolic_link_in_another_case() {
    let fixture = Fixture::new();
    std::fs::create_dir_all(fixture.checkout().join("src")).unwrap();
    link_in_checkout(&fixture, "target", "src");
    if !fixture.checkout().join("TARGET").exists() {
        return;
    }

    assert_eq!(
        writing(&fixture, &["TARGET".to_owned()], "/usr/bin"),
        linked("TARGET", fixture.checkout().join("src"))
    );
}

#[test]
fn a_spec_accepts_the_write_paths_of_a_checkout_that_itself_lies_behind_a_symbolic_link() {
    let fixture = Fixture::new();
    std::fs::create_dir_all(fixture.outside()).unwrap();
    let link = fixture.outside().join("checkout");
    std::os::unix::fs::symlink(fixture.checkout(), &link).unwrap();
    let mut api = fixture.app(sh("true"), 41_000);
    api.source = Source::checkout(link.clone(), None);
    api.permissions.as_mut().unwrap().write = [
        "$STATE".to_owned(),
        "target".to_owned(),
        link.join("cache").display().to_string(),
        fixture.checkout().join("dist").display().to_string(),
    ]
    .into();

    let spec = fixture.spec_of(&api, "/usr/bin", BTreeSet::new()).unwrap();

    for path in ["target", "cache", "dist"] {
        assert!(spec.write.contains(&fixture.checkout().join(path)));
    }
}

#[test]
fn a_spec_refuses_an_absolute_write_path_that_a_symbolic_link_leads_to_another_folder() {
    let fixture = Fixture::new();
    std::fs::create_dir_all(fixture.checkout().join("src")).unwrap();
    std::fs::create_dir_all(fixture.outside()).unwrap();
    link_in_checkout(&fixture, "target", "src");
    let outside = fixture.outside().join("link");
    std::os::unix::fs::symlink(fixture.checkout().join("src"), &outside).unwrap();

    for entry in [fixture.checkout().join("target"), outside] {
        let entry = entry.display().to_string();
        assert_eq!(
            writing(&fixture, std::slice::from_ref(&entry), "/usr/bin"),
            linked(&entry, fixture.checkout().join("src"))
        );
    }
}

#[test]
fn the_launchers_check_refuses_a_write_path_that_becomes_a_symbolic_link_after_the_spec() {
    let fixture = Fixture::new();
    std::fs::create_dir_all(fixture.checkout().join("src")).unwrap();
    let spec = writing(&fixture, &["target".to_owned()], "/usr/bin").unwrap();
    link_in_checkout(&fixture, "target", "src");

    let result = verify(&spec);

    assert!(
        matches!(&result, Err(SandboxError::Unusable { path, .. }) if *path == fixture.checkout().join("target")),
        "{result:?}"
    );
}

#[test]
fn a_spec_grants_an_apps_own_directory_by_its_name_and_never_by_the_target_of_a_link_there() {
    for name in ["state", "tmp"] {
        for target_of in [Fixture::checkout, Fixture::root_dir] {
            let fixture = Fixture::new();
            let target = target_of(&fixture).join("target-of-the-link");
            std::fs::create_dir(&target).unwrap();
            let own = AppDirs::of(&fixture.state(), &workspace(), &app("api"));
            std::fs::create_dir_all(&own.base).unwrap();
            std::os::unix::fs::symlink(&target, own.base.join(name)).unwrap();
            let api = fixture.app(sh("true"), 41_000);

            let (dirs, spec) = fixture.unmade(&api, &fixture.state()).unwrap();
            let refused = fixture.spec_of(&api, "/usr/bin", BTreeSet::new());

            assert_eq!(dirs, own);
            assert_eq!(spec.write, [own.state.clone(), own.tmp.clone()].into());
            assert_eq!(spec.tmp, own.tmp);
            let held = serde_json::to_string(&spec).unwrap();
            assert!(!held.contains("target-of-the-link"), "{held}");
            assert!(
                matches!(&refused, Err(SandboxError::Unusable { path, .. }) if *path == own.base.join(name)),
                "{refused:?}"
            );
        }
    }
}

#[test]
fn a_spec_names_an_apps_own_directories_before_they_exist_and_the_launchers_check_accepts_them() {
    let fixture = Fixture::new();
    let api = fixture.app(sh("true"), 41_000);
    let own = AppDirs::of(&fixture.state(), &workspace(), &app("api"));

    let (dirs, spec) = fixture.unmade(&api, &fixture.state()).unwrap();

    assert!(!own.base.exists());
    assert_eq!(dirs, own);
    assert_eq!(spec.write, [own.state, own.tmp].into());
    dirs.create().unwrap();
    verify(&spec).unwrap();
}

#[test]
fn a_spec_names_an_apps_own_directories_by_the_real_path_of_a_linked_state_directory() {
    let fixture = Fixture::new();
    let link = fixture.root_dir().join("state-link");
    std::os::unix::fs::symlink(fixture.state(), &link).unwrap();
    let api = fixture.app(sh("true"), 41_000);

    let (dirs, spec) = fixture.unmade(&api, &link).unwrap();

    assert_eq!(
        dirs,
        AppDirs::of(&fixture.state(), &workspace(), &app("api"))
    );
    assert!(
        spec.write
            .iter()
            .all(|path| path.starts_with(fixture.state()))
    );
    dirs.create().unwrap();
    verify(&spec).unwrap();
}

#[test]
fn a_spec_holds_the_target_of_every_path_that_the_profile_denies_or_makes_read_only() {
    let fixture = Fixture::new();
    let git = fixture.checkout().join("repository");
    std::fs::create_dir(&git).unwrap();
    link_in_checkout(&fixture, ".git", "repository");
    let api = fixture.app(sh("true"), 41_000);

    let spec = fixture
        .spec_of(&api, "/usr/bin:/bin", BTreeSet::new())
        .unwrap();

    assert!(spec.read_only.contains(&git), "{:?}", spec.read_only);
    assert!(spec.read_only.contains(&fixture.checkout().join(".git")));
    for paths in [&spec.deny, &spec.read_only] {
        for path in paths {
            let target = crate::sandbox::canonical(path);
            assert!(paths.contains(&target), "{} {paths:?}", path.display());
        }
    }
}

#[test]
fn a_spec_refuses_a_write_of_the_checkout_whose_git_directory_is_a_link_that_leads_outside_it() {
    let fixture = Fixture::new();
    std::fs::create_dir_all(fixture.outside()).unwrap();
    link_in_checkout(&fixture, ".git", fixture.outside());
    let checkout = fixture.checkout();

    assert_eq!(
        writing(&fixture, &[checkout.display().to_string()], "/usr/bin"),
        Err(SandboxError::ReadOnly {
            allowed: checkout.clone(),
            read_only: checkout.join(".git"),
        })
    );
}

#[test]
fn an_apps_own_directory_that_is_a_symbolic_link_is_refused_and_its_target_keeps_its_mode() {
    use std::os::unix::fs::PermissionsExt as _;
    let fixture = Fixture::new();
    let dirs = AppDirs::of(&fixture.state(), &workspace(), &app("api"));
    std::fs::create_dir_all(&dirs.base).unwrap();
    std::fs::create_dir_all(fixture.outside()).unwrap();
    std::fs::set_permissions(fixture.outside(), std::fs::Permissions::from_mode(0o755)).unwrap();
    std::os::unix::fs::symlink(fixture.outside(), &dirs.state).unwrap();

    let result = dirs.create();

    assert!(
        matches!(&result, Err(SandboxError::Unusable { path, .. }) if *path == dirs.state),
        "{result:?}"
    );
    assert_eq!(
        std::fs::metadata(fixture.outside())
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o755
    );
}

#[test]
fn the_launchers_check_creates_nothing_through_a_symbolic_link_planted_above_a_write_directory() {
    let fixture = Fixture::new();
    let spec = writing(&fixture, &["cache/inner".to_owned()], "/usr/bin").unwrap();
    std::fs::create_dir_all(fixture.outside()).unwrap();
    std::os::unix::fs::symlink(fixture.outside(), fixture.checkout().join("cache")).unwrap();

    let result = verify(&spec);

    assert!(
        matches!(&result, Err(SandboxError::Unusable { path, .. }) if *path == fixture.checkout().join("cache/inner")),
        "{result:?}"
    );
    assert!(!fixture.outside().join("inner").exists());
}

#[test]
fn the_launchers_check_refuses_a_checkout_that_a_symbolic_link_moved_elsewhere() {
    let fixture = Fixture::new();
    let spec = writing(&fixture, &[], "/usr/bin").unwrap();
    #[expect(
        clippy::disallowed_methods,
        reason = "the test moves the checkout as an app could"
    )]
    std::fs::rename(fixture.checkout(), fixture.outside()).unwrap();
    std::os::unix::fs::symlink(fixture.outside(), fixture.checkout()).unwrap();

    assert_eq!(
        verify(&spec),
        Err(SandboxError::Moved {
            path: fixture.checkout(),
            now: fixture.outside(),
        })
    );
}

#[test]
fn a_spec_refuses_a_write_inside_a_directory_that_others_may_write() {
    let fixture = Fixture::new();
    let tmp = PathBuf::from("/tmp").canonicalize().unwrap();

    let result = writing(
        &fixture,
        &["/tmp/phase-sandbox-shared".to_owned()],
        "/usr/bin",
    );

    assert!(
        matches!(&result, Err(SandboxError::SharedDirectory { dir, .. }) if *dir == tmp),
        "{result:?}"
    );
}

#[test]
fn the_launchers_check_creates_a_missing_write_directory_readable_only_by_the_user() {
    use std::os::unix::fs::PermissionsExt as _;
    let fixture = Fixture::new();
    let spec = writing(&fixture, &["target".to_owned()], "/usr/bin").unwrap();

    verify(&spec).unwrap();

    let mode = std::fs::metadata(fixture.checkout().join("target"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o700);
}

#[test]
fn a_spec_keeps_every_link_of_the_launchers_chain_and_its_directory_read_only() {
    let fixture = Fixture::new();
    let api = fixture.app(sh("true"), 41_000);
    let real = fixture.outside().join("real");
    let hop = fixture.outside().join("hop");
    let bin = fixture.outside().join("bin");
    for dir in [&real, &hop, &bin] {
        std::fs::create_dir_all(dir).unwrap();
    }
    std::os::unix::fs::symlink(std::env::current_exe().unwrap(), real.join("program")).unwrap();
    std::os::unix::fs::symlink(real.join("program"), hop.join("program")).unwrap();
    std::os::unix::fs::symlink(hop.join("program"), bin.join("program")).unwrap();
    let launcher = Launcher {
        program: bin.join("program"),
        words: Vec::new(),
    };

    let spec = fixture
        .spec_with(&api, "/usr/bin", BTreeSet::new(), launcher, &[])
        .unwrap();

    for dir in [&bin, &hop, &real] {
        assert!(spec.read_only.contains(dir), "{}", dir.display());
    }
}

#[test]
fn a_spec_looks_nothing_up_in_a_path_entry_that_reaches_a_protected_path() {
    let fixture = Fixture::new();
    let api = fixture.app(sh("true"), 41_000);
    let path = format!("{}:/usr/bin", fixture.home().display());

    let spec = fixture.spec_of(&api, &path, BTreeSet::new()).unwrap();

    assert_eq!(spec.path_dirs, [PathBuf::from("/usr/bin")]);
}

/// A temporary tree with an `Applications` directory for app bundles and a
/// `Library/Developer` directory for developer tools, in which
/// [`developer_dir`] may find a developer directory.
struct DeveloperRoots {
    root: TempDir,
}

impl DeveloperRoots {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join("Applications")).unwrap();
        std::fs::create_dir_all(root.path().join("Library/Developer")).unwrap();
        Self { root }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.root.path().canonicalize().unwrap().join(name)
    }

    /// Returns a link named `name` to `target`.
    fn link(&self, name: &str, target: &std::path::Path) -> PathBuf {
        let link = self.path(name);
        std::os::unix::fs::symlink(target, &link).unwrap();
        link
    }

    /// Returns the developer directory that `link` names.
    fn developer_dir(&self, link: &std::path::Path) -> Option<PathBuf> {
        developer_dir(
            link,
            &[self.path("Applications")],
            &[self.path("Library/Developer")],
        )
    }
}

#[test]
fn the_developer_directory_of_the_command_line_tools_is_that_directory() {
    let roots = DeveloperRoots::new();
    let dir = roots.path("Library/Developer/CommandLineTools");
    std::fs::create_dir_all(&dir).unwrap();
    let link = roots.link("developer_dir", &dir);

    assert_eq!(roots.developer_dir(&link), Some(dir));
}

#[test]
fn the_developer_directory_of_an_xcode_is_its_whole_app_bundle() {
    let roots = DeveloperRoots::new();
    let bundle = roots.path("Applications/Xcode_26.6.app");
    std::fs::create_dir_all(bundle.join("Contents/Developer")).unwrap();
    let link = roots.link("developer_dir", &bundle.join("Contents/Developer"));

    assert_eq!(roots.developer_dir(&link), Some(bundle));
}

#[test]
fn a_link_to_anything_but_an_installed_xcode_or_the_developer_library_names_no_developer_directory()
{
    let roots = DeveloperRoots::new();
    for dir in [
        "Users/Shared/x",
        "Users/Shared/Xcode.app/Contents/Developer",
        "Applications/Tools/Developer",
        "Applications/Xcode.app/Contents/Other",
    ] {
        std::fs::create_dir_all(roots.path(dir)).unwrap();
    }

    for (name, target) in [
        ("root", PathBuf::from("/")),
        ("usr", PathBuf::from("/usr")),
        ("shared", PathBuf::from("/Users/Shared/x")),
        ("outside", roots.path("Users/Shared/x")),
        (
            "bundle-outside",
            roots.path("Users/Shared/Xcode.app/Contents/Developer"),
        ),
        ("not-a-bundle", roots.path("Applications/Tools/Developer")),
        (
            "inside-a-bundle",
            roots.path("Applications/Xcode.app/Contents/Other"),
        ),
        ("applications", roots.path("Applications")),
        ("library", roots.path("Library/Developer")),
        ("relative", PathBuf::from("Xcode.app/Contents/Developer")),
        (
            "dangling",
            PathBuf::from("/nonexistent/Xcode.app/Contents/Developer"),
        ),
    ] {
        let link = roots.link(&format!("link-{name}"), &target);
        assert_eq!(roots.developer_dir(&link), None, "{name}");
    }
    assert_eq!(roots.developer_dir(&roots.path("absent")), None);
}

#[test]
fn linux_reads_usr_by_its_entries_without_the_data_and_configuration_of_usr_local() {
    let usr = tempfile::tempdir().unwrap();
    for dir in [
        "bin",
        "lib",
        "local/bin",
        "local/etc",
        "local/var",
        "local/share",
    ] {
        std::fs::create_dir_all(usr.path().join(dir)).unwrap();
    }

    let mut read: Vec<String> = usr_without_local_data(usr.path())
        .iter()
        .map(|path| path.strip_prefix(usr.path()).unwrap().display().to_string())
        .collect();
    read.sort();

    assert_eq!(read, ["bin", "lib", "local/bin", "local/share"]);
}

/// Returns the variables that `command` sets or removes, in name order.
fn environment(command: &std::process::Command) -> Vec<(String, Option<String>)> {
    command
        .get_envs()
        .map(|(name, value)| {
            (
                name.to_string_lossy().into_owned(),
                value.map(|value| value.to_string_lossy().into_owned()),
            )
        })
        .collect()
}

#[test]
fn a_sandboxed_command_gets_the_sandbox_temporary_directory_and_reads_no_global_git_configuration()
{
    #[expect(
        clippy::disallowed_methods,
        reason = "the test reads the environment it sets and never starts the command"
    )]
    let mut command = std::process::Command::new("true");
    command.env("TMPDIR", "/elsewhere");

    super::sandboxed_environment(&mut command, std::path::Path::new("/sandbox/tmp"));

    let mut expected = vec![("GIT_CONFIG_GLOBAL".to_owned(), Some("/dev/null".to_owned()))];
    if cfg!(target_os = "macos") {
        expected.push((
            "SSL_CERT_FILE".to_owned(),
            Some("/etc/ssl/cert.pem".to_owned()),
        ));
    }
    expected.push(("TMPDIR".to_owned(), Some("/sandbox/tmp".to_owned())));
    assert_eq!(environment(&command), expected);
}

#[cfg(target_os = "macos")]
#[test]
fn a_sandboxed_command_on_macos_gets_the_system_root_bundle_unless_its_environment_names_its_own_roots()
 {
    let roots_of = |given: Option<(&str, &str)>| {
        #[expect(
            clippy::disallowed_methods,
            reason = "the test reads the environment it sets and never starts the command"
        )]
        let mut command = std::process::Command::new("true");
        if let Some((name, value)) = given {
            command.env(name, value);
        }
        super::sandboxed_environment(&mut command, std::path::Path::new("/sandbox/tmp"));
        environment(&command)
            .into_iter()
            .find(|(name, _)| name == "SSL_CERT_FILE")
            .and_then(|(_, value)| value)
    };

    assert_eq!(roots_of(None).as_deref(), Some("/etc/ssl/cert.pem"));
    assert_eq!(
        roots_of(Some(("SSL_CERT_FILE", "/checkout/roots.pem"))).as_deref(),
        Some("/checkout/roots.pem")
    );
    assert_eq!(roots_of(Some(("SSL_CERT_DIR", "/checkout/roots"))), None);
}

#[test]
fn a_sandboxed_command_keeps_the_git_configuration_that_its_environment_names() {
    #[expect(
        clippy::disallowed_methods,
        reason = "the test reads the environment it sets and never starts the command"
    )]
    let mut command = std::process::Command::new("true");
    command.env("GIT_CONFIG_GLOBAL", "/plan/gitconfig");

    super::sandboxed_environment(&mut command, std::path::Path::new("/sandbox/tmp"));

    let git = environment(&command)
        .into_iter()
        .find(|(name, _)| name == "GIT_CONFIG_GLOBAL")
        .and_then(|(_, value)| value);
    assert_eq!(git.as_deref(), Some("/plan/gitconfig"));
}

/// The tests of phase's Seatbelt rules, which are plain text, so they run
/// on the Linux pull-request lane too.
mod rules {
    use std::collections::BTreeSet;
    use std::path::{Path, PathBuf};

    use super::{AppDirs, Fixture, app, sh, workspace};
    use crate::sandbox::seatbelt::{NETWORK_RULE, rules};

    #[test]
    fn every_network_rule_of_phase_starts_so_that_nono_writes_it_after_its_network_deny() {
        let fixture = Fixture::new();
        let api = fixture.app(sh("true"), 41_000);
        let spec = fixture
            .spec_of(&api, "/usr/bin", BTreeSet::from([41_005]))
            .unwrap();

        let rules = rules(&spec);

        let network: Vec<&String> = rules
            .iter()
            .filter(|rule| rule.contains("network"))
            .collect();
        assert_eq!(
            network,
            [
                "(allow network-bind (local tcp \"localhost:41000\"))",
                "(allow network-inbound (local tcp \"localhost:41000\"))",
                "(allow network-outbound (remote tcp \"localhost:41005\"))",
            ]
        );
        assert!(network.iter().all(|rule| rule.starts_with(NETWORK_RULE)));
    }

    #[test]
    fn the_profile_denies_the_workspace_and_then_allows_the_checkout_inside_it_again() {
        let fixture = Fixture::new();
        let api = fixture.app(sh("true"), 41_000);
        let spec = fixture.spec_of(&api, "/usr/bin", BTreeSet::new()).unwrap();

        let rules = rules(&spec);

        let position = |wanted: String| {
            rules
                .iter()
                .position(|rule| *rule == wanted)
                .unwrap_or_else(|| panic!("no {wanted} in {rules:?}"))
        };
        let deny = position(format!(
            "(deny file-read-data file-write* process-exec* file-map-executable (subpath \"{}\"))",
            fixture.workspace_dir().display()
        ));
        let allow = position(format!(
            "(allow file-read-data process-exec* file-map-executable (subpath \"{}\"))",
            fixture.checkout().display()
        ));
        let git = position(format!(
            "(deny file-write* (subpath \"{}\"))",
            fixture.checkout().join(".git").display()
        ));
        assert!(deny < allow);
        assert!(git < allow);
    }

    #[test]
    fn a_deny_inside_a_grant_that_the_profile_allows_again_comes_after_every_allow_that_covers_it()
    {
        let fixture = Fixture::new();
        let api = fixture.app(sh("true"), 41_000);
        let mut spec = fixture.spec_of(&api, "/usr/bin", BTreeSet::new()).unwrap();
        let etc = PathBuf::from("/usr/local/etc");
        let openssl = etc.join("openssl@3");
        let private = openssl.join("private");
        spec.deny.extend([etc, private.clone()]);
        spec.read.insert(openssl);

        let rules = rules(&spec);

        let deny = rules
            .iter()
            .position(|rule| {
                rule.starts_with("(deny file-read-data")
                    && rule.contains(&format!("\"{}\"", private.display()))
            })
            .unwrap_or_else(|| panic!("no deny of {} in {rules:?}", private.display()));
        let covering = rules
            .iter()
            .enumerate()
            .filter(|(_, rule)| rule.starts_with("(allow file-read-data"))
            .filter(|(_, rule)| {
                rule.split('"')
                    .nth(1)
                    .is_some_and(|path| private.starts_with(path))
            })
            .map(|(index, _)| index)
            .collect::<Vec<_>>();
        assert!(!covering.is_empty(), "{rules:?}");
        assert!(covering.iter().all(|&allow| allow < deny), "{rules:?}");
    }

    /// Returns the spec of the fixture's app with `/usr/local/etc` denied,
    /// an OpenSSL directory inside it granted again and that directory's
    /// `private` denied again, and its write directories, which lie inside
    /// phase's protected state directory.
    fn spec_with_nested_denies(fixture: &Fixture) -> crate::sandbox::SandboxSpec {
        let api = fixture.app(sh("true"), 41_000);
        let mut spec = fixture.spec_of(&api, "/usr/bin", BTreeSet::new()).unwrap();
        let etc = PathBuf::from("/usr/local/etc");
        let openssl = etc.join("openssl@3");
        spec.deny.extend([etc, openssl.join("private")]);
        spec.read.insert(openssl);
        spec
    }

    #[test]
    fn every_deny_of_phases_profile_also_denies_exec_and_executable_mapping_and_every_allow_again_also_allows_them()
     {
        let fixture = Fixture::new();
        let spec = spec_with_nested_denies(&fixture);

        let rules = rules(&spec);

        let denies: Vec<&String> = rules
            .iter()
            .filter(|rule| rule.starts_with("(deny file-read-data"))
            .collect();
        let allows: Vec<&String> = rules
            .iter()
            .filter(|rule| rule.starts_with("(allow file-read-data"))
            .collect();
        assert!(denies.len() >= 3, "{rules:?}");
        assert!(allows.len() >= 2, "{rules:?}");
        for rule in denies.iter().chain(&allows) {
            assert!(rule.contains(" process-exec* "), "{rule}");
            assert!(rule.contains(" file-map-executable "), "{rule}");
        }
        assert!(rules.contains(&format!(
            "(allow file-read-data process-exec* file-map-executable (subpath \"{}\"))",
            fixture.checkout().display()
        )));
    }

    /// Returns the rules of a spec of the fixture's app after `path` became a
    /// link to `target`, and checks that they allow `path` by the name that
    /// the spec holds and name `target` nowhere.
    fn assert_names_the_checked_path(
        spec: &crate::sandbox::SandboxSpec,
        path: &Path,
        target: &Path,
    ) {
        if path.exists() {
            std::fs::remove_dir(path).unwrap();
        }
        std::os::unix::fs::symlink(target, path).unwrap();

        let rules = rules(spec);

        let named = format!("(subpath \"{}\")", path.display());
        assert!(
            rules
                .iter()
                .any(|rule| rule.starts_with("(allow file-read-data") && rule.contains(&named)),
            "{rules:?}"
        );
        assert!(
            rules
                .iter()
                .all(|rule| !rule.contains(&target.display().to_string())),
            "{rules:?}"
        );
    }

    #[test]
    fn the_profile_names_a_write_path_as_the_spec_holds_it() {
        let fixture = Fixture::new();
        let mut api = fixture.app(sh("true"), 41_000);
        api.permissions.as_mut().unwrap().write = ["target".to_owned()].into();
        let spec = fixture.spec_of(&api, "/usr/bin", BTreeSet::new()).unwrap();
        let other = fixture.checkout().join("other");
        std::fs::create_dir(&other).unwrap();

        assert_names_the_checked_path(&spec, &fixture.checkout().join("target"), &other);
    }

    #[test]
    fn the_profile_names_a_read_path_as_the_spec_holds_it() {
        let fixture = Fixture::new();
        let api = fixture.app(sh("true"), 41_000);
        let mut spec = fixture.spec_of(&api, "/usr/bin", BTreeSet::new()).unwrap();
        let read = fixture.checkout().join("read");
        spec.read.insert(read.clone());
        let other = fixture.checkout().join("other");
        std::fs::create_dir(&other).unwrap();

        assert_names_the_checked_path(&spec, &read, &other);
    }

    #[test]
    fn the_profile_names_the_apps_own_directories_as_the_spec_holds_them() {
        let fixture = Fixture::new();
        let api = fixture.app(sh("true"), 41_000);
        let spec = fixture.spec_of(&api, "/usr/bin", BTreeSet::new()).unwrap();
        let dirs = AppDirs::of(&fixture.state(), &workspace(), &app("api"));
        let other = fixture.checkout().join("other");
        std::fs::create_dir(&other).unwrap();

        assert_names_the_checked_path(&spec, &dirs.state, &other);
        assert_names_the_checked_path(&spec, &dirs.tmp, &other);
    }

    #[test]
    fn a_read_only_rule_of_phases_profile_denies_only_writes() {
        let fixture = Fixture::new();
        let spec = spec_with_nested_denies(&fixture);

        let rules = rules(&spec);

        let git = format!(
            "(deny file-write* (subpath \"{}\"))",
            fixture.checkout().join(".git").display()
        );
        assert!(rules.contains(&git), "{rules:?}");
        assert!(
            rules
                .iter()
                .filter(|rule| rule.starts_with("(deny file-write*"))
                .all(|rule| !rule.contains("process-exec")),
            "{rules:?}"
        );
    }

    #[test]
    fn the_profile_lets_the_app_read_only_the_metadata_of_each_metadata_path_of_the_spec() {
        let fixture = Fixture::new();
        let api = fixture.app(sh("true"), 41_000);
        let mut spec = fixture.spec_of(&api, "/usr/bin", BTreeSet::new()).unwrap();
        let link = fixture.outside().join("cert.pem");
        spec.metadata.insert(link.clone());

        let rules = rules(&spec);

        let wanted = format!(
            "(allow file-read-metadata (literal \"{}\"))",
            link.display()
        );
        assert!(rules.contains(&wanted), "{rules:?}");
    }

    #[test]
    fn the_profile_lets_a_path_through_the_var_or_etc_link_resolve() {
        let fixture = Fixture::new();
        let api = fixture.app(sh("true"), 41_000);
        let spec = fixture.spec_of(&api, "/usr/bin", BTreeSet::new()).unwrap();

        let rules = rules(&spec);

        for link in ["/var", "/etc"] {
            let wanted = format!("(allow file-read-metadata (literal \"{link}\"))");
            assert!(rules.contains(&wanted), "{rules:?}");
        }
    }

    #[test]
    fn the_profile_denies_the_pasteboard_launch_services_and_apple_events() {
        let fixture = Fixture::new();
        let api = fixture.app(sh("true"), 41_000);
        let spec = fixture.spec_of(&api, "/usr/bin", BTreeSet::new()).unwrap();

        let rules = rules(&spec);

        for wanted in [
            "(deny mach-lookup (global-name \"com.apple.pasteboard.1\"))",
            "(deny mach-lookup (global-name \"com.apple.coreservices.launchservicesd\"))",
            "(deny appleevent-send)",
            "(deny lsopen)",
        ] {
            assert!(rules.iter().any(|rule| rule == wanted), "{wanted}");
        }
    }
}

#[expect(
    clippy::disallowed_methods,
    reason = "the tests write the programs and links whose grant they check"
)]
mod program {
    use std::collections::BTreeSet;
    use std::path::{Path, PathBuf};

    use super::{Fixture, SandboxError, SandboxSpec, grant_program, sh};

    /// Returns the spec of the fixture's app.
    fn spec(fixture: &Fixture) -> SandboxSpec {
        let api = fixture.app(sh("true"), 41_000);
        fixture
            .spec_of(&api, "/usr/bin:/bin", BTreeSet::new())
            .unwrap()
    }

    /// Writes an executable script at `path`, creating its directory.
    fn program_at(path: &Path) {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "#!/bin/sh\necho ran\n").unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[test]
    fn a_programs_grant_reads_the_file_it_resolves_to_and_the_metadata_of_each_link_on_the_way() {
        let fixture = Fixture::new();
        let mut spec = spec(&fixture);
        let tool = fixture.outside().join("bin/tool");
        let sibling = fixture.outside().join("bin/other");
        program_at(&tool);
        program_at(&sibling);
        let link = fixture.checkout().join("tool");
        std::os::unix::fs::symlink(&tool, &link).unwrap();
        let before = spec.clone();

        grant_program(&mut spec, link.to_str().unwrap(), Path::new("/")).unwrap();

        assert!(spec.read.contains(&tool), "{:?}", spec.read);
        assert!(spec.metadata.contains(&link), "{:?}", spec.metadata);
        assert!(!spec.read.contains(&sibling));
        assert!(!spec.read.contains(&fixture.outside().join("bin")));
        assert!(!spec.read.contains(&link));
        assert_eq!(spec.read.len(), before.read.len() + 1);
        assert_eq!(spec.metadata.len(), before.metadata.len() + 1);
        assert_eq!(spec.write, before.write);
    }

    #[test]
    fn a_relative_program_resolves_against_the_commands_directory() {
        let fixture = Fixture::new();
        let mut spec = spec(&fixture);
        let tool = fixture.outside().join("tool");
        program_at(&tool);
        std::os::unix::fs::symlink(&tool, fixture.checkout().join("tool")).unwrap();

        grant_program(&mut spec, "./tool", &fixture.checkout()).unwrap();

        assert!(spec.read.contains(&tool), "{:?}", spec.read);
    }

    #[test]
    fn a_bare_program_name_or_a_program_that_is_no_file_adds_no_grant() {
        let fixture = Fixture::new();
        let mut spec = spec(&fixture);
        let mut before = spec.clone();
        before.program = None;
        std::fs::create_dir_all(fixture.outside()).unwrap();

        grant_program(&mut spec, "tool", &fixture.outside()).unwrap();
        grant_program(
            &mut spec,
            fixture.outside().to_str().unwrap(),
            Path::new("/"),
        )
        .unwrap();
        let missing = fixture.outside().join("missing");
        grant_program(&mut spec, missing.to_str().unwrap(), Path::new("/")).unwrap();

        assert_eq!(spec, before);
    }

    #[test]
    fn a_program_that_reaches_a_protected_path_is_refused() {
        let fixture = Fixture::new();
        let mut spec = spec(&fixture);
        let tool = fixture.state().join("tool");
        program_at(&tool);
        let ssh = fixture.home().join(".ssh/tool");
        program_at(&ssh);

        let state = grant_program(&mut spec, tool.to_str().unwrap(), Path::new("/"));
        let home = grant_program(&mut spec, ssh.to_str().unwrap(), Path::new("/"));

        assert!(
            matches!(&state, Err(SandboxError::Protected { allowed, .. }) if *allowed == tool),
            "{state:?}"
        );
        assert!(
            matches!(&home, Err(SandboxError::Protected { allowed, .. }) if *allowed == ssh),
            "{home:?}"
        );
    }

    #[test]
    fn a_program_inside_a_denied_path_is_refused_unless_a_grant_inside_it_holds_the_program() {
        let fixture = Fixture::new();
        let mut spec = spec(&fixture);
        let etc = fixture.outside().join("etc");
        let openssl = etc.join("openssl");
        spec.deny.extend([etc.clone(), openssl.join("private")]);
        spec.read.insert(openssl.clone());
        let denied = etc.join("tool");
        let private = openssl.join("private/tool");
        let allowed = openssl.join("tool");
        for path in [&denied, &private, &allowed] {
            program_at(path);
        }

        let refused = grant_program(&mut spec, denied.to_str().unwrap(), Path::new("/"));
        let nested = grant_program(&mut spec, private.to_str().unwrap(), Path::new("/"));
        let admitted = grant_program(&mut spec, allowed.to_str().unwrap(), Path::new("/"));

        assert_eq!(
            refused,
            Err(SandboxError::Protected {
                allowed: denied.clone(),
                protected: etc,
            })
        );
        assert!(
            matches!(nested, Err(SandboxError::Protected { .. })),
            "{nested:?}"
        );
        assert_eq!(admitted, Ok(()));
        assert!(spec.read.contains(&allowed));
        assert!(!spec.read.contains(&denied));
        assert!(!spec.read.contains(&private));
    }

    #[test]
    fn a_program_in_the_apps_own_state_directory_is_admitted_with_no_read_grant_of_its_own() {
        let fixture = Fixture::new();
        let mut spec = spec(&fixture);
        let own: PathBuf = spec
            .write
            .iter()
            .find(|path| path.starts_with(fixture.state()))
            .unwrap()
            .clone();
        let tool = own.join("tool");
        program_at(&tool);
        let mut before = spec.clone();
        before.program = None;

        grant_program(&mut spec, tool.to_str().unwrap(), Path::new("/")).unwrap();

        assert_eq!(spec, before);
    }

    #[test]
    fn a_regular_program_inside_a_writable_path_gets_no_read_grant_of_its_own() {
        let fixture = Fixture::new();
        let mut spec = spec(&fixture);
        let writable = fixture.checkout().join(".venv");
        spec.write.insert(writable.clone());
        let tool = writable.join("bin/pytest");
        program_at(&tool);
        let mut before = spec.clone();
        before.program = None;

        grant_program(&mut spec, ".venv/bin/pytest", &fixture.checkout()).unwrap();
        grant_program(&mut spec, tool.to_str().unwrap(), Path::new("/")).unwrap();

        assert_eq!(spec, before);
    }

    #[test]
    fn a_regular_program_outside_every_writable_path_is_granted_as_its_own_read_path() {
        let fixture = Fixture::new();
        let mut spec = spec(&fixture);
        spec.write.insert(fixture.checkout().join(".venv"));
        let tool = fixture.checkout().join("bin/tool");
        program_at(&tool);

        grant_program(&mut spec, "bin/tool", &fixture.checkout()).unwrap();

        assert!(spec.read.contains(&tool), "{:?}", spec.read);
        assert_eq!(spec.program, Some(tool));
    }

    #[test]
    fn a_program_that_no_one_may_execute_gets_no_grant_while_an_executable_one_does() {
        use std::os::unix::fs::PermissionsExt as _;

        let fixture = Fixture::new();
        let mut spec = spec(&fixture);
        let plain = fixture.outside().join("notes.txt");
        let tool = fixture.outside().join("tool");
        program_at(&plain);
        program_at(&tool);
        std::fs::set_permissions(&plain, std::fs::Permissions::from_mode(0o644)).unwrap();
        let mut before = spec.clone();
        before.program = None;

        grant_program(&mut spec, plain.to_str().unwrap(), Path::new("/")).unwrap();
        assert_eq!(spec, before);
        grant_program(&mut spec, tool.to_str().unwrap(), Path::new("/")).unwrap();

        assert!(!spec.read.contains(&plain), "{:?}", spec.read);
        assert!(spec.read.contains(&tool), "{:?}", spec.read);
        assert_eq!(spec.program, Some(tool));
    }

    /// Returns `path` spelled through macOS's data volume, which `realpath`
    /// keeps, such as `/System/Volumes/Data/Users/…` for `/Users/…`.
    #[cfg(target_os = "macos")]
    fn through_data_volume(path: &Path) -> PathBuf {
        Path::new("/System/Volumes/Data").join(path.strip_prefix("/").unwrap())
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_program_inside_a_protected_path_spelled_through_the_data_volume_is_refused() {
        let fixture = Fixture::new();
        let mut spec = spec(&fixture);
        let tool = fixture.state().join("tool");
        program_at(&tool);
        let ssh = fixture.home().join(".ssh/tool");
        program_at(&ssh);
        let before = spec.clone();

        let state = grant_program(
            &mut spec,
            through_data_volume(&tool).to_str().unwrap(),
            Path::new("/"),
        );
        let home = grant_program(
            &mut spec,
            through_data_volume(&ssh).to_str().unwrap(),
            Path::new("/"),
        );

        assert!(
            matches!(&state, Err(SandboxError::Protected { allowed, .. }) if *allowed == tool),
            "{state:?}"
        );
        assert!(
            matches!(&home, Err(SandboxError::Protected { allowed, .. }) if *allowed == ssh),
            "{home:?}"
        );
        assert_eq!(spec.read, before.read);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_program_outside_every_protected_path_spelled_through_the_data_volume_is_granted_by_its_plain_path()
     {
        let fixture = Fixture::new();
        let mut spec = spec(&fixture);
        let tool = fixture.outside().join("bin/tool");
        program_at(&tool);

        grant_program(
            &mut spec,
            through_data_volume(&tool).to_str().unwrap(),
            Path::new("/"),
        )
        .unwrap();

        assert!(spec.read.contains(&tool), "{:?}", spec.read);
        assert_eq!(spec.program, Some(tool));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_program_reached_through_a_link_inside_a_writable_path_spelled_through_the_data_volume_gets_no_grant()
     {
        let fixture = Fixture::new();
        let mut spec = spec(&fixture);
        let writable = fixture.checkout().join("node_modules");
        spec.write.insert(writable.clone());
        let tool = fixture.outside().join("bin/tool");
        program_at(&tool);
        let link = writable.join(".bin/tool");
        std::fs::create_dir_all(link.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(&tool, &link).unwrap();
        let mut before = spec.clone();
        before.program = None;

        grant_program(
            &mut spec,
            through_data_volume(&link).to_str().unwrap(),
            Path::new("/"),
        )
        .unwrap();

        assert_eq!(spec, before);
    }

    #[test]
    fn a_programs_grant_names_the_resolved_file_as_the_program_the_launcher_execs() {
        let fixture = Fixture::new();
        let mut spec = spec(&fixture);
        let tool = fixture.outside().join("bin/tool");
        program_at(&tool);
        let link = fixture.checkout().join("tool");
        std::os::unix::fs::symlink(&tool, &link).unwrap();

        grant_program(&mut spec, "./tool", &fixture.checkout()).unwrap();

        assert_eq!(spec.program, Some(tool));
    }

    #[test]
    fn a_bare_program_name_leaves_no_program_for_the_launcher_to_exec_in_its_place() {
        let fixture = Fixture::new();
        let mut spec = spec(&fixture);
        assert!(spec.program.is_some(), "{spec:?}");

        grant_program(&mut spec, "tool", &fixture.checkout()).unwrap();

        assert_eq!(spec.program, None);
    }

    #[test]
    fn a_link_on_the_programs_way_inside_a_protected_path_is_refused() {
        let fixture = Fixture::new();
        let mut spec = spec(&fixture);
        let tool = fixture.outside().join("bin/tool");
        program_at(&tool);
        let link = fixture.home().join(".ssh/tool");
        std::os::unix::fs::symlink(&tool, &link).unwrap();
        let before = spec.clone();

        let refused = grant_program(&mut spec, link.to_str().unwrap(), Path::new("/"));

        assert_eq!(
            refused,
            Err(SandboxError::Protected {
                allowed: link,
                protected: fixture.home().join(".ssh"),
            })
        );
        assert_eq!(spec.read, before.read);
        assert_eq!(spec.metadata, before.metadata);
    }

    #[test]
    fn a_link_on_the_programs_way_outside_every_protected_path_is_admitted() {
        let fixture = Fixture::new();
        let mut spec = spec(&fixture);
        let tool = fixture.outside().join("bin/tool");
        program_at(&tool);
        let link = fixture.outside().join("links/tool");
        std::fs::create_dir_all(link.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(&tool, &link).unwrap();

        grant_program(&mut spec, link.to_str().unwrap(), Path::new("/")).unwrap();

        assert!(spec.metadata.contains(&link), "{:?}", spec.metadata);
        assert!(spec.read.contains(&tool), "{:?}", spec.read);
    }

    #[test]
    fn a_link_on_the_programs_way_inside_a_denied_path_is_refused_unless_a_grant_inside_it_holds_the_link()
     {
        let fixture = Fixture::new();
        let mut spec = spec(&fixture);
        let etc = fixture.outside().join("etc");
        let openssl = etc.join("openssl");
        spec.deny.insert(etc.clone());
        spec.read.insert(openssl.clone());
        let tool = fixture.outside().join("bin/tool");
        program_at(&tool);
        std::fs::create_dir_all(&openssl).unwrap();
        let denied = etc.join("tool");
        let allowed = openssl.join("tool");
        for link in [&denied, &allowed] {
            std::os::unix::fs::symlink(&tool, link).unwrap();
        }

        let refused = grant_program(&mut spec, denied.to_str().unwrap(), Path::new("/"));
        let admitted = grant_program(&mut spec, allowed.to_str().unwrap(), Path::new("/"));

        assert_eq!(
            refused,
            Err(SandboxError::Protected {
                allowed: denied.clone(),
                protected: etc,
            })
        );
        assert_eq!(admitted, Ok(()));
        assert!(spec.metadata.contains(&allowed), "{:?}", spec.metadata);
        assert!(!spec.metadata.contains(&denied), "{:?}", spec.metadata);
    }

    #[test]
    fn a_directory_link_on_the_programs_way_is_followed_and_its_metadata_granted() {
        let fixture = Fixture::new();
        let mut spec = spec(&fixture);
        let tool = fixture.outside().join("lib/tool");
        program_at(&tool);
        let lib = fixture.checkout().join("lib");
        std::os::unix::fs::symlink(fixture.outside().join("lib"), &lib).unwrap();

        grant_program(&mut spec, "lib/tool", &fixture.checkout()).unwrap();

        assert!(spec.metadata.contains(&lib), "{:?}", spec.metadata);
        assert!(spec.read.contains(&tool), "{:?}", spec.read);
        assert_eq!(spec.program, Some(tool));
    }

    #[test]
    fn a_program_reached_through_a_link_inside_a_writable_path_gets_no_grant() {
        let fixture = Fixture::new();
        let mut spec = spec(&fixture);
        let writable = fixture.checkout().join("node_modules");
        spec.write.insert(writable.clone());
        let tool = fixture.outside().join("bin/tool");
        program_at(&tool);
        let file_link = writable.join(".bin/tool");
        std::fs::create_dir_all(file_link.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(&tool, &file_link).unwrap();
        let dir_link = writable.join("lib");
        std::os::unix::fs::symlink(fixture.outside().join("bin"), &dir_link).unwrap();
        let mut before = spec.clone();
        before.program = None;

        grant_program(&mut spec, file_link.to_str().unwrap(), Path::new("/")).unwrap();
        grant_program(&mut spec, "node_modules/lib/tool", &fixture.checkout()).unwrap();

        assert_eq!(spec, before);
    }

    #[test]
    fn a_program_reached_through_a_link_outside_every_writable_path_is_granted() {
        let fixture = Fixture::new();
        let mut spec = spec(&fixture);
        spec.write.insert(fixture.checkout().join("node_modules"));
        let tool = fixture.outside().join("bin/tool");
        program_at(&tool);
        let link = fixture.checkout().join("bin/tool");
        std::fs::create_dir_all(link.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(&tool, &link).unwrap();

        grant_program(&mut spec, "bin/tool", &fixture.checkout()).unwrap();

        assert!(spec.read.contains(&tool), "{:?}", spec.read);
        assert_eq!(spec.program, Some(tool));
    }

    /// How many times the flipping tests call [`grant_program`].
    const FLIPS: usize = 5_000;

    /// Calls [`grant_program`] on `named` [`FLIPS`] times, each on a fresh
    /// copy of `spec`, and returns how many calls granted `secret`.
    fn grants_of(spec: &SandboxSpec, named: &Path, secret: &Path) -> usize {
        (0..FLIPS)
            .filter(|_| {
                let mut spec = spec.clone();
                grant_program(&mut spec, named.to_str().unwrap(), Path::new("/")).unwrap();
                spec.program.as_deref() == Some(secret) || spec.read.contains(secret)
            })
            .count()
    }

    #[test]
    fn a_program_whose_name_a_sandboxed_process_flips_between_a_link_and_a_regular_file_is_never_granted_the_links_target()
     {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

        let fixture = Fixture::new();
        let mut spec = spec(&fixture);
        let writable = fixture.checkout().join("w");
        std::fs::create_dir_all(&writable).unwrap();
        spec.write.insert(writable.clone());
        let secret = fixture.outside().join("secret/deploy.sh");
        program_at(&secret);
        let named = writable.join("tool");
        program_at(&named);
        let stop = Arc::new(AtomicBool::new(false));
        let flips = Arc::new(AtomicUsize::new(0));
        let flipper = {
            let (stop, flips) = (Arc::clone(&stop), Arc::clone(&flips));
            let (named, secret) = (named.clone(), secret.clone());
            let (link, file) = (writable.join(".l"), writable.join(".f"));
            std::thread::spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    let _ = std::fs::remove_file(&link);
                    std::os::unix::fs::symlink(&secret, &link).unwrap();
                    std::fs::rename(&link, &named).unwrap();
                    std::fs::write(&file, "#!/bin/sh\n").unwrap();
                    std::fs::rename(&file, &named).unwrap();
                    flips.fetch_add(1, Ordering::Relaxed);
                }
            })
        };

        let granted = grants_of(&spec, &named, &secret);
        stop.store(true, Ordering::Relaxed);
        flipper.join().unwrap();

        assert!(flips.load(Ordering::Relaxed) > 0);
        assert_eq!(granted, 0, "{granted} of {FLIPS} calls granted {secret:?}");
    }

    #[test]
    fn a_program_whose_link_outside_every_writable_path_stays_put_is_granted_on_every_call() {
        let fixture = Fixture::new();
        let spec = spec(&fixture);
        let secret = fixture.outside().join("secret/deploy.sh");
        program_at(&secret);
        let named = fixture.outside().join("links/tool");
        std::fs::create_dir_all(named.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(&secret, &named).unwrap();

        assert_eq!(grants_of(&spec, &named, &secret), FLIPS);
    }

    /// Returns whether the file system that holds `dir`, which exists,
    /// matches names without regard to case, as macOS volumes do by
    /// default.
    #[cfg(target_os = "macos")]
    fn ignores_case(dir: &Path) -> bool {
        let upper = dir.with_file_name(dir.file_name().unwrap().to_string_lossy().to_uppercase());
        upper != dir && upper.exists()
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_program_spelled_in_another_case_through_a_link_inside_a_writable_path_gets_no_grant() {
        let fixture = Fixture::new();
        let mut spec = spec(&fixture);
        let writable = fixture.checkout().join("node_modules");
        spec.write.insert(writable.clone());
        let tool = fixture.outside().join("bin/tool");
        program_at(&tool);
        let link = writable.join(".bin/tool");
        std::fs::create_dir_all(link.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(&tool, &link).unwrap();
        if !ignores_case(&writable) {
            return;
        }
        let mut before = spec.clone();
        before.program = None;

        grant_program(&mut spec, "NODE_MODULES/.bin/tool", &fixture.checkout()).unwrap();
        grant_program(&mut spec, "Node_Modules/.BIN/tool", &fixture.checkout()).unwrap();

        assert_eq!(spec, before);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_program_spelled_in_another_case_through_a_link_outside_every_writable_path_is_granted_with_the_links_on_disk_case()
     {
        let fixture = Fixture::new();
        let mut spec = spec(&fixture);
        spec.write.insert(fixture.checkout().join("node_modules"));
        let tool = fixture.outside().join("bin/tool");
        program_at(&tool);
        let link = fixture.checkout().join("bin/tool");
        std::fs::create_dir_all(link.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(&tool, &link).unwrap();
        if !ignores_case(link.parent().unwrap()) {
            return;
        }

        grant_program(&mut spec, "BIN/tool", &fixture.checkout()).unwrap();

        assert_eq!(spec.program, Some(tool.clone()));
        assert!(spec.read.contains(&tool), "{:?}", spec.read);
        assert!(spec.metadata.contains(&link), "{:?}", spec.metadata);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_link_inside_a_protected_path_spelled_in_another_case_is_refused() {
        let fixture = Fixture::new();
        let mut spec = spec(&fixture);
        let tool = fixture.outside().join("bin/tool");
        program_at(&tool);
        let ssh = fixture.home().join(".ssh");
        let link = ssh.join("tool");
        std::os::unix::fs::symlink(&tool, &link).unwrap();
        if !ignores_case(&ssh) {
            return;
        }
        let before = spec.clone();
        let spelled = fixture.home().join(".SSH/tool");

        let refused = grant_program(&mut spec, spelled.to_str().unwrap(), Path::new("/"));

        assert_eq!(
            refused,
            Err(SandboxError::Protected {
                allowed: link,
                protected: ssh,
            })
        );
        assert_eq!(spec.read, before.read);
        assert_eq!(spec.metadata, before.metadata);
    }
}

/// The launcher's check of the program that a spec names for it to exec.
#[expect(
    clippy::disallowed_methods,
    reason = "the tests write the programs and links that the launcher checks"
)]
mod launched_program {
    use std::collections::BTreeSet;

    use super::{Fixture, SandboxError, sh, verify};

    #[test]
    fn the_launcher_admits_a_program_that_is_a_granted_regular_file_with_no_link_on_its_path() {
        let fixture = Fixture::new();
        let api = fixture.app(sh("true"), 41_000);
        let mut spec = fixture.spec_of(&api, "/usr/bin", BTreeSet::new()).unwrap();
        let tool = fixture.outside().join("tool");
        std::fs::create_dir_all(fixture.outside()).unwrap();
        std::fs::write(&tool, "").unwrap();
        spec.read.insert(tool.clone());
        spec.program = Some(tool);

        assert_eq!(verify(&spec), Ok(()));
    }

    #[test]
    fn the_launcher_refuses_a_program_that_the_spec_does_not_grant_or_that_is_no_regular_file_or_that_a_link_moved()
     {
        let fixture = Fixture::new();
        let api = fixture.app(sh("true"), 41_000);
        let spec = fixture.spec_of(&api, "/usr/bin", BTreeSet::new()).unwrap();
        std::fs::create_dir_all(fixture.outside()).unwrap();
        let ungranted = fixture.outside().join("ungranted");
        std::fs::write(&ungranted, "").unwrap();
        let dir = fixture.outside().join("dir");
        std::fs::create_dir_all(&dir).unwrap();
        let target = fixture.outside().join("target");
        std::fs::write(&target, "").unwrap();
        let moved = fixture.outside().join("moved");
        std::os::unix::fs::symlink(&target, &moved).unwrap();
        let with = |program: &std::path::Path, granted: bool| {
            let mut spec = spec.clone();
            if granted {
                spec.read.insert(program.to_path_buf());
            }
            spec.program = Some(program.to_path_buf());
            spec
        };

        let ungranted_result = verify(&with(&ungranted, false));
        let dir_result = verify(&with(&dir, true));
        let moved_result = verify(&with(&moved, true));

        assert!(
            matches!(&ungranted_result, Err(SandboxError::Unusable { path, .. }) if *path == ungranted),
            "{ungranted_result:?}"
        );
        assert!(
            matches!(&dir_result, Err(SandboxError::Unusable { path, .. }) if *path == dir),
            "{dir_result:?}"
        );
        assert!(
            matches!(&moved_result, Err(SandboxError::Moved { path, now }) if *path == moved && *now == target),
            "{moved_result:?}"
        );
    }
}

/// The program that a keeper's spec names for the launcher to exec.
#[expect(
    clippy::disallowed_methods,
    reason = "the tests write the programs and links that a keeper's spec names"
)]
mod keeper_program {
    use std::collections::BTreeSet;
    use std::os::unix::fs::PermissionsExt as _;
    use std::path::Path;

    use super::{Fixture, SandboxError, sh};

    /// Writes an executable script at `path`, creating its directory.
    fn program_at(path: &Path) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "#!/bin/sh\necho ran\n").unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[test]
    fn a_keepers_spec_names_the_file_its_absolute_program_resolves_to_and_its_launch_digest_leaves_it_out()
     {
        let fixture = Fixture::new();
        let tool = fixture.outside().join("bin/tool");
        program_at(&tool);
        let link = fixture.outside().join("tool");
        std::os::unix::fs::symlink(&tool, &link).unwrap();
        let api = fixture.app(vec![link.display().to_string()], 41_000);

        let spec = fixture.spec_of(&api, "/usr/bin", BTreeSet::new()).unwrap();

        assert_eq!(spec.program.as_ref(), Some(&tool));
        assert!(spec.read.contains(&tool));
        let mut unnamed = spec.clone();
        unnamed.program = None;
        assert_eq!(spec.launch_digest(), unnamed.launch_digest());
    }

    #[test]
    fn a_keepers_program_reached_through_a_link_inside_a_writable_path_is_granted_neither_to_the_keeper_nor_to_its_execs()
     {
        let fixture = Fixture::new();
        let secret = fixture.outside().join("secret.txt");
        std::fs::create_dir_all(secret.parent().unwrap()).unwrap();
        std::fs::write(&secret, "TOPSECRET").unwrap();
        let python = fixture.checkout().join(".venv/bin/python");
        std::fs::create_dir_all(python.parent().unwrap()).unwrap();
        // The sandboxed unit, which may write .venv, points its interpreter
        // at a file it wants to read.
        std::os::unix::fs::symlink(&secret, &python).unwrap();
        let mut api = fixture.app(vec![python.display().to_string()], 41_000);
        api.permissions
            .as_mut()
            .unwrap()
            .write
            .insert(".venv".into());

        let spec = fixture
            .spec_of(&api, "/usr/bin:/bin", BTreeSet::new())
            .unwrap();
        let mut exec_spec = spec.clone();
        super::grant_program(&mut exec_spec, "./evil.sh", &fixture.checkout()).unwrap();

        assert_eq!(spec.program, None);
        assert!(!spec.read.contains(&secret), "{:?}", spec.read);
        assert!(!exec_spec.read.contains(&secret), "{:?}", exec_spec.read);
    }

    #[test]
    fn a_keepers_program_reached_through_a_link_inside_a_protected_path_is_refused() {
        let fixture = Fixture::new();
        let tool = fixture.outside().join("bin/tool");
        std::fs::create_dir_all(tool.parent().unwrap()).unwrap();
        std::fs::write(&tool, "").unwrap();
        let link = fixture.home().join(".ssh/tool");
        std::os::unix::fs::symlink(&tool, &link).unwrap();
        let api = fixture.app(vec![link.display().to_string()], 41_000);

        let refused = fixture.spec_of(&api, "/usr/bin", BTreeSet::new());

        assert_eq!(
            refused,
            Err(SandboxError::Protected {
                allowed: link,
                protected: fixture.home().join(".ssh"),
            })
        );
    }

    #[test]
    fn a_keepers_program_that_is_a_directory_is_not_granted_while_a_regular_file_is() {
        let fixture = Fixture::new();
        let dir = fixture.outside().join("bin");
        let tool = dir.join("tool");
        program_at(&tool);
        let of_dir = fixture.app(vec![dir.display().to_string()], 41_000);
        let of_file = fixture.app(vec![tool.display().to_string()], 41_000);

        let dir_spec = fixture
            .spec_of(&of_dir, "/usr/bin", BTreeSet::new())
            .unwrap();
        let file_spec = fixture
            .spec_of(&of_file, "/usr/bin", BTreeSet::new())
            .unwrap();

        assert_eq!(dir_spec.program, None);
        assert!(!dir_spec.read.contains(&dir), "{:?}", dir_spec.read);
        assert_eq!(file_spec.program.as_ref(), Some(&tool));
        assert!(file_spec.read.contains(&tool), "{:?}", file_spec.read);
    }

    #[test]
    fn a_keepers_program_that_no_one_may_execute_is_granted_neither_to_the_keeper_nor_to_its_execs()
    {
        let fixture = Fixture::new();
        let secret = fixture.outside().join("secret.txt");
        std::fs::create_dir_all(secret.parent().unwrap()).unwrap();
        std::fs::write(&secret, "TOPSECRET").unwrap();
        std::fs::set_permissions(&secret, std::fs::Permissions::from_mode(0o644)).unwrap();
        let api = fixture.app(vec![secret.display().to_string()], 41_000);

        let spec = fixture
            .spec_of(&api, "/usr/bin:/bin", BTreeSet::new())
            .unwrap();
        let mut exec_spec = spec.clone();
        super::grant_program(&mut exec_spec, "./evil.sh", &fixture.checkout()).unwrap();

        assert_eq!(spec.program, None);
        assert!(!spec.read.contains(&secret), "{:?}", spec.read);
        assert!(!exec_spec.read.contains(&secret), "{:?}", exec_spec.read);
    }

    #[test]
    fn a_keepers_program_that_its_owner_may_execute_is_granted() {
        let fixture = Fixture::new();
        let tool = fixture.outside().join("tool");
        program_at(&tool);
        std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o700)).unwrap();
        let api = fixture.app(vec![tool.display().to_string()], 41_000);

        let spec = fixture
            .spec_of(&api, "/usr/bin:/bin", BTreeSet::new())
            .unwrap();

        assert_eq!(spec.program.as_ref(), Some(&tool));
        assert!(spec.read.contains(&tool), "{:?}", spec.read);
    }

    #[test]
    fn a_keepers_regular_program_inside_a_writable_path_gets_no_read_grant_of_its_own() {
        let fixture = Fixture::new();
        let server = fixture.checkout().join("target/debug/server");
        program_at(&server);
        let mut api = fixture.app(vec![server.display().to_string()], 41_000);
        api.permissions
            .as_mut()
            .unwrap()
            .write
            .insert("target".into());

        let spec = fixture
            .spec_of(&api, "/usr/bin:/bin", BTreeSet::new())
            .unwrap();

        assert_eq!(spec.program, None);
        assert!(!spec.read.contains(&server), "{:?}", spec.read);
        assert!(spec.write.contains(&fixture.checkout().join("target")));
    }

    #[test]
    fn a_keepers_regular_program_outside_every_writable_path_is_granted() {
        let fixture = Fixture::new();
        let server = fixture.checkout().join("bin/server");
        program_at(&server);
        let mut api = fixture.app(vec![server.display().to_string()], 41_000);
        api.permissions
            .as_mut()
            .unwrap()
            .write
            .insert("target".into());

        let spec = fixture
            .spec_of(&api, "/usr/bin:/bin", BTreeSet::new())
            .unwrap();

        assert_eq!(spec.program.as_ref(), Some(&server));
        assert!(spec.read.contains(&server), "{:?}", spec.read);
    }

    #[test]
    fn a_keepers_spec_names_no_program_for_a_bare_program_name() {
        let fixture = Fixture::new();
        let mut api = fixture.app(sh("true"), 41_000);
        api.processes[0].run[0] = "sh".to_owned();

        let spec = fixture.spec_of(&api, "/usr/bin", BTreeSet::new()).unwrap();

        assert_eq!(spec.program, None);
    }
}

#[cfg(all(feature = "sandbox", target_os = "macos"))]
#[expect(
    clippy::disallowed_methods,
    reason = "the tests read the files and directories that they and the code under test write, and connect to ports that they or the code under test listen on"
)]
#[expect(
    clippy::disallowed_macros,
    reason = "the tests print on standard output what a probe saw or why they skip, which the test runner or a parent test reads"
)]
mod seatbelt {
    use std::collections::BTreeSet;
    use std::io::Read as _;
    use std::net::TcpListener;
    use std::os::unix::net::UnixListener;
    use std::path::PathBuf;
    use std::process::{Command, Stdio};

    use nono::NetworkMode;

    use super::{Fixture, sh};
    use crate::sandbox::seatbelt::rules;
    use crate::sandbox::{capabilities, launcher_command};

    #[test]
    fn the_capability_set_blocks_the_network_and_dns_and_reads_the_checkout() {
        let fixture = Fixture::new();
        let api = fixture.app(sh("true"), 41_000);
        let spec = fixture
            .spec_of(&api, "/usr/bin", BTreeSet::from([41_005]))
            .unwrap();

        let caps = capabilities(&spec).unwrap();

        assert_eq!(caps.network_mode(), &NetworkMode::Blocked);
        assert!(!caps.dns_enabled());
        assert!(caps.localhost_ports().is_empty());
        assert!(
            caps.fs_capabilities()
                .iter()
                .any(|cap| cap.resolved == fixture.checkout()
                    && cap.access == nono::AccessMode::Read)
        );
        assert_eq!(caps.platform_rules(), rules(&spec).as_slice());
    }

    /// Returns the per-user temporary directory, which holds the socket of
    /// starmap's agent.
    fn user_temp_dir() -> PathBuf {
        #[expect(
            clippy::disallowed_methods,
            reason = "the test asks getconf for the per-user temporary directory"
        )]
        let output = Command::new("/usr/bin/getconf")
            .arg("DARWIN_USER_TEMP_DIR")
            .output()
            .unwrap();
        PathBuf::from(String::from_utf8(output.stdout).unwrap().trim())
    }

    /// Runs `script` with `/bin/sh` under the sandbox of the fixture's app,
    /// which may listen on `port` and connect to `connect`, and returns its
    /// standard output and exit status.
    fn sandboxed(fixture: &Fixture, script: &str, port: u16, connect: u16) -> (String, i32) {
        let api = fixture.app(sh(script), port);
        let spec = fixture
            .spec_of(&api, "/usr/bin:/bin", BTreeSet::from([connect]))
            .unwrap();
        let mut command = launcher_command(&spec, &sh(script)).unwrap();
        command
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("TMPDIR", &spec.tmp)
            .current_dir(fixture.checkout())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());
        #[expect(
            clippy::disallowed_methods,
            reason = "the test starts this test binary as the launcher"
        )]
        let mut child = command.spawn().unwrap();
        let mut output = String::new();
        child
            .stdout
            .take()
            .unwrap()
            .read_to_string(&mut output)
            .unwrap();
        let status = child.wait().unwrap();
        (output, status.code().unwrap_or(-1))
    }

    #[test]
    fn a_sandboxed_app_can_stat_the_git_configuration_but_never_read_it_or_list_a_protected_directory()
     {
        let fixture = Fixture::new();
        std::fs::create_dir_all(fixture.home().join(".config/git")).unwrap();
        #[expect(
            clippy::disallowed_methods,
            reason = "the test writes the protected files that the sandbox may stat"
        )]
        {
            std::fs::write(fixture.home().join(".gitconfig"), "[user]\n").unwrap();
            std::fs::write(fixture.home().join(".config/git/config"), "[user]\n").unwrap();
            std::fs::write(fixture.home().join(".cargo/config.toml"), "[net]\n").unwrap();
            std::fs::write(fixture.home().join(".ssh/id_ed25519"), "key").unwrap();
        }
        let script = format!(
            r#"
            check() {{ if "$@" >/dev/null 2>&1; then echo "$case=allowed"; else echo "$case=denied"; fi; }}
            case=stat-gitconfig check stat "{home}/.gitconfig"
            case=read-gitconfig check cat "{home}/.gitconfig"
            case=stat-xdg check stat "{home}/.config/git/config"
            case=read-xdg check cat "{home}/.config/git/config"
            case=list-xdg check ls "{home}/.config/git"
            case=stat-cargo-config check stat "{home}/.cargo/config.toml"
            case=list-ssh check ls "{home}/.ssh"
            case=stat-ssh-key check stat "{home}/.ssh/id_ed25519"
            case=read-ssh-key check cat "{home}/.ssh/id_ed25519"
            "#,
            home = fixture.home().display(),
        );

        let (output, _) = sandboxed(&fixture, &script, 41_000, 41_005);

        // cargo stops when it can stat but not read `~/.cargo/config.toml`,
        // so only the git configuration keeps its metadata.
        for (case, expected) in [
            ("stat-gitconfig", "allowed"),
            ("read-gitconfig", "denied"),
            ("stat-xdg", "allowed"),
            ("read-xdg", "denied"),
            ("list-xdg", "denied"),
            ("stat-cargo-config", "denied"),
            ("list-ssh", "denied"),
            ("stat-ssh-key", "denied"),
            ("read-ssh-key", "denied"),
        ] {
            assert_eq!(outcome(&output, case), expected, "{case}: {output}");
        }
    }

    /// Returns the label of the launchd job that the sandboxed case tries
    /// to submit, which names this test process.
    fn launchd_label() -> String {
        format!("dev.crumbkit.phase-sandbox-test.{}", std::process::id())
    }

    /// Returns the value of `case` in `output`, a line `case=value`.
    fn outcome<'a>(output: &'a str, case: &str) -> &'a str {
        output
            .lines()
            .find_map(|line| line.strip_prefix(&format!("{case}=")))
            .unwrap_or_else(|| panic!("no {case} in {output}"))
    }

    #[test]
    fn a_sandboxed_app_reads_its_checkout_writes_its_state_and_is_denied_everything_else() {
        let fixture = Fixture::new();
        let dependency = TcpListener::bind("127.0.0.1:0").unwrap();
        let other = TcpListener::bind("127.0.0.1:0").unwrap();
        let free = TcpListener::bind("127.0.0.1:0").unwrap();
        let own = free.local_addr().unwrap().port();
        drop(free);
        // The dependency also listens on ::1 at its port when this machine
        // has an IPv6 loopback address, as a dev server such as Vite does.
        let dependency_ipv6 =
            TcpListener::bind(("::1", dependency.local_addr().unwrap().port())).ok();
        let agent_dir = tempfile::Builder::new()
            .prefix("phase-agent-")
            .tempdir_in(user_temp_dir())
            .unwrap();
        let socket = agent_dir.path().join("agent.sock");
        let _agent = UnixListener::bind(&socket).unwrap();
        std::fs::create_dir_all(fixture.outside()).unwrap();
        let script = format!(
            r#"
            check() {{ if "$@" >/dev/null 2>&1; then echo "$case=allowed"; else echo "$case=denied"; fi; }}
            case=read-checkout check cat README
            case=write-state check sh -c 'echo x > "$TMPDIR/../state/file"'
            case=write-tmp check sh -c 'echo x > "$TMPDIR/file"'
            case=write-checkout check sh -c 'echo x > README.new'
            case=write-outside check sh -c 'echo x > "{outside}/file"'
            case=read-manifest check cat ../mxv.toml
            case=read-ssh check ls "{home}/.ssh"
            case=read-credentials check cat "{home}/.cargo/credentials.toml"
            case=agent-socket check /usr/bin/perl -MIO::Socket::UNIX -e 'IO::Socket::UNIX->new(Peer => shift) or exit 1' "{socket}"
            case=perl-runs check /usr/bin/perl -e 1
            case=connect-dependency check nc -z -w 2 127.0.0.1 {dependency}
            case=connect-dependency-by-name check nc -z -w 2 localhost {dependency}
            case=connect-dependency-ipv6 check nc -z -w 2 ::1 {dependency}
            case=connect-other check nc -z -w 2 127.0.0.1 {other}
            case=listen-other check nc -l 127.0.0.1 {other_port}
            listens() {{ nc -l "$1" {own} 2>/dev/null & listener=$!; sleep 1; if kill -0 $listener 2>/dev/null; then echo "$case=allowed"; kill $listener; wait $listener 2>/dev/null; else echo "$case=denied"; fi; }}
            case=listen-own listens 127.0.0.1
            case=listen-own-ipv6 listens ::1
            case=listen-own-every-address listens 0.0.0.0
            if /usr/bin/perl -MIO::Socket::INET -e 'IO::Socket::INET->new(PeerAddr => shift, Timeout => 2) or print "$!"' 192.0.2.1:{dependency} | grep -q 'not permitted'; then echo connect-dependency-port-elsewhere=denied; else echo connect-dependency-port-elsewhere=allowed; fi
            limited() {{ /usr/bin/perl -e 'alarm 5; exec @ARGV' "$@"; }}
            case=open-app check limited /usr/bin/open -g -j -a Finder
            case=apple-event check limited /usr/bin/osascript -e 'tell application "Finder" to get name'
            case=launchctl-submit check limited /bin/launchctl submit -l {label} -- /usr/bin/true
            case=pasteboard check limited sh -c '/usr/bin/pbpaste 2>&1 >/dev/null | grep -q . && exit 1; /usr/bin/pbpaste >/dev/null'
            case=keeper-environment check limited sh -c '/bin/ps -E -o command= -p $PPID | grep -q PATH='
            "#,
            outside = fixture.outside().display(),
            home = fixture.home().display(),
            socket = socket.display(),
            dependency = dependency.local_addr().unwrap().port(),
            other = other.local_addr().unwrap().port(),
            other_port = own + 1,
            label = launchd_label(),
        );

        let (output, _) = sandboxed(
            &fixture,
            &script,
            own,
            dependency.local_addr().unwrap().port(),
        );
        // A job that a sandboxed `launchctl submit` managed to submit would
        // keep running, so the test removes it either way.
        #[expect(
            clippy::disallowed_methods,
            reason = "the test removes the launchd job that the sandboxed case tried to submit"
        )]
        let _removed = Command::new("/bin/launchctl")
            .args(["remove", &launchd_label()])
            .stderr(Stdio::null())
            .status();

        for (case, expected) in [
            ("read-checkout", "allowed"),
            ("write-state", "allowed"),
            ("write-tmp", "allowed"),
            ("write-checkout", "denied"),
            ("write-outside", "denied"),
            ("read-manifest", "denied"),
            ("read-ssh", "denied"),
            ("read-credentials", "denied"),
            ("perl-runs", "allowed"),
            ("agent-socket", "denied"),
            ("connect-dependency", "allowed"),
            ("connect-other", "denied"),
            ("listen-other", "denied"),
            ("listen-own", "allowed"),
            // Seatbelt restricts a bind by port and never by address, so
            // the app may bind its own port on every address. The inbound
            // rule admits only peers on this machine.
            ("listen-own-every-address", "allowed"),
            ("connect-dependency-port-elsewhere", "denied"),
            ("open-app", "denied"),
            ("apple-event", "denied"),
            ("launchctl-submit", "denied"),
            ("pasteboard", "denied"),
            ("keeper-environment", "denied"),
        ] {
            assert_eq!(outcome(&output, case), expected, "{case} in {output}");
        }
        // Seatbelt's `localhost` in a port rule covers ::1 as well as
        // 127.0.0.1, so an app may listen on its own port on ::1 and reach
        // a dependency that listens only there.
        if dependency_ipv6.is_some() {
            for case in ["connect-dependency-ipv6", "listen-own-ipv6"] {
                assert_eq!(outcome(&output, case), "allowed", "{case} in {output}");
            }
        }
        assert!(!fixture.outside().join("file").exists());
        // DNS is blocked, so whether `localhost` resolves depends on the
        // resolver reading /etc/hosts itself, which the eval records.
        println!(
            "connect-dependency-by-name={}",
            outcome(&output, "connect-dependency-by-name")
        );
    }

    /// Returns this machine's address on `en0`, or `None` when it has none.
    fn en0_address() -> Option<String> {
        #[expect(
            clippy::disallowed_methods,
            reason = "the test asks ipconfig for the machine's address on en0"
        )]
        let output = Command::new("/usr/sbin/ipconfig")
            .args(["getifaddr", "en0"])
            .output()
            .ok()?;
        let address = String::from_utf8(output.stdout).ok()?.trim().to_owned();
        (!address.is_empty()).then_some(address)
    }

    /// Records what [`crate::sandbox::SEATBELT_PARTIAL`] says: Seatbelt's
    /// `localhost` matches every address of this machine, so a sandboxed
    /// process that listens on its port on every address accepts a peer
    /// that connects to the machine's address on `en0`. When Seatbelt
    /// refuses that peer, this test fails, and `status` can stop calling
    /// Seatbelt partial.
    #[test]
    fn a_sandboxed_listener_on_every_address_accepts_a_peer_on_this_machines_en0_address() {
        let Some(address) = en0_address() else {
            return;
        };
        let fixture = Fixture::new();
        let free = TcpListener::bind("127.0.0.1:0").unwrap();
        let own = free.local_addr().unwrap().port();
        drop(free);
        let script = format!(
            r#"/usr/bin/perl -MIO::Socket::INET -e '$s = IO::Socket::INET->new(LocalAddr => "0.0.0.0", LocalPort => {own}, Listen => 5, ReuseAddr => 1) or die "bind: $!"; $SIG{{ALRM}} = sub {{ exit 0 }}; alarm 6; while ($c = $s->accept) {{ print "accepted ", $c->peerhost, "\n"; }}'"#
        );
        let peer = std::thread::spawn(move || {
            crate::clock::pause(std::time::Duration::from_millis(1500));
            let reached = std::net::TcpStream::connect_timeout(
                &format!("{address}:{own}").parse().unwrap(),
                std::time::Duration::from_secs(2),
            )
            .is_ok();
            (address, reached)
        });

        let (output, _) = sandboxed(&fixture, &script, own, 1);

        let (address, reached) = peer.join().unwrap();
        assert!(reached, "{output}");
        assert!(output.contains(&format!("accepted {address}")), "{output}");
    }

    /// Runs `script` under a sandbox built from this machine's own `HOME`
    /// and `PATH`, with the checkout's `target` writable, and returns its
    /// output and exit status.
    fn with_real_toolchains(fixture: &Fixture, script: &str) -> (String, i32) {
        let mut command = real_toolchains_command(fixture, &sh(script));
        #[expect(
            clippy::disallowed_methods,
            reason = "the test starts this test binary as the launcher"
        )]
        let output = command.output().unwrap();
        (
            format!(
                "{}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            ),
            output.status.code().unwrap_or(-1),
        )
    }

    /// Returns the launcher command that runs `run` under the sandbox of
    /// an app with this machine's real `HOME` and `PATH`, with the
    /// checkout's `target` writable, as [`with_real_toolchains`] does.
    fn real_toolchains_command(fixture: &Fixture, run: &[String]) -> Command {
        let mut api = fixture.app(run.to_vec(), 41_000);
        api.permissions.as_mut().unwrap().write = ["target".to_owned()].into();
        #[expect(
            clippy::disallowed_methods,
            reason = "the smoke test runs this machine's real toolchains"
        )]
        let (home, path) = (
            PathBuf::from(std::env::var("HOME").unwrap()),
            std::env::var("PATH").unwrap(),
        );
        let id = crate::record::testing::workspace();
        let state = fixture.state();
        let paths = fixture.workspace_paths();
        let context = crate::sandbox::Context {
            state_dir: &state,
            workspace: &id,
            workspace_paths: &paths,
            path: Some(&path),
            home: Some(&home),
            writes: &BTreeSet::new(),
            protected: &[],
            connect: BTreeSet::new(),
            launcher: super::test_launcher(),
        };
        let spec = crate::sandbox::spec(
            &api,
            &api.processes[0],
            api.permissions.as_ref().unwrap(),
            &context,
        )
        .unwrap();
        let mut command = launcher_command(&spec, run).unwrap();
        command
            .env_clear()
            .env("PATH", &path)
            .env("HOME", &home)
            .env("CARGO_TARGET_DIR", fixture.checkout().join("target"))
            .current_dir(fixture.checkout())
            .stdin(Stdio::null());
        crate::sandbox::sandboxed_environment(&mut command, &spec.tmp);
        command
    }

    /// The variable that makes
    /// [`the_native_roots_probe_prints_the_roots_it_loads_only_when_a_test_starts_it`]
    /// load the trusted
    /// roots, which it does only when a test starts it under the sandbox.
    const NATIVE_ROOTS_PROBE: &str = "PHASE_TEST_NATIVE_ROOTS_PROBE";

    /// Loads the system's trusted roots as rustls-native-certs does for
    /// the AWS SDK, and prints how many it found, when the test
    /// [`a_sandboxed_process_loads_the_systems_trusted_roots_with_rustls_native_certs`]
    /// starts this test binary under the sandbox. Otherwise it does
    /// nothing.
    #[test]
    fn the_native_roots_probe_prints_the_roots_it_loads_only_when_a_test_starts_it() {
        #[expect(
            clippy::disallowed_methods,
            reason = "the probe runs only when the test that starts it sets the variable"
        )]
        if std::env::var_os(NATIVE_ROOTS_PROBE).is_none() {
            return;
        }
        let roots = rustls_native_certs::load_native_certs();
        println!("roots={} errors={}", roots.certs.len(), roots.errors.len());
    }

    #[test]
    fn a_sandboxed_process_loads_the_systems_trusted_roots_with_rustls_native_certs() {
        let fixture = Fixture::new();
        let probe = vec![
            std::env::current_exe()
                .unwrap()
                .to_string_lossy()
                .into_owned(),
            "--exact".to_owned(),
            "--nocapture".to_owned(),
            "sandbox::tests::seatbelt::the_native_roots_probe_prints_the_roots_it_loads_only_when_a_test_starts_it".to_owned(),
        ];
        let mut command = real_toolchains_command(&fixture, &probe);
        command.env(NATIVE_ROOTS_PROBE, "1");

        #[expect(
            clippy::disallowed_methods,
            reason = "the test starts this test binary as the launcher"
        )]
        let output = command.output().unwrap();

        let stdout = String::from_utf8_lossy(&output.stdout);
        let found = stdout
            .lines()
            .find_map(|line| line.split_once("roots=").map(|(_, found)| found))
            .unwrap_or_else(|| {
                panic!(
                    "the probe printed no roots: {stdout}{}",
                    String::from_utf8_lossy(&output.stderr)
                )
            });
        let (count, errors) = found.split_once(" errors=").unwrap();
        assert!(count.parse::<usize>().unwrap() > 0, "{stdout}");
        assert_eq!(errors, "0", "{stdout}");
    }

    #[test]
    fn node_reports_its_version_under_the_sandbox_when_its_output_is_a_log_the_app_may_not_read() {
        if !on_path("node") {
            println!("node=absent");
            return;
        }
        let fixture = Fixture::new();
        // The keeper writes an app's output to a log in phase's state
        // directory, which the sandbox denies, and node stops when it
        // cannot stat its own standard output.
        let logs = fixture.state().join("logs");
        std::fs::create_dir_all(&logs).unwrap();
        let log = logs.join("api.server.log");
        #[expect(
            clippy::disallowed_methods,
            reason = "the test opens the log that the sandboxed node writes, as a keeper does"
        )]
        let file = std::fs::File::create(&log).unwrap();
        let mut command = real_toolchains_command(&fixture, &sh("node --version"));
        command.stdout(file.try_clone().unwrap()).stderr(file);

        #[expect(
            clippy::disallowed_methods,
            reason = "the test starts this test binary as the launcher"
        )]
        let status = command.status().unwrap();

        let written = std::fs::read_to_string(&log).unwrap();
        assert!(status.success(), "{status}: {written}");
        // The launcher, which is this test binary, writes its own lines to
        // the log before it becomes node.
        assert!(
            written.lines().any(|line| line
                .strip_prefix('v')
                .is_some_and(|version| version.starts_with(|first: char| first.is_ascii_digit()))),
            "{written}"
        );
    }

    #[test]
    fn a_sandboxed_app_reads_a_homebrew_openssl_configuration_but_never_its_private_keys() {
        // The second prefix lies inside a denied path, as `/usr/local/etc`
        // is denied when Homebrew lives at `/usr/local`, so the profile
        // allows its OpenSSL grants again after the deny.
        for etc_denied in [false, true] {
            let fixture = Fixture::new();
            let prefix = super::homebrew_prefix_in(&fixture.outside());
            let dir = prefix.join("etc/openssl@3");
            let script = format!(
                r#"
                check() {{ if "$@" >/dev/null 2>&1; then echo "$case=allowed"; else echo "$case=denied"; fi; }}
                case=config check cat "{dir}/openssl.cnf"
                case=bundle check cat "{dir}/cert.pem"
                case=certs check ls "{dir}/certs"
                case=gitconfig check cat "{prefix}/etc/gitconfig"
                case=key check cat "{dir}/private/key.pem"
                case=list check ls "{dir}/private"
                case=other check ls "{prefix}/etc/other"
                "#,
                dir = dir.display(),
                prefix = prefix.display(),
            );
            let api = fixture.app(sh(&script), 41_000);
            let mut spec = fixture
                .spec_of(&api, "/usr/bin:/bin", BTreeSet::new())
                .unwrap();
            // The spec reads the prefix's grants and denies its OpenSSL
            // directories' `private`, as `spec` does for a prefix on `PATH`.
            crate::sandbox::add_toolchain(
                &mut spec.read,
                &mut spec.read_only,
                &mut spec.metadata,
                &crate::sandbox::homebrew_read(&prefix),
                &super::unlimited(&BTreeSet::new()),
            );
            let deny = crate::sandbox::homebrew_deny(&prefix);
            spec.deny
                .extend(deny.iter().map(|path| crate::sandbox::canonical(path)));
            if etc_denied {
                spec.deny
                    .insert(crate::sandbox::canonical(&prefix.join("etc")));
            }
            let mut command = launcher_command(&spec, &sh(&script)).unwrap();
            command
                .env_clear()
                .env("PATH", "/usr/bin:/bin")
                .env("TMPDIR", &spec.tmp)
                .current_dir(fixture.checkout())
                .stdin(Stdio::null());
            #[expect(
                clippy::disallowed_methods,
                reason = "the test starts this test binary as the launcher"
            )]
            let output = command.output().unwrap();
            let output = format!(
                "{}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );

            for (case, expected) in [
                ("config", "allowed"),
                ("bundle", "allowed"),
                ("certs", "allowed"),
                ("gitconfig", "allowed"),
                ("key", "denied"),
                ("list", "denied"),
                ("other", "denied"),
            ] {
                assert_eq!(
                    outcome(&output, case),
                    expected,
                    "{case} with etc denied {etc_denied}: {output}"
                );
            }
        }
    }

    /// Runs `program` with `args` outside the sandbox in `dir`, with only
    /// `HOME` and `PATH` set, and panics with its output when it fails.
    fn outside(
        program: &str,
        args: &[&str],
        dir: &std::path::Path,
        home: &std::path::Path,
        path: &str,
    ) {
        #[expect(
            clippy::disallowed_methods,
            reason = "the test prepares, outside the sandbox, what the sandboxed process reads"
        )]
        let output = Command::new(program)
            .args(args)
            .current_dir(dir)
            .env_clear()
            .env("HOME", home)
            .env("PATH", path)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{program} {args:?}: {}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    /// Returns the sysroot of the Rust toolchain that this machine's
    /// `rustc` names, whose `bin` holds its `cargo` and `rustc`.
    fn rust_sysroot() -> PathBuf {
        #[expect(
            clippy::disallowed_methods,
            reason = "the test asks rustc where the real toolchain lies"
        )]
        let output = Command::new("rustc")
            .args(["--print", "sysroot"])
            .output()
            .unwrap();
        PathBuf::from(String::from_utf8(output.stdout).unwrap().trim())
    }

    /// Records why a protected path keeps its metadata: libgit2 stats
    /// `~/.gitconfig` before it opens a repository, and when the stat
    /// fails it treats a git dependency that cargo fetched as unusable and
    /// tries to delete it, which the sandbox refuses, so cargo exits 101.
    #[test]
    fn cargo_reads_a_git_dependency_fetched_outside_the_sandbox_while_gitconfig_is_protected() {
        let fixture = Fixture::new();
        let home = fixture.home();
        let sysroot = rust_sysroot();
        let bin = sysroot.join("bin");
        let outside_path = format!("{}:/usr/bin:/bin", bin.display());
        let dependency = fixture.outside().join("dep");
        std::fs::create_dir_all(dependency.join("src")).unwrap();
        std::fs::create_dir_all(fixture.checkout().join("src")).unwrap();
        #[expect(
            clippy::disallowed_methods,
            reason = "the test writes the crate, its git dependency and the protected gitconfig"
        )]
        {
            std::fs::write(home.join(".gitconfig"), "[user]\n\tname = phase\n").unwrap();
            std::fs::write(
                dependency.join("Cargo.toml"),
                "[package]\nname = \"dep\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
            )
            .unwrap();
            std::fs::write(dependency.join("src/lib.rs"), "pub fn two() -> u8 { 2 }\n").unwrap();
            std::fs::write(
                fixture.checkout().join("Cargo.toml"),
                format!(
                    "[package]\nname = \"smoke\"\nversion = \"0.0.0\"\nedition = \"2021\"\n\n[dependencies]\ndep = {{ git = \"file://{}\" }}\n\n[workspace]\n",
                    dependency.display()
                ),
            )
            .unwrap();
            std::fs::write(fixture.checkout().join("src/main.rs"), "fn main() {}\n").unwrap();
        }
        for args in [
            &["init", "-q"][..],
            &["add", "."],
            &[
                "-c",
                "user.email=phase@example.com",
                "commit",
                "-q",
                "-m",
                "dep",
            ],
        ] {
            outside("git", args, &dependency, &home, "/usr/bin:/bin");
        }
        // cargo fetches the dependency into the home's `.cargo/git` and
        // writes the lock file, outside the sandbox.
        outside(
            "cargo",
            &["generate-lockfile"],
            &fixture.checkout(),
            &home,
            &outside_path,
        );

        let script = "cargo metadata --locked --offline --format-version 1 >/dev/null";
        let path = format!("{}:{outside_path}", home.join(".cargo/bin").display());
        let api = fixture.app(sh(script), 41_000);
        let mut spec = fixture.spec_of(&api, &path, BTreeSet::new()).unwrap();
        // The toolchain lies outside the fixture's home, so the spec does
        // not know it as one and grants only its `bin`.
        spec.read.insert(crate::sandbox::canonical(&sysroot));
        let mut command = launcher_command(&spec, &sh(script)).unwrap();
        command
            .env_clear()
            .env("HOME", &home)
            .env("PATH", &path)
            .env("TMPDIR", &spec.tmp)
            .current_dir(fixture.checkout())
            .stdin(Stdio::null());
        #[expect(
            clippy::disallowed_methods,
            reason = "the test starts this test binary as the launcher"
        )]
        let output = command.output().unwrap();

        assert!(
            output.status.success(),
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    #[test]
    fn git_reports_its_version_and_the_status_of_a_checkout_under_the_sandbox() {
        if !on_path("git") {
            return;
        }
        let fixture = Fixture::new();
        #[expect(
            clippy::disallowed_methods,
            reason = "the test reads this machine's real PATH to find git"
        )]
        let path = std::env::var("PATH").unwrap();
        outside(
            "git",
            &["init", "-q"],
            &fixture.checkout(),
            &fixture.home(),
            &path,
        );

        let (output, code) = with_real_toolchains(&fixture, "git --version && git status");

        assert_eq!(code, 0, "{output}");
    }

    /// Reports whether `program` is on this machine's `PATH`.
    #[expect(
        clippy::disallowed_methods,
        reason = "the smoke test looks for this machine's real toolchains"
    )]
    fn on_path(program: &str) -> bool {
        std::env::var("PATH")
            .unwrap_or_default()
            .split(':')
            .any(|dir| std::path::Path::new(dir).join(program).is_file())
    }

    #[test]
    fn xcrun_python_and_node_run_under_the_sandbox_where_they_exist() {
        let fixture = Fixture::new();
        for (program, script) in [
            ("xcrun", "xcrun --show-sdk-path"),
            ("python3", "python3 -c 'print(1 + 1)'"),
            ("node", "node -e 'console.log(1 + 1)'"),
        ] {
            if !on_path(program) {
                println!("{program}=absent");
                continue;
            }
            let (output, code) = with_real_toolchains(&fixture, script);
            println!("{program}={code}: {output}");
            assert_eq!(code, 0, "{program}: {output}");
        }
    }

    #[test]
    fn cargo_builds_a_crate_whose_build_script_compiles_c_under_the_sandbox() {
        if !on_path("cargo") {
            return;
        }
        let fixture = Fixture::new();
        std::fs::create_dir_all(fixture.checkout().join("src")).unwrap();
        #[expect(
            clippy::disallowed_methods,
            reason = "the test writes the crate that the sandboxed cargo builds"
        )]
        {
            std::fs::write(
                fixture.checkout().join("Cargo.toml"),
                "[package]\nname = \"smoke\"\nversion = \"0.0.0\"\nedition = \"2021\"\n\n[workspace]\n",
            )
            .unwrap();
            std::fs::write(
                fixture.checkout().join("build.rs"),
                "fn main() {\n    let out = std::env::var(\"OUT_DIR\").unwrap();\n    let status = std::process::Command::new(\"cc\").args([\"-c\", \"src/hello.c\", \"-o\"]).arg(format!(\"{out}/hello.o\")).status().unwrap();\n    assert!(status.success());\n}\n",
            )
            .unwrap();
            std::fs::write(
                fixture.checkout().join("src/hello.c"),
                "int hello(void) { return 2; }\n",
            )
            .unwrap();
            std::fs::write(fixture.checkout().join("src/main.rs"), "fn main() {}\n").unwrap();
            // The checkout is read-only, so the lock file that cargo would
            // write already exists.
            std::fs::write(
                fixture.checkout().join("Cargo.lock"),
                "# This file is automatically @generated by Cargo.\n# It is not intended for manual editing.\nversion = 4\n\n[[package]]\nname = \"smoke\"\nversion = \"0.0.0\"\n",
            )
            .unwrap();
        }

        // cargo runs with the user's own `~/.cargo`, which the sandbox lets
        // it read and never write, so a sandboxed app cannot poison the
        // registry cache that unsandboxed builds use.
        let (output, code) = with_real_toolchains(
            &fixture,
            r#"cargo build && if touch "$HOME/.cargo/registry/phase-sandbox-probe" 2>/dev/null; then echo registry=writable; exit 1; fi"#,
        );

        assert_eq!(code, 0, "{output}");
    }

    #[test]
    fn the_agent_socket_answers_a_process_outside_the_sandbox() {
        let agent_dir = tempfile::Builder::new()
            .prefix("phase-agent-")
            .tempdir_in(user_temp_dir())
            .unwrap();
        let socket = agent_dir.path().join("agent.sock");
        let _agent = UnixListener::bind(&socket).unwrap();

        #[expect(
            clippy::disallowed_methods,
            reason = "the test connects to the socket without a sandbox, as the control of the sandboxed case"
        )]
        let status = Command::new("/usr/bin/perl")
            .args([
                "-MIO::Socket::UNIX",
                "-e",
                "IO::Socket::UNIX->new(Peer => shift) or exit 1",
            ])
            .arg(&socket)
            .status()
            .unwrap();

        assert!(status.success());
    }

    #[test]
    fn a_launcher_that_cannot_find_the_program_writes_why_and_exits_with_its_status() {
        let fixture = Fixture::new();
        let api = fixture.app(sh("true"), 41_000);
        let mut spec = fixture.spec_of(&api, "/usr/bin", BTreeSet::new()).unwrap();
        // The command names a program of its own, as an `exec`'s does, so
        // the spec names no file for the launcher to exec in its place.
        spec.program = None;
        let mut command = launcher_command(&spec, &["/nonexistent/program".to_owned()]).unwrap();
        command.stdout(Stdio::null()).stderr(Stdio::piped());

        #[expect(
            clippy::disallowed_methods,
            reason = "the test starts this test binary as the launcher"
        )]
        let output = command.output().unwrap();

        assert_eq!(
            output.status.code(),
            Some(i32::from(crate::sandbox::SANDBOX_REFUSED))
        );
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("cannot start under the sandbox"),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[cfg(target_os = "linux")]
mod landlock {
    use std::collections::BTreeSet;
    use std::io::Read as _;
    use std::net::TcpListener;
    use std::process::Stdio;

    use super::{Fixture, sh};
    use crate::sandbox::{Platform, Sandboxing, launcher_command, platform};

    #[test]
    fn this_kernels_landlock_is_reported_as_unsandboxed_or_as_unavailable() {
        match platform() {
            Platform::Available(sandboxing) => assert_eq!(sandboxing, Sandboxing::landlock()),
            Platform::Unavailable(reason) => assert!(!reason.is_empty()),
        }
    }

    /// Runs `script` with `/bin/sh` under the fixture's sandbox and returns
    /// its standard output.
    fn sandboxed(fixture: &Fixture, script: &str, connect: BTreeSet<u16>) -> String {
        let api = fixture.app(sh(script), 41_000);
        let spec = fixture.spec_of(&api, "/usr/bin:/bin", connect).unwrap();
        let mut command = launcher_command(&spec, &sh(script)).unwrap();
        command
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("TMPDIR", &spec.tmp)
            .current_dir(fixture.checkout())
            .stdout(Stdio::piped());
        #[expect(
            clippy::disallowed_methods,
            reason = "the test starts this test binary as the launcher"
        )]
        let mut child = command.spawn().unwrap();
        let mut output = String::new();
        child
            .stdout
            .take()
            .unwrap()
            .read_to_string(&mut output)
            .unwrap();
        child.wait().unwrap();
        output
    }

    /// Records why Linux reports a process under Landlock as unsandboxed:
    /// it can connect to a Unix socket outside every path it may use,
    /// because Landlock before ABI 9 cannot restrict `connect` and nono 0.82
    /// does not. When nono restricts Unix sockets this test fails, and
    /// Linux can report Landlock as a sandbox.
    #[test]
    fn a_process_under_landlock_can_still_connect_to_a_unix_socket() {
        if !matches!(platform(), Platform::Available(_)) {
            return;
        }
        let fixture = Fixture::new();
        // The socket lives in the system temporary directory, outside every
        // path the sandbox grants, because a path under the fixture, which
        // sits beside the test binary, can pass the 108-byte socket limit.
        let agent_dir = tempfile::Builder::new()
            .prefix("phase-agent-")
            .tempdir()
            .unwrap();
        let socket = agent_dir.path().join("agent.sock");
        let _agent = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        let script = format!(
            "if perl -MIO::Socket::UNIX -e 'IO::Socket::UNIX->new(Peer => shift) or exit 1' '{}'; then echo unix-socket=allowed; else echo unix-socket=denied; fi",
            socket.display()
        );

        let output = sandboxed(&fixture, &script, BTreeSet::new());

        assert!(
            output.lines().any(|line| line == "unix-socket=allowed"),
            "{output}"
        );
    }

    #[test]
    fn a_sandboxed_app_reads_its_checkout_and_is_denied_a_write_outside_and_other_ports() {
        if !matches!(platform(), Platform::Available(_)) {
            return;
        }
        let fixture = Fixture::new();
        let dependency = TcpListener::bind("127.0.0.1:0").unwrap();
        let other = TcpListener::bind("127.0.0.1:0").unwrap();
        std::fs::create_dir_all(fixture.outside()).unwrap();
        let script = format!(
            r#"
            check() {{ if "$@" >/dev/null 2>&1; then echo "$case=allowed"; else echo "$case=denied"; fi; }}
            case=read-checkout check cat README
            case=write-tmp check sh -c 'echo x > "$TMPDIR/file"'
            case=write-outside check sh -c 'echo x > "{outside}/file"'
            case=read-ssh check ls "{home}/.ssh"
            case=connect-dependency check bash -c 'exec 3<>/dev/tcp/127.0.0.1/{dependency}'
            case=connect-other check bash -c 'exec 3<>/dev/tcp/127.0.0.1/{other}'
            "#,
            outside = fixture.outside().display(),
            home = fixture.home().display(),
            dependency = dependency.local_addr().unwrap().port(),
            other = other.local_addr().unwrap().port(),
        );
        let api = fixture.app(sh(&script), 41_000);
        let spec = fixture
            .spec_of(
                &api,
                "/usr/bin:/bin",
                BTreeSet::from([dependency.local_addr().unwrap().port()]),
            )
            .unwrap();
        let mut command = launcher_command(&spec, &sh(&script)).unwrap();
        command
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("TMPDIR", &spec.tmp)
            .current_dir(fixture.checkout())
            .stdout(Stdio::piped());
        #[expect(
            clippy::disallowed_methods,
            reason = "the test starts this test binary as the launcher"
        )]
        let mut child = command.spawn().unwrap();
        let mut output = String::new();
        child
            .stdout
            .take()
            .unwrap()
            .read_to_string(&mut output)
            .unwrap();
        child.wait().unwrap();

        for (case, expected) in [
            ("read-checkout", "allowed"),
            ("write-tmp", "allowed"),
            ("write-outside", "denied"),
            ("read-ssh", "denied"),
            ("connect-dependency", "allowed"),
            ("connect-other", "denied"),
        ] {
            let line = format!("{case}={expected}");
            assert!(
                output.lines().any(|seen| seen == line),
                "{line} in {output}"
            );
        }
    }

    #[test]
    fn a_sandboxed_app_reads_a_homebrew_openssl_configuration_but_never_its_private_keys() {
        if !matches!(platform(), Platform::Available(_)) {
            return;
        }
        let fixture = Fixture::new();
        let prefix = super::homebrew_prefix_in(&fixture.outside());
        let dir = prefix.join("etc/openssl@3");
        let script = format!(
            r#"
            check() {{ if "$@" >/dev/null 2>&1; then echo "$case=allowed"; else echo "$case=denied"; fi; }}
            case=config check cat "{dir}/openssl.cnf"
            case=bundle check cat "{dir}/cert.pem"
            case=certs check ls "{dir}/certs"
            case=key check cat "{dir}/private/key.pem"
            case=list check ls "{dir}/private"
            case=other check ls "{prefix}/etc/other"
            "#,
            dir = dir.display(),
            prefix = prefix.display(),
        );
        let api = fixture.app(sh(&script), 41_000);
        let mut spec = fixture
            .spec_of(&api, "/usr/bin:/bin", BTreeSet::new())
            .unwrap();
        // The spec reads the prefix's grants, as `spec` does for a prefix
        // on `PATH`.
        crate::sandbox::add_toolchain(
            &mut spec.read,
            &mut spec.read_only,
            &mut spec.metadata,
            &crate::sandbox::homebrew_read(&prefix),
            &super::unlimited(&BTreeSet::new()),
        );
        let mut command = launcher_command(&spec, &sh(&script)).unwrap();
        command
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("TMPDIR", &spec.tmp)
            .current_dir(fixture.checkout())
            .stdout(Stdio::piped());
        #[expect(
            clippy::disallowed_methods,
            reason = "the test starts this test binary as the launcher"
        )]
        let mut child = command.spawn().unwrap();
        let mut output = String::new();
        child
            .stdout
            .take()
            .unwrap()
            .read_to_string(&mut output)
            .unwrap();
        child.wait().unwrap();

        for (case, expected) in [
            ("config", "allowed"),
            ("bundle", "allowed"),
            ("certs", "allowed"),
            ("key", "denied"),
            ("list", "denied"),
            ("other", "denied"),
        ] {
            let line = format!("{case}={expected}");
            assert!(
                output.lines().any(|seen| seen == line),
                "{line} in {output}"
            );
        }
    }
}

#[cfg(all(feature = "sandbox", any(target_os = "macos", target_os = "linux")))]
mod inherited_descriptors {
    use std::collections::BTreeSet;
    use std::io::Read as _;
    use std::os::fd::{AsRawFd as _, FromRawFd as _, OwnedFd};
    use std::os::unix::process::CommandExt as _;
    use std::process::Stdio;

    use super::{Fixture, sh};
    use crate::sandbox::{Platform, launcher_command, platform};

    /// Opens a pseudo-terminal, and returns its master and its slave.
    fn pty() -> (OwnedFd, OwnedFd) {
        let (mut master, mut slave) = (-1, -1);
        #[expect(
            unsafe_code,
            reason = "the test opens a pty, which only libc's openpty does without a feature of rustix that phase does not use"
        )]
        // SAFETY: `openpty` writes two descriptors into `master` and
        // `slave`, which live for the call, and reads nothing through its
        // null name, termios and window-size pointers.
        let opened = unsafe {
            libc::openpty(
                &raw mut master,
                &raw mut slave,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        assert_eq!(opened, 0);
        #[expect(
            unsafe_code,
            reason = "the test takes ownership of the descriptors that openpty returned"
        )]
        // SAFETY: openpty returned both descriptors open, and nothing else
        // owns them.
        unsafe {
            (OwnedFd::from_raw_fd(master), OwnedFd::from_raw_fd(slave))
        }
    }

    #[test]
    fn a_sandboxed_command_started_with_a_terminal_on_descriptor_3_cannot_use_it() {
        if !matches!(platform(), Platform::Available(_)) {
            return;
        }
        let fixture = Fixture::new();
        let script = "if [ -t 3 ]; then echo terminal; else echo no-terminal; fi; \
            if (echo leaked >&3) 2>/dev/null; then echo wrote; else echo not-written; fi; \
            if (read -r line <&3) 2>/dev/null; then echo read; else echo not-read; fi";
        let api = fixture.app(sh(script), 41_000);
        let spec = fixture
            .spec_of(&api, "/usr/bin:/bin", BTreeSet::new())
            .unwrap();
        let (master, slave) = pty();
        // The line waits in the terminal, so a read through a descriptor
        // that stayed open returns at once and fails the test without
        // hanging it.
        rustix::io::write(&master, b"typed\n").unwrap();
        // The descriptor is above any that the spawn gives the child, so
        // the `dup2` below always makes a new descriptor without
        // close-on-exec.
        let high = rustix::io::fcntl_dupfd_cloexec(&slave, 10).unwrap();
        let high_fd = high.as_raw_fd();
        let mut command = launcher_command(&spec, &sh(script)).unwrap();
        command
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("TMPDIR", &spec.tmp)
            .current_dir(fixture.checkout())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());
        #[expect(
            unsafe_code,
            reason = "the test leaves a terminal on descriptor 3 of the launcher, as a caller can, which only a hook between fork and exec does"
        )]
        // SAFETY: `dup2` is async-signal-safe and the hook touches only
        // the descriptors that it names.
        unsafe {
            command.pre_exec(move || {
                if libc::dup2(high_fd, 3) == -1 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        #[expect(
            clippy::disallowed_methods,
            reason = "the test starts this test binary as the launcher"
        )]
        let mut child = command.spawn().unwrap();
        let mut output = String::new();
        child
            .stdout
            .take()
            .unwrap()
            .read_to_string(&mut output)
            .unwrap();
        child.wait().unwrap();
        drop(master);

        // The test binary, which runs as the launcher, prints its own
        // lines before the script's.
        let lines: Vec<&str> = output.lines().collect();
        assert!(
            lines.ends_with(&["no-terminal", "not-written", "not-read"]),
            "{output}"
        );
    }
}

/// The capability set grants exactly the paths that the launcher checked.
#[cfg(all(feature = "sandbox", any(target_os = "macos", target_os = "linux")))]
#[expect(
    clippy::disallowed_methods,
    reason = "the tests write the programs, the directories and the links that a sandboxed process could swap in"
)]
mod capability_paths {
    use std::collections::BTreeSet;
    use std::os::unix::fs::PermissionsExt as _;
    use std::path::{Path, PathBuf};

    use super::{Fixture, SandboxSpec, grant_program, sh};
    use crate::sandbox::{capabilities, verify};

    /// Returns the fixture's spec, with `w` in the checkout as a path that
    /// the app may write, an executable `w/tool`, and a directory outside
    /// the app's paths that holds a secret.
    fn writable_tool(fixture: &Fixture) -> (SandboxSpec, PathBuf, PathBuf) {
        let api = fixture.app(sh("true"), 41_000);
        let mut spec = fixture
            .spec_of(&api, "/usr/bin:/bin", BTreeSet::new())
            .unwrap();
        let w = fixture.checkout().join("w");
        std::fs::create_dir_all(&w).unwrap();
        spec.write.insert(w.clone());
        let tool = w.join("tool");
        std::fs::write(&tool, "#!/bin/sh\necho ran\n").unwrap();
        std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();
        let secret_dir = fixture.outside().join("private-docs");
        std::fs::create_dir_all(&secret_dir).unwrap();
        std::fs::write(secret_dir.join("secret.txt"), "TOPSECRET").unwrap();
        (spec, tool, secret_dir)
    }

    /// Returns what [`writable_tool`] does, with a tool that the spec reads,
    /// outside every path that the app may write.
    fn readable_tool(fixture: &Fixture) -> (SandboxSpec, PathBuf, PathBuf) {
        let (mut spec, writable, secret_dir) = writable_tool(fixture);
        let tool = fixture.outside().join("tool");
        std::fs::copy(writable, &tool).unwrap();
        spec.read.insert(tool.clone());
        (spec, tool, secret_dir)
    }

    /// Replaces `path` with a symbolic link to `target`, as a sandboxed
    /// process that may write its directory can.
    fn swap_for_link(path: &Path, target: &Path) {
        std::fs::remove_file(path).unwrap();
        std::os::unix::fs::symlink(target, path).unwrap();
    }

    #[test]
    fn a_program_inside_a_writable_path_that_becomes_a_link_after_the_launchers_check_grants_nothing_outside_the_apps_paths()
     {
        let fixture = Fixture::new();
        let (mut spec, tool, secret_dir) = writable_tool(&fixture);

        grant_program(&mut spec, "w/tool", &fixture.checkout()).unwrap();
        verify(&spec).unwrap();
        swap_for_link(&tool, &secret_dir);
        let caps = capabilities(&spec).unwrap();

        assert_eq!(spec.program, None);
        assert!(!spec.read.contains(&tool), "{:?}", spec.read);
        let granted: Vec<_> = caps
            .fs_capabilities()
            .iter()
            .filter(|cap| cap.resolved.starts_with(&secret_dir))
            .map(|cap| cap.resolved.clone())
            .collect();
        assert!(granted.is_empty(), "{granted:?}");
    }

    #[test]
    fn the_capability_set_is_refused_when_a_read_path_resolves_elsewhere_after_the_launchers_check()
    {
        let fixture = Fixture::new();
        let (spec, tool, secret_dir) = readable_tool(&fixture);
        verify(&spec).unwrap();

        swap_for_link(&tool, &secret_dir);
        let refused = capabilities(&spec);

        let error = refused.err().unwrap();
        assert!(error.contains(&tool.display().to_string()), "{error}");
        assert!(error.contains(&secret_dir.display().to_string()), "{error}");
    }

    #[test]
    fn the_capability_set_grants_each_read_and_write_path_by_the_path_that_the_spec_names() {
        let fixture = Fixture::new();
        let (spec, tool, _) = readable_tool(&fixture);
        verify(&spec).unwrap();

        let caps = capabilities(&spec).unwrap();

        let granted: BTreeSet<&Path> = caps
            .fs_capabilities()
            .iter()
            .map(|cap| cap.resolved.as_path())
            .collect();
        for path in spec.read.iter().chain(&spec.write) {
            assert!(granted.contains(path.as_path()), "{path:?} {granted:?}");
        }
        assert!(granted.contains(tool.as_path()));
    }
}

/// The `PATH` entries that pass through a path the app may write, and the
/// ordinary ones that do not.
mod path_entries {
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::{Fixture, SandboxError, SandboxSpec, link_in_checkout, writing};

    /// Returns a directory outside every path of the fixture's app, with a
    /// directory `bin` inside it.
    fn private(fixture: &Fixture) -> PathBuf {
        let private = fixture.outside().join("private");
        std::fs::create_dir_all(private.join("bin")).unwrap();
        private
    }

    /// Returns the spec of the fixture's app, which may write
    /// `node_modules`, with `entry` before `/usr/bin` on `PATH`.
    fn with_entry(fixture: &Fixture, entry: &Path) -> Result<SandboxSpec, SandboxError> {
        let path = format!("{}:/usr/bin", entry.display());
        writing(fixture, &["node_modules".to_owned()], &path)
    }

    /// Asserts that `entry` adds nothing to the paths that the fixture's app
    /// may read, stat or look a program up in.
    fn assert_adds_nothing(fixture: &Fixture, entry: &Path) {
        let without = writing(fixture, &["node_modules".to_owned()], "/usr/bin").unwrap();
        let with = with_entry(fixture, entry).unwrap();

        assert_eq!(with.read, without.read, "{}", entry.display());
        assert_eq!(with.metadata, without.metadata, "{}", entry.display());
        assert_eq!(with.path_dirs, without.path_dirs, "{}", entry.display());
    }

    #[test]
    fn a_path_entry_that_a_link_inside_a_write_path_leads_elsewhere_adds_nothing() {
        let fixture = Fixture::new();
        let private = private(&fixture);
        link_in_checkout(&fixture, "node_modules/.bin", &private);

        assert_adds_nothing(&fixture, &fixture.checkout().join("node_modules/.bin"));
    }

    #[test]
    fn a_path_entry_with_a_link_inside_a_write_path_in_its_middle_adds_nothing() {
        let fixture = Fixture::new();
        let private = private(&fixture);
        link_in_checkout(&fixture, "node_modules/tool", &private);
        let checkout = fixture.checkout();

        for entry in [
            "node_modules/tool/bin",
            "node_modules/./tool/../private/bin",
        ] {
            assert_adds_nothing(&fixture, &checkout.join(entry));
        }
    }

    #[test]
    fn a_path_entry_outside_every_write_path_that_leads_through_a_link_inside_one_adds_nothing() {
        let fixture = Fixture::new();
        let private = private(&fixture);
        link_in_checkout(&fixture, "node_modules/tool", &private);
        link_in_checkout(&fixture, "tools", "./node_modules/tool");

        assert_adds_nothing(&fixture, &fixture.checkout().join("tools/bin"));
    }

    #[test]
    fn a_path_entry_that_a_link_in_the_apps_own_directory_leads_elsewhere_adds_nothing() {
        let fixture = Fixture::new();
        let private = private(&fixture);
        let tmp = with_entry(&fixture, Path::new("/usr/bin")).unwrap().tmp;
        std::os::unix::fs::symlink(&private, tmp.join("tool")).unwrap();

        assert_adds_nothing(&fixture, &tmp.join("tool"));
    }

    #[test]
    fn a_path_entry_in_another_case_that_a_link_inside_a_write_path_leads_elsewhere_adds_nothing() {
        let fixture = Fixture::new();
        let private = private(&fixture);
        link_in_checkout(&fixture, "node_modules/.bin", &private);
        if !fixture.checkout().join("NODE_MODULES").exists() {
            return;
        }

        for entry in ["NODE_MODULES/.bin", "Node_Modules/.BIN"] {
            assert_adds_nothing(&fixture, &fixture.checkout().join(entry));
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_path_entry_through_the_data_volume_that_a_link_inside_a_write_path_leads_elsewhere_adds_nothing()
     {
        let fixture = Fixture::new();
        let private = private(&fixture);
        link_in_checkout(&fixture, "node_modules/.bin", &private);
        let entry = fixture.checkout().join("node_modules/.bin");

        assert_adds_nothing(
            &fixture,
            &Path::new("/System/Volumes/Data").join(entry.strip_prefix("/").unwrap()),
        );
    }

    #[test]
    fn a_toolchain_directory_that_a_link_inside_a_write_path_leads_elsewhere_is_not_read() {
        let fixture = Fixture::new();
        let private = private(&fixture);
        link_in_checkout(&fixture, "node_modules/registry", &private);
        let cargo = fixture.home().join(".cargo");
        std::fs::remove_dir(cargo.join("registry")).unwrap();
        std::os::unix::fs::symlink(
            fixture.checkout().join("node_modules/registry"),
            cargo.join("registry"),
        )
        .unwrap();

        let spec = with_entry(&fixture, &cargo.join("bin")).unwrap();

        assert!(!spec.read.contains(&private), "{:?}", spec.read);
        assert!(!spec.metadata.contains(&cargo.join("registry")));
        assert!(spec.read.contains(&cargo.join("bin")));
        assert!(spec.read.contains(&fixture.home().join(".rustup")));
    }

    /// The number of times that [`flipping`] builds the spec while the entry
    /// changes.
    const FLIPS: usize = 300;

    /// Sets the flag when it is dropped, also when the test panics, so the
    /// thread that waits for the flag ends.
    struct Done<'a>(&'a AtomicBool);

    impl Drop for Done<'_> {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Relaxed);
        }
    }

    /// Builds the spec [`FLIPS`] times with `spelled` of the entry
    /// `node_modules/.bin` on `PATH`, while that entry changes between a link
    /// to a private folder and a real folder. Asserts that no accepted spec
    /// reads the private folder or a place below `node_modules`.
    #[expect(
        clippy::disallowed_methods,
        reason = "the test swaps a link and a folder by renaming them"
    )]
    fn flipping(spelled: impl Fn(&Path) -> PathBuf) {
        let fixture = Fixture::new();
        let private = private(&fixture);
        let modules = fixture.checkout().join("node_modules");
        let entry = modules.join(".bin");
        let named = spelled(&entry);
        let link = modules.join("link");
        let folder = modules.join("folder");
        std::fs::create_dir_all(&folder).unwrap();
        std::os::unix::fs::symlink(&private, &link).unwrap();
        let done = AtomicBool::new(false);

        std::thread::scope(|scope| {
            let _done = Done(&done);
            scope.spawn(|| {
                while !done.load(Ordering::Relaxed) {
                    for other in [&link, &folder] {
                        std::fs::rename(other, &entry).unwrap();
                        std::fs::rename(&entry, other).unwrap();
                    }
                }
            });
            for _ in 0..FLIPS {
                // A spec that is refused while the entry is a folder or is
                // missing grants nothing.
                let Ok(spec) = with_entry(&fixture, &named) else {
                    continue;
                };
                for path in &spec.read {
                    assert!(!path.starts_with(&private), "{}", path.display());
                    assert!(!path.starts_with(&modules), "{}", path.display());
                }
            }
        });
    }

    #[test]
    fn a_path_entry_that_changes_between_a_link_and_a_folder_adds_neither() {
        flipping(Path::to_path_buf);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_path_entry_through_the_data_volume_that_changes_between_a_link_and_a_folder_adds_neither()
    {
        flipping(|entry| Path::new("/System/Volumes/Data").join(entry.strip_prefix("/").unwrap()));
    }

    #[test]
    fn a_missing_place_inside_a_write_path_that_a_link_leads_to_is_not_looked_up() {
        let fixture = Fixture::new();
        link_in_checkout(&fixture, "tools", "node_modules/bin");

        assert_adds_nothing(&fixture, &fixture.checkout().join("tools"));
    }

    #[test]
    fn the_launchers_check_refuses_a_read_path_inside_a_write_path() {
        let fixture = Fixture::new();
        let mut spec = with_entry(&fixture, Path::new("/usr/bin")).unwrap();
        let modules = fixture.checkout().join("node_modules");
        let bin = modules.join(".bin");
        std::fs::create_dir_all(&bin).unwrap();
        spec.read.insert(bin.clone());

        assert_eq!(
            super::verify(&spec),
            Err(SandboxError::ReadOnly {
                allowed: modules,
                read_only: bin,
            })
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_check_of_a_write_path_ignores_the_data_volume_prefix() {
        let fixture = Fixture::new();
        let spec = with_entry(&fixture, Path::new("/usr/bin")).unwrap();
        let plain = PathBuf::from("/missing/co/node_modules");
        let prefixed = Path::new("/System/Volumes/Data").join("missing/co/node_modules");

        for (write, other) in [(&plain, &prefixed), (&prefixed, &plain)] {
            let bin = other.join(".bin");
            let refused = Err(SandboxError::ReadOnly {
                allowed: write.clone(),
                read_only: bin.clone(),
            });
            let mut named = spec.clone();
            named.write.insert(write.clone());
            assert_eq!(crate::sandbox::check(&named), Ok(()));
            let mut read = named.clone();
            named.read_only.insert(bin.clone());
            read.read.insert(bin);

            assert_eq!(crate::sandbox::check(&named), refused);
            assert_eq!(crate::sandbox::check(&read), refused);
        }
    }

    /// The comparison of a path with the paths that an app may write.
    mod inside {
        use std::path::{Path, PathBuf};

        use super::Fixture;
        use crate::sandbox::inside::{is_inside, may_be_inside};

        #[test]
        fn a_path_in_another_letter_case_may_lie_inside_a_write_path_and_a_sibling_does_not() {
            let write = [PathBuf::from("/missing/co/node_modules")].into();

            for inside in [
                "/missing/co/node_modules",
                "/missing/co/node_modules/.bin",
                "/missing/CO/Node_Modules/.BIN",
            ] {
                assert!(may_be_inside(Path::new(inside), &write), "{inside}");
            }
            for outside in ["/missing/co", "/missing/co/node_modules2/.bin", "/"] {
                assert!(!may_be_inside(Path::new(outside), &write), "{outside}");
            }
            assert!(!is_inside(
                Path::new("/missing/CO/node_modules"),
                Path::new("/missing/co")
            ));
        }

        #[cfg(target_os = "macos")]
        #[test]
        fn a_missing_path_through_the_data_volume_lies_inside_the_plain_path_and_the_reverse() {
            let plain = Path::new("/missing/co");
            let prefixed = Path::new("/System/Volumes/Data/missing/co");

            assert!(is_inside(&prefixed.join(".bin"), plain));
            assert!(is_inside(&plain.join(".bin"), prefixed));
            assert!(may_be_inside(
                &prefixed.join(".BIN"),
                &[plain.to_path_buf()].into()
            ));
        }

        #[test]
        fn a_path_reached_by_another_name_of_a_directory_lies_inside_that_directory() {
            let fixture = Fixture::new();
            let bin = fixture.checkout().join("node_modules/.bin");
            std::fs::create_dir_all(&bin).unwrap();
            // `..` gives a spelling whose names do not match.
            let other = fixture.checkout().join("node_modules/../node_modules/.bin");
            let modules = fixture.checkout().join("node_modules/.bin/..");

            assert!(is_inside(&other, &modules));
            assert!(!is_inside(&fixture.checkout().join("README"), &modules));
        }
    }

    /// Two sandboxed apps of one plan, of which the second starts.
    mod two_apps {
        use std::collections::BTreeSet;
        use std::path::{Path, PathBuf};

        use super::super::{app, grant_program, sh, workspace};
        use super::{Fixture, SandboxSpec, link_in_checkout, private};
        use crate::engine::run::app_writes;
        use crate::plan::{AppPlan, Plan};
        use crate::source::Source;

        /// Returns the app `web` of the checkout `checkout`, which may write
        /// `target`, after it puts the write paths of a plan of `web` and
        /// `api`, which may write `node_modules` of the fixture's checkout,
        /// into the fixture.
        fn web(fixture: &mut Fixture, checkout: PathBuf) -> AppPlan {
            std::fs::create_dir_all(&checkout).unwrap();
            let mut api = fixture.app(sh("true"), 41_000);
            api.permissions.as_mut().unwrap().write = ["node_modules".to_owned()].into();
            let mut web = fixture.app(sh("true"), 41_001);
            web.name = app("web");
            web.source = Source::checkout(checkout, None);
            web.permissions.as_mut().unwrap().write = ["target".to_owned()].into();
            let plan = Plan::new(
                "reading-list".parse().unwrap(),
                workspace(),
                vec![api, web.clone()],
            )
            .unwrap();
            fixture.writes = app_writes(&plan, &fixture.state());
            web
        }

        /// Returns the spec of `web` with `entry` before `/usr/bin` on
        /// `PATH`.
        fn spec_of(fixture: &Fixture, web: &AppPlan, entry: &Path) -> SandboxSpec {
            let path = format!("{}:/usr/bin", entry.display());
            fixture.spec_of(web, &path, BTreeSet::new()).unwrap()
        }

        #[test]
        fn a_plans_write_paths_are_those_of_each_sandboxed_app_with_its_own_directories() {
            let mut fixture = Fixture::new();
            let other = fixture.workspace_dir().join("web");
            let web = web(&mut fixture, other.clone());

            let own = spec_of(&fixture, &web, Path::new("/usr/bin")).write;

            assert!(own.is_subset(&fixture.writes), "{:?}", fixture.writes);
            assert!(
                fixture
                    .writes
                    .contains(&fixture.checkout().join("node_modules"))
            );
            assert!(fixture.writes.contains(&other.join("target")));
            // Three paths of each app: its state, its tmp and its `write`.
            assert_eq!(fixture.writes.len(), 6);
        }

        #[test]
        fn a_link_inside_a_write_path_of_another_app_adds_nothing_in_one_checkout_or_two() {
            for two_checkouts in [false, true] {
                let mut fixture = Fixture::new();
                let checkout = if two_checkouts {
                    fixture.workspace_dir().join("web")
                } else {
                    fixture.checkout()
                };
                let web = web(&mut fixture, checkout);
                let private = private(&fixture);
                link_in_checkout(&fixture, "node_modules/.bin", &private);

                let without = spec_of(&fixture, &web, Path::new("/usr/bin"));
                let entry = fixture.checkout().join("node_modules/.bin");
                let with = spec_of(&fixture, &web, &entry);

                assert_eq!(with.read, without.read, "{two_checkouts}");
                assert_eq!(with.metadata, without.metadata, "{two_checkouts}");
                assert_eq!(with.path_dirs, [Path::new("/usr/bin")], "{two_checkouts}");
            }
        }

        #[test]
        fn a_link_in_the_state_directory_of_another_app_adds_nothing() {
            let mut fixture = Fixture::new();
            let checkout = fixture.checkout();
            let web = web(&mut fixture, checkout);
            let private = private(&fixture);
            let state = fixture
                .writes
                .iter()
                .find(|path| path.ends_with("api/state"))
                .unwrap()
                .clone();
            std::fs::create_dir_all(&state).unwrap();
            std::os::unix::fs::symlink(&private, state.join("bin")).unwrap();

            let spec = spec_of(&fixture, &web, &state.join("bin"));

            assert!(!spec.read.contains(&private), "{:?}", spec.read);
            assert_eq!(spec.path_dirs, [PathBuf::from("/usr/bin")]);
        }

        #[test]
        fn a_real_folder_inside_a_write_path_of_another_app_is_read_through_the_checkout_alone() {
            let mut fixture = Fixture::new();
            let checkout = fixture.checkout();
            let web = web(&mut fixture, checkout);
            let bin = fixture.checkout().join("node_modules/.bin");
            std::fs::create_dir_all(&bin).unwrap();

            let spec = spec_of(&fixture, &web, &bin);

            assert!(!spec.read.contains(&bin), "{:?}", spec.read);
            assert!(spec.read.contains(&fixture.checkout()));
            assert_eq!(spec.path_dirs, [PathBuf::from("/usr/bin")]);
        }

        #[test]
        fn a_folder_of_another_app_that_path_names_through_an_outer_link_is_looked_up_by_that_name()
        {
            let mut fixture = Fixture::new();
            let checkout = fixture.checkout();
            let web = web(&mut fixture, checkout);
            let bin = fixture.checkout().join("node_modules/.bin");
            std::fs::create_dir_all(&bin).unwrap();
            std::fs::create_dir_all(fixture.outside()).unwrap();
            let link = fixture.outside().join("checkout");
            std::os::unix::fs::symlink(fixture.checkout(), &link).unwrap();
            let entry = link.join("node_modules/.bin");

            let spec = spec_of(&fixture, &web, &entry);

            assert!(!spec.read.contains(&bin), "{:?}", spec.read);
            assert_eq!(spec.path_dirs, [entry, PathBuf::from("/usr/bin")]);
        }

        #[test]
        fn a_write_path_of_another_app_that_is_itself_a_link_adds_nothing() {
            for entry in ["node_modules/bin", "node_modules"] {
                let mut fixture = Fixture::new();
                let private = private(&fixture);
                link_in_checkout(&fixture, "node_modules", &private);
                let checkout = fixture.checkout();
                let web = web(&mut fixture, checkout);

                let without = spec_of(&fixture, &web, Path::new("/usr/bin"));
                let with = spec_of(&fixture, &web, &fixture.checkout().join(entry));

                assert_eq!(with.read, without.read, "{entry}");
                assert_eq!(with.metadata, without.metadata, "{entry}");
                assert_eq!(with.path_dirs, [Path::new("/usr/bin")], "{entry}");
            }
        }

        #[test]
        fn an_absolute_write_path_through_a_linked_checkout_stands_by_its_name_in_the_checkout() {
            let mut fixture = Fixture::new();
            let src = fixture.checkout().join("src");
            for dir in [&src, &fixture.outside()] {
                std::fs::create_dir_all(dir).unwrap();
            }
            link_in_checkout(&fixture, "node_modules", "src");
            let link = fixture.outside().join("checkout");
            std::os::unix::fs::symlink(fixture.checkout(), &link).unwrap();
            let mut api = fixture.app(sh("true"), 41_000);
            api.permissions.as_mut().unwrap().write =
                [link.join("node_modules").display().to_string()].into();
            api.source = Source::checkout(link, None);
            let plan = Plan::new("reading-list".parse().unwrap(), workspace(), vec![api]).unwrap();

            fixture.writes = app_writes(&plan, &fixture.state());

            let name = fixture.checkout().join("node_modules");
            assert!(fixture.writes.contains(&name), "{:?}", fixture.writes);
            assert!(fixture.writes.contains(&src), "{:?}", fixture.writes);
        }

        #[test]
        fn a_linked_venv_that_no_app_of_the_plan_may_write_adds_its_target() {
            let mut fixture = Fixture::new();
            let checkout = fixture.checkout();
            let web = web(&mut fixture, checkout);
            let private = private(&fixture);
            link_in_checkout(&fixture, ".venv", &private);

            let spec = spec_of(&fixture, &web, &fixture.checkout().join(".venv/bin"));

            assert!(spec.read.contains(&private.join("bin")), "{:?}", spec.read);
        }

        /// Writes an executable script at `path`.
        #[expect(
            clippy::disallowed_methods,
            reason = "the test writes the program whose grant it checks"
        )]
        fn program_at(path: &Path) {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "#!/bin/sh\necho ran\n").unwrap();
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }

        #[test]
        fn a_program_through_a_link_inside_a_write_path_of_another_app_gets_no_grant() {
            let mut fixture = Fixture::new();
            let checkout = fixture.checkout();
            let web = web(&mut fixture, checkout);
            let tool = private(&fixture).join("tool");
            program_at(&tool);
            link_in_checkout(&fixture, "node_modules/.bin/tool", &tool);
            let mut spec = spec_of(&fixture, &web, Path::new("/usr/bin"));
            let mut before = spec.clone();
            before.program = None;
            let mut alone = spec.clone();

            crate::sandbox::grant_program(
                &mut spec,
                "node_modules/.bin/tool",
                &fixture.checkout(),
                &fixture.writes,
            )
            .unwrap();
            grant_program(&mut alone, "node_modules/.bin/tool", &fixture.checkout()).unwrap();

            assert_eq!(spec, before);
            assert_eq!(alone.program, Some(tool));
        }

        #[test]
        fn a_real_program_inside_a_write_path_of_another_app_starts_under_the_checkouts_grant() {
            let mut fixture = Fixture::new();
            let checkout = fixture.checkout();
            let mut web = web(&mut fixture, checkout);
            let tool = fixture.checkout().join("node_modules/tool");
            program_at(&tool);
            web.processes[0].run = vec![tool.display().to_string()];

            let spec = spec_of(&fixture, &web, Path::new("/usr/bin"));

            assert_eq!(spec.program, Some(tool.clone()));
            assert!(!spec.read.contains(&tool), "{:?}", spec.read);
            assert_eq!(super::super::verify(&spec), Ok(()));
            // No read names the file, so the digest names the program.
            let mut unnamed = spec.clone();
            unnamed.program = None;
            assert_ne!(spec.launch_digest(), unnamed.launch_digest());
        }
    }

    #[test]
    fn a_spec_refuses_a_write_path_that_holds_a_real_or_missing_folder_of_path() {
        let fixture = Fixture::new();
        let modules = fixture.checkout().join("node_modules");
        let refused = Err(SandboxError::ReadOnly {
            allowed: modules.clone(),
            read_only: modules.join(".bin"),
        });

        assert_eq!(with_entry(&fixture, &modules.join(".bin")), refused);
        std::fs::create_dir_all(modules.join(".bin")).unwrap();
        assert_eq!(with_entry(&fixture, &modules.join(".bin")), refused);
    }

    #[test]
    fn an_app_reads_and_looks_programs_up_in_the_folders_of_its_checkout_that_path_names() {
        let fixture = Fixture::new();
        let checkout = fixture.checkout();
        for entry in [".venv/bin", "node_modules/.bin"] {
            let entry = checkout.join(entry);
            std::fs::create_dir_all(&entry).unwrap();
            let path = format!("{}:/usr/bin", entry.display());

            let spec = writing(&fixture, &["target".to_owned()], &path).unwrap();

            assert!(spec.read.contains(&entry), "{:?}", spec.read);
            assert!(spec.read_only.contains(&entry), "{:?}", spec.read_only);
            assert_eq!(spec.path_dirs, [entry, PathBuf::from("/usr/bin")]);
        }
    }

    #[test]
    fn a_path_entry_through_a_link_that_the_app_may_not_write_adds_the_links_target() {
        let fixture = Fixture::new();
        let private = private(&fixture);
        link_in_checkout(&fixture, ".venv", &private);
        link_in_checkout(&fixture, "tools/bin", private.join("bin"));

        for entry in [".venv/bin", "tools/bin"] {
            let entry = fixture.checkout().join(entry);
            let spec = with_entry(&fixture, &entry).unwrap();

            assert!(spec.read.contains(&private.join("bin")), "{:?}", spec.read);
            assert_eq!(spec.path_dirs, [entry, PathBuf::from("/usr/bin")]);
        }
        let entry = fixture.checkout().join("tools/bin");
        let spec = with_entry(&fixture, &entry).unwrap();
        assert!(spec.metadata.contains(&entry), "{:?}", spec.metadata);
    }

    #[test]
    fn a_missing_path_entry_is_looked_up_but_not_read_and_a_relative_one_adds_nothing() {
        let fixture = Fixture::new();
        let missing = fixture.outside().join("missing/bin");

        let spec = with_entry(&fixture, &missing).unwrap();

        assert!(!spec.read.contains(&missing));
        assert_eq!(spec.path_dirs, [missing, PathBuf::from("/usr/bin")]);
        std::fs::create_dir_all(fixture.checkout().join("node_modules/.bin")).unwrap();
        assert_adds_nothing(&fixture, Path::new("node_modules/.bin"));
    }

    /// The tests that start the launcher under the real sandbox.
    #[cfg(all(feature = "sandbox", any(target_os = "macos", target_os = "linux")))]
    #[expect(
        clippy::disallowed_methods,
        reason = "the tests write the programs and files that the sandboxed app may or may not read, and start this test binary as the launcher"
    )]
    mod launched {
        use std::collections::BTreeSet;
        use std::os::unix::fs::PermissionsExt as _;
        use std::process::Stdio;

        use super::super::sh;
        use super::{Fixture, Path, link_in_checkout, private};
        use crate::sandbox::{Platform, launcher_command, platform};

        /// Writes the program `path`, which prints `says`.
        fn program(path: &Path, says: &str) {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, format!("#!/bin/sh\necho {says}\n")).unwrap();
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }

        /// Runs `script` under the sandbox of the fixture's app, which may
        /// write `write`, with `path` as the `PATH` of the caller and of the
        /// app, and returns its standard output.
        fn output(fixture: &Fixture, write: &str, path: &str, script: &str) -> String {
            let mut api = fixture.app(sh(script), 41_000);
            api.permissions.as_mut().unwrap().write = [write.to_owned()].into();
            let spec = fixture.spec_of(&api, path, BTreeSet::new()).unwrap();
            let mut command = launcher_command(&spec, &sh(script)).unwrap();
            command
                .env_clear()
                .env("PATH", path)
                .env("TMPDIR", &spec.tmp)
                .current_dir(fixture.checkout())
                .stdin(Stdio::null())
                .stderr(Stdio::inherit());
            String::from_utf8(command.output().unwrap().stdout).unwrap()
        }

        #[test]
        fn a_sandboxed_app_runs_the_programs_of_its_checkouts_folders_on_path() {
            if !matches!(platform(), Platform::Available(_)) {
                return;
            }
            let fixture = Fixture::new();
            let checkout = fixture.checkout();
            program(&checkout.join(".venv/bin/venv-tool"), "ran-venv-tool");
            program(
                &checkout.join("node_modules/tool/cli.sh"),
                "ran-modules-tool",
            );
            link_in_checkout(&fixture, "node_modules/.bin/modules-tool", "../tool/cli.sh");
            let path = format!(
                "{}:{}:/usr/bin:/bin",
                checkout.join(".venv/bin").display(),
                checkout.join("node_modules/.bin").display()
            );

            let output = output(&fixture, "target", &path, "echo; venv-tool; modules-tool");

            for line in ["ran-venv-tool", "ran-modules-tool"] {
                assert!(output.lines().any(|seen| seen == line), "{output}");
            }
        }

        #[test]
        fn a_sandboxed_app_reads_nothing_through_a_link_on_path_that_it_may_write() {
            if !matches!(platform(), Platform::Available(_)) {
                return;
            }
            let fixture = Fixture::new();
            let private = private(&fixture);
            std::fs::write(private.join("notes"), "private-notes\n").unwrap();
            link_in_checkout(&fixture, "node_modules/.bin", &private);
            let path = format!(
                "{}:/usr/bin:/bin",
                fixture.checkout().join("node_modules/.bin").display()
            );
            let script = format!(
                "cat README; echo; cat '{}'; cat node_modules/.bin/notes; echo done",
                private.join("notes").display()
            );

            let output = output(&fixture, "node_modules", &path, &script);

            assert!(output.contains("readable"), "{output}");
            assert!(output.lines().any(|line| line == "done"), "{output}");
            assert!(!output.contains("private-notes"), "{output}");
        }
    }
}
