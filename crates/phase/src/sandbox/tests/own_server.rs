//! The tests of the sandbox of a server that the host program itself plans
//! ([`OwnServer`]), and of what stays the same for every other app.

use std::collections::BTreeSet;
use std::path::PathBuf;

use super::{Fixture, sh, test_launcher};
use crate::plan::{AppPlan, OwnServer};
use crate::sandbox::seatbelt::rules;
use crate::sandbox::{SandboxError, SandboxSpec};
use crate::source::Source;

/// Returns the directory of the fixture that the host program protects,
/// which holds the data of a workspace's servers.
fn services(fixture: &Fixture) -> PathBuf {
    fixture.root_dir().join("services")
}

/// Returns the app of the fixture that runs `script` in the folder `aws` of
/// the workspace's service data, beside another server's folder and a secret,
/// and may write `state` and `tmp` there. It has no mark of an own server.
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the files that the sandbox reads or refuses"
)]
fn in_service_data(fixture: &Fixture, script: &str, port: u16) -> AppPlan {
    let data = services(fixture).join("ws-1");
    for dir in ["aws/state", "aws/tmp", "postgres"] {
        std::fs::create_dir_all(data.join(dir)).unwrap();
    }
    std::fs::write(data.join("secret"), "secret").unwrap();
    std::fs::write(data.join("aws/own"), "own").unwrap();
    std::fs::write(data.join("postgres/table"), "table").unwrap();
    let mut api = fixture.app(sh(script), port);
    api.source = Source::checkout(data.join("aws"), None);
    api.permissions.as_mut().unwrap().write = ["state".to_owned(), "tmp".to_owned()].into();
    api
}

/// Returns the spec of `api` when the host program protects [`services`].
fn spec_of(fixture: &Fixture, api: &AppPlan) -> Result<SandboxSpec, SandboxError> {
    fixture.spec_with(
        api,
        "/usr/bin:/bin",
        BTreeSet::new(),
        test_launcher(),
        &[services(fixture)],
    )
}

#[test]
fn an_own_servers_spec_excepts_its_folder_from_the_protected_data_and_nothing_beside_it() {
    let fixture = Fixture::new();
    let mut api = in_service_data(&fixture, "true", 41_000);
    api.own_server = Some(OwnServer::new(true));

    let spec = spec_of(&fixture, &api).unwrap();

    let data = services(&fixture).join("ws-1");
    let reached =
        |path: &std::path::Path| spec.protected.iter().any(|found| found.reached_by(path));
    assert!(spec.read.contains(&data.join("aws")));
    let in_data: Vec<PathBuf> = spec
        .write
        .iter()
        .filter(|path| path.starts_with(services(&fixture)))
        .cloned()
        .collect();
    assert_eq!(in_data, [data.join("aws/state"), data.join("aws/tmp")]);
    assert!(spec.deny.contains(&services(&fixture)));
    assert!(!reached(&data.join("aws")));
    for path in ["", "secret", "postgres", "postgres/table", "aws-other"] {
        assert!(reached(&data.join(path)), "{path}");
    }
}

#[test]
fn an_app_that_is_no_own_server_is_refused_the_folder_of_one() {
    let fixture = Fixture::new();
    let runs_there = in_service_data(&fixture, "true", 41_000);
    let folder = services(&fixture).join("ws-1/aws");
    let protected = |allowed: PathBuf| {
        Err(SandboxError::Protected {
            allowed,
            protected: services(&fixture),
        })
    };
    assert_eq!(spec_of(&fixture, &runs_there), protected(folder.clone()));

    let mut writes_there = fixture.app(sh("true"), 41_000);
    writes_there
        .permissions
        .as_mut()
        .unwrap()
        .write
        .insert(folder.join("state").display().to_string());
    assert_eq!(
        spec_of(&fixture, &writes_there),
        protected(folder.join("state"))
    );
}

#[test]
fn a_symbolic_link_in_place_of_an_own_servers_folder_makes_no_exception_for_its_target() {
    let fixture = Fixture::new();
    let mut api = in_service_data(&fixture, "true", 41_000);
    api.own_server = Some(OwnServer::new(true));
    let data = services(&fixture).join("ws-1");
    std::fs::remove_dir_all(data.join("aws")).unwrap();
    std::os::unix::fs::symlink(data.join("postgres"), data.join("aws")).unwrap();

    assert_eq!(
        spec_of(&fixture, &api),
        Err(SandboxError::Protected {
            allowed: data.join("postgres"),
            protected: services(&fixture),
        })
    );
}

#[test]
fn the_mark_of_a_graalvm_server_adds_one_rule_for_the_semaphores_of_its_signals_and_no_other() {
    let fixture = Fixture::new();
    let mut api = in_service_data(&fixture, "true", 41_000);
    api.own_server = Some(OwnServer::new(false));
    let without = spec_of(&fixture, &api).unwrap();
    api.own_server = Some(OwnServer::new(true));
    let with = spec_of(&fixture, &api).unwrap();

    assert_ne!(with.launch_digest(), without.launch_digest());
    let rule = r##"(allow ipc-posix-sem* (ipc-posix-name-regex #"^/cSunMiscSignal-[0-9]+$"))"##;
    let (added, rest): (Vec<String>, Vec<String>) =
        rules(&with).into_iter().partition(|found| found == rule);
    assert_eq!(added, [rule]);
    assert_eq!(rest, rules(&without));
    assert!(!rest.iter().any(|found| found.contains("ipc-posix")));
}

#[test]
fn the_spec_of_an_app_that_is_no_own_server_is_written_without_the_semaphores() {
    let fixture = Fixture::new();
    let api = fixture.app(sh("true"), 41_000);
    let spec = fixture
        .spec_of(&api, "/usr/bin:/bin", BTreeSet::new())
        .unwrap();

    let json = serde_json::to_value(&spec).unwrap();

    assert!(json.get("graalvm_signals").is_none(), "{json}");
    assert_eq!(serde_json::from_value::<SandboxSpec>(json).unwrap(), spec);
}

/// The Seatbelt rules of an app of a manifest, as phase wrote them before a
/// host program could plan a server of its own. A change here changes the
/// sandbox of every app that a manifest declares.
const RULES_OF_A_MANIFESTS_APP: &[&str] = &[
    r#"(deny file-read-data file-write* process-exec* file-map-executable (subpath "/protected"))"#,
    r#"(deny file-write* (subpath "/protected/app/.git"))"#,
    r#"(allow file-read-data process-exec* file-map-executable (subpath "/protected/app"))"#,
    r#"(allow file-read-data file-write* process-exec* file-map-executable (subpath "/protected/app/target"))"#,
    r#"(allow file-read-metadata (literal "/var"))"#,
    r#"(allow file-read-metadata (literal "/etc"))"#,
    r#"(allow file-read-metadata (literal "/home/.gitconfig"))"#,
    r#"(deny mach-lookup (global-name "com.apple.pasteboard.1"))"#,
    r#"(deny mach-lookup (global-name "com.apple.coreservices.launchservicesd"))"#,
    r#"(deny mach-lookup (global-name "com.apple.lsd.mapdb"))"#,
    r#"(deny mach-lookup (global-name "com.apple.lsd.modifydb"))"#,
    r#"(deny mach-lookup (global-name "com.apple.coreservices.quarantine-resolver"))"#,
    r##"(deny file-read* file-write* file-ioctl (regex #"^/dev/(ttys[0-9]+|pty[a-z][0-9a-f]+|tty[p-w][0-9a-f])$"))"##,
    "(deny appleevent-send)",
    "(deny lsopen)",
    "(allow system-socket (socket-domain AF_INET) (socket-type SOCK_STREAM))",
    "(allow system-socket (socket-domain AF_INET6) (socket-type SOCK_STREAM))",
    r#"(allow network-bind (local tcp "localhost:41000"))"#,
    r#"(allow network-inbound (local tcp "localhost:41000"))"#,
    r#"(allow network-outbound (remote tcp "localhost:41005"))"#,
];

#[test]
fn the_rules_of_a_manifests_app_stay_byte_for_byte_as_they_were() {
    let spec: SandboxSpec = serde_json::from_value(serde_json::json!({
        "read": ["/protected/app", "/usr/bin"],
        "write": ["/protected/app/target"],
        "path_dirs": ["/usr/bin"],
        "protected": [{ "path": "/protected", "except": ["/protected/app"] }],
        "read_only": ["/protected/app/.git"],
        "metadata": ["/home/.gitconfig"],
        "deny": ["/protected"],
        "listen": [41_000],
        "connect": [41_005],
        "tmp": "/protected/app/tmp",
        "launcher": { "program": "/usr/local/bin/mxv", "words": ["phase", "keep"] },
    }))
    .unwrap();

    assert_eq!(rules(&spec), RULES_OF_A_MANIFESTS_APP);
}

/// The tests that start a script under the machine's own sandbox.
#[cfg(all(feature = "sandbox", any(target_os = "macos", target_os = "linux")))]
mod running {
    use super::{Fixture, OwnServer, SandboxSpec, Source, in_service_data, spec_of};
    use crate::plan::AppPlan;
    use crate::sandbox::{Platform, launcher_command, platform};

    /// Runs the command of `api` under `spec` in the app's folder and returns
    /// what it printed.
    #[expect(
        clippy::disallowed_methods,
        reason = "the test starts this test binary as the launcher"
    )]
    fn run(api: &AppPlan, spec: &SandboxSpec) -> String {
        let Source::Checkout { dir, .. } = &api.source else {
            panic!("the app runs from no folder: {api:?}");
        };
        let output = launcher_command(spec, &api.processes[0].run)
            .unwrap()
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("TMPDIR", &spec.tmp)
            .current_dir(dir)
            .output()
            .unwrap();
        format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
    }

    /// Asserts that `output` holds the line `<case>=<outcome>` of each of
    /// `expected`.
    fn assert_outcomes(output: &str, expected: &[(&str, &str)]) {
        for (case, outcome) in expected {
            let line = format!("{case}={outcome}");
            assert!(
                output.lines().any(|seen| seen == line),
                "{line} in {output}"
            );
        }
    }

    /// The shell function that runs its arguments and prints whether they
    /// succeeded, under the name that `case` holds.
    const CHECK: &str = r#"check() { if "$@" >/dev/null 2>&1; then echo "$case=allowed"; else echo "$case=denied"; fi; }"#;

    /// Lines of a script that open three named semaphores with macOS's
    /// system call 268, `sem_open`, and remove each with 270, `sem_unlink`.
    /// Landlock does not restrict semaphores, so Linux runs none of them.
    #[cfg(target_os = "macos")]
    const SEMAPHORES: &str = r#"
        opens() { check perl -e 'syscall(268, $n = shift, 0x0a00, 0600, 1) == -1 and exit 1; syscall(270, $n)' "$1"; }
        case=signal-semaphore opens "/cSunMiscSignal-$$"
        case=longer-semaphore opens "/cSunMiscSignal-$$-x"
        case=other-semaphore opens "/mxv-test-$$"
    "#;
    #[cfg(target_os = "linux")]
    const SEMAPHORES: &str = "";

    #[test]
    fn a_running_own_server_uses_its_folder_and_its_port_and_is_denied_the_data_beside_it() {
        if !matches!(platform(), Platform::Available(_)) {
            return;
        }
        let fixture = Fixture::new();
        let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let other = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let own = free.local_addr().unwrap().port();
        let other_port = other.local_addr().unwrap().port();
        drop((free, other));
        let script = format!(
            r#"
            {CHECK}
            listens() {{ check perl -MIO::Socket::INET -e 'IO::Socket::INET->new(LocalAddr => "127.0.0.1", LocalPort => shift, Listen => 1) or exit 1' "$1"; }}
            case=read-own check cat own
            case=write-state check sh -c 'echo x > state/file'
            case=write-tmp check sh -c 'echo x > tmp/file'
            case=write-folder check sh -c 'echo x > file'
            case=read-secret check cat ../secret
            case=read-other-server check cat ../postgres/table
            case=write-other-server check sh -c 'echo x > ../postgres/file'
            case=listen-own listens {own}
            case=listen-other listens {other_port}
            {SEMAPHORES}
            "#
        );
        let mut api = in_service_data(&fixture, &script, own);
        api.own_server = Some(OwnServer::new(true));
        let spec = spec_of(&fixture, &api).unwrap();

        let output = run(&api, &spec);

        assert_outcomes(
            &output,
            &[
                ("read-own", "allowed"),
                ("write-state", "allowed"),
                ("write-tmp", "allowed"),
                ("write-folder", "denied"),
                ("read-secret", "denied"),
                ("read-other-server", "denied"),
                ("write-other-server", "denied"),
                ("listen-own", "allowed"),
                ("listen-other", "denied"),
            ],
        );
        if cfg!(target_os = "macos") {
            assert_outcomes(
                &output,
                &[
                    ("signal-semaphore", "allowed"),
                    ("longer-semaphore", "denied"),
                    ("other-semaphore", "denied"),
                ],
            );
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_running_app_that_is_no_own_server_opens_no_semaphore_of_a_graalvm_programs_signals() {
        let fixture = Fixture::new();
        let script = format!("{CHECK}\ncase=perl-runs check perl -e 1\n{SEMAPHORES}");
        let api = fixture.app(super::sh(&script), 41_000);
        let spec = spec_of(&fixture, &api).unwrap();

        let output = run(&api, &spec);

        assert_outcomes(
            &output,
            &[("perl-runs", "allowed"), ("signal-semaphore", "denied")],
        );
    }
}
