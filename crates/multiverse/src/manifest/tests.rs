use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use secrecy::ExposeSecret;

use super::env_value::BadEnvValue;
use crate::manifest::{
    DEFAULT_READY_TIMEOUT, EnvValue, Joined, Manifest, ManifestError, ManifestProblem, Permissions,
    Published, ReadyCheck, StarmapFound, TaskName, Unit,
};
use crate::name::{is_quotable, quoted};
use crate::needs::Holder;
use crate::testing::{merged, texts};

mod unit_names;

fn parse(text: &str) -> Result<Manifest, ManifestError> {
    let result = Manifest::parse(text, Path::new("/repo/mxv.toml"));
    crate::manifest::raw::tests::agrees(text, &result);
    result
}

fn problem(text: &str) -> (Option<usize>, ManifestProblem) {
    let error = parse(text).unwrap_err();
    (error.line, error.problem)
}

const APP: &str = r#"
ports = ["api", "web"]

[processes.api]
argv = ["cargo", "run", "--bin", "api"]
env = { RUST_LOG = "info" }
ports = { PORT = "api" }
listen = "api"
ready = { timeout_seconds = 120 }

[processes.worker]
argv = ["cargo", "run", "--bin", "worker"]
depends_on = ["api"]

[processes.web]
argv = ["sh", "-c", "exec npm run dev -- --port \"$PORT\""]
cwd = "web"
ports = { PORT = "web", API_PORT = "api" }
listen = "web"
depends_on = ["api"]
"#;

#[test]
fn a_manifest_of_three_processes_parses_with_its_defaults() {
    let manifest = parse(APP).unwrap();
    assert_eq!(manifest.ports, ["api", "web"]);
    let server = &manifest.processes["api"];
    assert_eq!(server.argv.words()[0], "cargo");
    assert_eq!(server.cwd, PathBuf::from("."));
    assert_eq!(server.env["RUST_LOG"], "info");
    assert_eq!(server.ports["PORT"], "api");
    assert_eq!(server.listen.as_deref(), Some("api"));
    let ready = server.ready.as_ref().unwrap();
    assert_eq!(ready.check, ReadyCheck::Port("api".to_owned()));
    assert_eq!(ready.timeout, Duration::from_secs(120));
    let web = &manifest.processes["web"];
    assert_eq!(web.cwd, PathBuf::from("web"));
    assert_eq!(web.ready.as_ref().unwrap().timeout, DEFAULT_READY_TIMEOUT);
    assert_eq!(texts(&web.depends_on), ["api"]);
    assert_eq!(manifest.warnings, Vec::<String>::new());
}

#[test]
fn an_empty_manifest_declares_no_ports_and_no_processes() {
    let manifest = parse("").unwrap();
    assert!(manifest.ports.is_empty());
    assert!(manifest.processes.is_empty());
}

#[test]
fn an_unknown_top_level_key_fails_and_names_the_key_and_its_line() {
    let (line, problem) = problem("ports = []\nprocess = 1\n");
    assert_eq!(line, Some(2));
    assert_eq!(
        problem,
        ManifestProblem::UnknownKey {
            key: Some("process".to_owned())
        }
    );
}

#[test]
fn a_top_level_table_of_another_tool_is_accepted_and_left_alone() {
    let manifest = parse(
        "ports = [\"api\"]\n\n[app]\nname = \"reading-list\"\n\n[needs.db]\nkind = \"postgres\"\n\n[release]\nchannel = \"beta\"\n\n[[steps]]\nrun = \"make\"\n",
    )
    .unwrap();
    assert_eq!(manifest.ports, ["api"]);
    assert!(manifest.processes.is_empty());
}

#[test]
fn an_unknown_top_level_key_that_is_not_a_table_fails_and_names_the_key_and_its_line() {
    let (line, problem) = problem("ports = []\nport = [\"api\"]\n");
    assert_eq!(line, Some(2));
    assert_eq!(
        problem,
        ManifestProblem::UnknownKey {
            key: Some("port".to_owned())
        }
    );
}

#[test]
fn a_table_named_like_one_of_mxvs_own_belongs_to_another_tool() {
    let manifest = parse("[process.api]\nargv = [\"true\"]\n").unwrap();
    assert!(manifest.processes.is_empty());
}

#[test]
fn phases_process_table_parses_with_a_warning_that_mxv_runs_another_table() {
    let manifest = parse("ports = []\n\n[process.api]\nargv = [\"true\"]\n").unwrap();
    assert_eq!(
        manifest.warnings,
        [
            "\"/repo/mxv.toml\":3: mxv ignores the table `[process.*]`, which is phase's, and runs only the processes of `[processes.*]`"
        ]
    );
}

#[test]
fn a_misspelt_name_of_one_of_mxvs_tables_parses_with_a_warning_that_names_it() {
    for (written, meant) in [
        ("proceses", "processes"),
        ("Processes", "processes"),
        ("container", "containers"),
        ("disposible", "disposable"),
        ("PORTS", "ports"),
    ] {
        let manifest = parse(&format!("[{written}.web]\nx = 1\n")).unwrap();
        assert_eq!(
            manifest.warnings,
            [format!(
                "\"/repo/mxv.toml\":1: mxv ignores the table `[{written}]`, whose name is close to mxv's `{meant}`, and reads nothing from it"
            )],
            "{written}"
        );
    }
}

#[test]
fn the_tables_of_phase_and_of_other_tools_parse_without_a_warning() {
    let manifest =
        parse("[app]\nname = \"x\"\n[release]\na = 1\n[build]\na = 1\n[deploy]\na = 1\n").unwrap();
    assert_eq!(manifest.warnings, Vec::<String>::new());
}

#[test]
fn a_manifest_reads_its_needs_and_provides_under_the_workspace() {
    let manifest = parse(
        "[processes.daemon]\nargv = [\"true\"]\n\n[needs.dispatcher-http]\nrepo = \"github.com/acme/dispatcher\"\nfrom = \"http\"\n\n[provides.socket]\nkind = \"socket\"\nunit = \"daemon\"\npath = \"run/daemon.sock\"\n",
    )
    .unwrap();
    assert_eq!(manifest.warnings, Vec::<String>::new());
    let declared = &manifest.needs[&Holder::Workspace];
    let needs: Vec<(&str, &str)> = declared
        .needs
        .iter()
        .map(|need| (need.name.as_str(), need.from.as_str()))
        .collect();
    assert_eq!(needs, [("dispatcher-http", "http")]);
    assert_eq!(declared.provides[0].unit, "daemon");
}

#[test]
fn a_manifest_without_needs_or_provides_holds_none() {
    let manifest = parse(APP).unwrap();
    assert!(manifest.needs.is_empty(), "{:?}", manifest.needs);
}

#[test]
fn a_refused_need_parses_with_a_warning_that_names_its_file_line_and_code() {
    let manifest = parse(
        "ports = []\n\n[needs.agent-http]\nrepo = \"github.com/acme/agent\"\nfrom = \"http\"\nas = \"AGENT_URL\"\n",
    )
    .unwrap();
    let [warning] = manifest.warnings.as_slice() else {
        panic!("{:?}", manifest.warnings);
    };
    assert!(
        warning.starts_with("\"/repo/mxv.toml\":3: mxv::needs::moved: "),
        "{warning}"
    );
    assert!(manifest.needs.is_empty(), "{:?}", manifest.needs);
}

#[test]
fn a_need_for_a_shared_service_parses_with_the_service_keys_warning() {
    let manifest = parse("[needs.db]\nkind = \"postgres\"\n").unwrap();
    let [warning] = manifest.warnings.as_slice() else {
        panic!("{:?}", manifest.warnings);
    };
    assert!(
        warning.starts_with("\"/repo/mxv.toml\":1: mxv::needs::service_keys: "),
        "{warning}"
    );
}

#[test]
fn a_provide_may_name_a_unit_of_a_manifest_that_the_file_joins() {
    let joined = Joined {
        units: vec!["shelf-web".to_owned()],
        ..Joined::default()
    };
    let manifest = Manifest::parse_joining(
        "[provides.socket]\nkind = \"socket\"\nunit = \"shelf-web\"\npath = \"web.sock\"\n",
        Path::new("/repo/mxv.toml"),
        &joined,
    )
    .unwrap();
    assert_eq!(manifest.warnings, Vec::<String>::new());
}

#[test]
fn a_misspelt_needs_table_parses_with_a_warning_that_names_mxvs_table() {
    let manifest = parse("[need.db]\nrepo = \"x\"\n").unwrap();
    assert_eq!(
        manifest.warnings,
        [
            "\"/repo/mxv.toml\":1: mxv ignores the table `[need]`, whose name is close to mxv's `needs`, and reads nothing from it"
        ]
    );
}

#[test]
fn a_renamed_manifest_keeps_its_needs() {
    let manifest =
        parse("[needs.dispatcher-http]\nrepo = \"github.com/acme/dispatcher\"\nfrom = \"http\"\n")
            .unwrap();
    let renamed = merged(&manifest, "shelf");
    assert_eq!(renamed.needs, manifest.needs);
}

#[test]
fn a_file_that_is_not_toml_fails_even_inside_another_tools_table() {
    let (line, problem) = problem("ports = []\n[app]\nname = \n");
    assert_eq!(line, Some(3));
    assert!(
        matches!(problem, ManifestProblem::Invalid { .. }),
        "{problem:?}"
    );
}

#[test]
fn an_unknown_key_of_a_process_fails_and_names_the_key_and_its_line() {
    let (line, problem) = problem("[processes.a]\nargv = [\"true\"]\ncommand = \"true\"\n");
    assert_eq!(line, Some(3));
    assert_eq!(
        problem,
        ManifestProblem::UnknownKey {
            key: Some("command".to_owned())
        }
    );
}

#[test]
fn an_unknown_key_of_a_readiness_check_fails_and_names_the_key_and_its_line() {
    let (line, problem) = problem(
        "ports = [\"api\"]\n[processes.a]\nargv = [\"true\"]\nready = { port = \"api\", http = \"/\" }\n",
    );
    assert_eq!(line, Some(4));
    assert_eq!(
        problem,
        ManifestProblem::UnknownKey {
            key: Some("http".to_owned())
        }
    );
}

#[test]
fn the_reserved_section_actions_fails_with_its_name_and_line() {
    let (line, problem) = problem("ports = []\n\n[actions.db]\nimage = \"x\"\n");
    assert_eq!(line, Some(3));
    assert_eq!(
        problem,
        ManifestProblem::Reserved {
            section: "actions".to_owned()
        }
    );
}

#[test]
fn text_that_is_not_toml_fails_as_invalid_with_its_line() {
    let (line, problem) = problem("ports = []\n[processes.a\n");
    assert_eq!(line, Some(2));
    assert!(matches!(problem, ManifestProblem::Invalid { .. }));
}

#[test]
fn text_that_is_not_toml_is_named_by_its_line_and_the_syntax_code_alone() {
    let (line, problem) = problem("ports = []\n[processes.a\n");
    assert_eq!(line, Some(2));
    assert_eq!(
        problem,
        ManifestProblem::Invalid {
            message: "is not valid TOML (toml::syntax)".to_owned()
        }
    );
}

/// The message of the manifest error that `text` fails with.
fn line_and_message(text: &str) -> (Option<usize>, String) {
    match problem(text) {
        (line, ManifestProblem::Invalid { message }) => (line, message),
        (_, other) => panic!("{other:?}"),
    }
}

#[test]
fn a_check_string_where_an_array_belongs_is_named_by_its_line_key_path_and_code_without_its_value()
{
    let (line, message) = line_and_message(
        "[secrets.op]\ncheck = \"op read op://acme-vault/acme-item/SENTINEL\"\nsign_in = \"op signin\"\n",
    );

    assert_eq!(line, Some(2));
    assert_eq!(
        message,
        "`secrets.op.check` holds a value of the wrong type (toml::invalid_type)"
    );
    for leaked in ["op read", "op://", "acme-vault", "acme-item", "SENTINEL"] {
        assert!(!message.contains(leaked), "{leaked} in {message}");
    }
}

#[test]
fn a_bare_reference_where_an_argv_belongs_is_named_without_the_reference() {
    let (line, message) = line_and_message(
        "[processes.\"harness/runner\"]\nargv = \"op://acme-staging/harness-client/CLIENT_SECRET\"\n",
    );

    assert_eq!(line, Some(2));
    assert_eq!(
        message,
        "`processes.<a key that is not a name>.argv` holds a value of the wrong type (toml::invalid_type)"
    );
    for leaked in ["op://", "acme-staging", "harness-client", "CLIENT_SECRET"] {
        assert!(!message.contains(leaked), "{leaked} in {message}");
    }
}

#[test]
fn an_env_literal_of_the_wrong_type_is_named_without_its_value() {
    let (line, message) =
        line_and_message("[processes.a]\nargv = [\"true\"]\nenv = { API_TOKEN = 9876543210 }\n");

    assert_eq!(line, Some(3));
    assert_eq!(
        message,
        "`processes.a.env.API_TOKEN` holds a value of the wrong type (toml::invalid_type)"
    );
    assert!(!message.contains("9876543210"), "{message}");
}

#[test]
fn a_wrong_item_of_an_array_is_named_by_its_index() {
    let (line, message) = line_and_message("[processes.a]\nargv = [\"true\", 4242]\n");

    assert_eq!(line, Some(2));
    assert_eq!(
        message,
        "`processes.a.argv[1]` holds a value of the wrong type (toml::invalid_type)"
    );
    assert!(!message.contains("4242"), "{message}");
}

#[test]
fn a_process_without_argv_fails_as_invalid() {
    let (_, message) = line_and_message("[processes.a]\ncwd = \".\"\n");
    assert_eq!(
        message,
        "`processes.a` lacks the key `argv` (toml::missing_field)"
    );
}

#[test]
fn an_empty_argv_fails_as_invalid_with_its_line() {
    let (line, problem) = problem("[processes.a]\nargv = []\n");
    assert_eq!(line, Some(2));
    assert!(matches!(problem, ManifestProblem::Invalid { .. }));
}

#[test]
fn a_process_declares_its_build_as_separate_words() {
    let manifest =
        parse("[processes.a]\nargv = [\"./a\"]\nbuild = [\"cargo\", \"build\"]\n").unwrap();
    let build = manifest.processes["a"].build.as_ref().unwrap();
    assert_eq!(build.words(), ["cargo", "build"]);
}

#[test]
fn a_process_without_a_build_has_none() {
    let manifest = parse("[processes.a]\nargv = [\"./a\"]\n").unwrap();
    assert_eq!(manifest.processes["a"].build, None);
}

#[test]
fn a_build_waits_for_a_place_unless_its_process_says_gate_false() {
    let gate = |more: &str| {
        let text = format!("[processes.a]\nargv = [\"./a\"]\n{more}");
        let manifest = parse(&text).unwrap();
        // A workspace of several checkouts renames each process.
        let renamed = manifest
            .units_renamed(&|name| format!("app-{name}"))
            .unwrap();
        assert_eq!(
            renamed.processes["app-a"].gate,
            manifest.processes["a"].gate
        );
        manifest.processes["a"].gate
    };
    assert!(gate(""));
    assert!(gate("gate = true\n"));
    assert!(gate("build = [\"make\"]\n"));
    assert!(gate("build = [\"make\"]\ngate = true\n"));
    assert!(!gate("build = [\"make\"]\ngate = false\n"));
}

#[test]
fn gate_false_without_a_build_fails_with_its_line() {
    let (line, problem) = problem("[processes.a]\nargv = [\"true\"]\ngate = false\n");
    assert_eq!(line, Some(3));
    assert!(matches!(
        problem,
        ManifestProblem::Invalid { message } if message.contains("has no `build`")
    ));
}

#[test]
fn an_empty_build_fails_as_invalid_with_its_line() {
    let (line, problem) = problem("[processes.a]\nargv = [\"true\"]\nbuild = []\n");
    assert_eq!(line, Some(3));
    assert!(matches!(problem, ManifestProblem::Invalid { message } if message.contains("build")));
}

#[test]
fn a_build_with_an_empty_program_fails_as_invalid_with_its_line() {
    let (line, problem) = problem("[processes.a]\nargv = [\"true\"]\nbuild = [\"\"]\n");
    assert_eq!(line, Some(3));
    assert!(matches!(problem, ManifestProblem::Invalid { message } if message.contains("build")));
}

#[test]
fn a_port_variable_that_names_an_undeclared_port_fails_with_its_line() {
    let (line, problem) = problem(
        "ports = [\"api\"]\n[processes.a]\nargv = [\"true\"]\nports = { PORT = \"web\" }\n",
    );
    assert_eq!(line, Some(4));
    assert!(matches!(problem, ManifestProblem::Invalid { message } if message.contains("web")));
}

#[test]
fn a_readiness_check_on_an_undeclared_port_fails() {
    let (_, problem) = problem("[processes.a]\nargv = [\"true\"]\nready = { port = \"api\" }\n");
    assert!(matches!(problem, ManifestProblem::Invalid { message } if message.contains("api")));
}

#[test]
fn a_dependency_on_an_undeclared_process_fails_with_its_line() {
    let (line, problem) = problem("[processes.a]\nargv = [\"true\"]\ndepends_on = [\"b\"]\n");
    assert_eq!(line, Some(3));
    assert!(matches!(problem, ManifestProblem::Invalid { message } if message.contains('b')));
}

#[test]
fn a_dependency_cycle_fails_as_invalid() {
    let (_, problem) = problem(
        "[processes.a]\nargv = [\"true\"]\ndepends_on = [\"b\"]\n[processes.b]\nargv = [\"true\"]\ndepends_on = [\"a\"]\n",
    );
    assert!(matches!(problem, ManifestProblem::Invalid { message } if message.contains("cycle")));
}

#[test]
fn a_process_name_with_a_slash_fails_as_invalid() {
    let (_, problem) = problem("[processes.\"a/b\"]\nargv = [\"true\"]\n");
    assert!(matches!(problem, ManifestProblem::Invalid { .. }));
}

#[test]
fn a_cwd_that_leaves_the_repository_fails_as_invalid() {
    for cwd in ["/tmp", "../other", "web/../../x"] {
        let (line, problem) = problem(&format!(
            "[processes.a]\nargv = [\"true\"]\ncwd = \"{cwd}\"\n"
        ));
        assert_eq!(line, Some(3), "{cwd}");
        assert!(matches!(problem, ManifestProblem::Invalid { .. }), "{cwd}");
    }
}

#[test]
fn a_variable_set_both_in_env_and_in_ports_fails_as_invalid() {
    let (_, problem) = problem(
        "ports = [\"api\"]\n[processes.a]\nargv = [\"true\"]\nenv = { PORT = \"1\" }\nports = { PORT = \"api\" }\n",
    );
    assert!(matches!(problem, ManifestProblem::Invalid { message } if message.contains("PORT")));
}

#[test]
fn a_timeout_of_zero_seconds_fails_as_invalid() {
    let (_, problem) = problem(
        "ports = [\"api\"]\n[processes.a]\nargv = [\"true\"]\nready = { port = \"api\", timeout_seconds = 0 }\n",
    );
    assert!(matches!(problem, ManifestProblem::Invalid { .. }));
}

#[test]
fn a_port_declared_twice_fails_as_invalid() {
    let (line, problem) = problem("ports = [\"api\",\n  \"api\"]\n");
    assert_eq!(line, Some(2));
    assert!(matches!(problem, ManifestProblem::Invalid { .. }));
}

#[test]
fn the_start_order_puts_each_dependency_before_its_dependents() {
    let manifest = parse(APP).unwrap();
    assert_eq!(texts(&manifest.units_in_order()), ["api", "web", "worker"]);
}

#[test]
fn the_start_order_of_one_process_includes_its_dependencies() {
    let manifest = parse(APP).unwrap();
    assert_eq!(
        texts(&manifest.start_order(&["web".to_owned()]).unwrap()),
        ["api", "web"]
    );
}

#[test]
fn the_start_order_of_an_unknown_process_returns_its_name() {
    let manifest = parse(APP).unwrap();
    assert_eq!(
        manifest
            .start_order(&["search".to_owned()])
            .unwrap_err()
            .name(),
        "search"
    );
}

#[test]
fn reading_a_checkout_without_a_manifest_returns_none() {
    let dir = tempfile::tempdir().unwrap();
    assert!(Manifest::read(dir.path()).unwrap().is_none());
}

#[test]
fn a_listener_without_ready_waits_for_its_listen_port_with_the_default_timeout() {
    let manifest = parse(APP).unwrap();
    let ready = manifest.processes["web"].ready.as_ref().unwrap();
    assert_eq!(ready.check, ReadyCheck::Port("web".to_owned()));
    assert_eq!(ready.timeout, DEFAULT_READY_TIMEOUT);
    assert_eq!(manifest.processes["worker"].ready, None);
}

#[test]
fn a_listen_port_that_the_process_does_not_receive_fails_with_its_line() {
    let (line, problem) =
        problem("ports = [\"api\"]\n[processes.a]\nargv = [\"a\"]\nlisten = \"api\"\n");
    assert_eq!(line, Some(4));
    assert!(matches!(problem, ManifestProblem::Invalid { message } if message.contains("receive")));
}

#[test]
fn a_port_with_two_listeners_fails_as_invalid() {
    let (_, problem) = problem(
        "ports = [\"api\"]\n[processes.a]\nargv = [\"a\"]\nports = { PORT = \"api\" }\nlisten = \"api\"\n[processes.b]\nargv = [\"b\"]\nports = { PORT = \"api\" }\nlisten = \"api\"\n",
    );
    assert!(
        matches!(&problem, ManifestProblem::Invalid { message } if message.contains("listen")),
        "{problem:?}"
    );
}

#[test]
fn a_ready_port_that_the_process_neither_listens_on_nor_receives_fails() {
    let (line, problem) = problem(
        "ports = [\"api\", \"web\"]\n[processes.a]\nargv = [\"a\"]\nports = { PORT = \"api\" }\nready = { port = \"web\" }\n",
    );
    assert_eq!(line, Some(5));
    assert!(matches!(problem, ManifestProblem::Invalid { .. }));
}

#[test]
fn a_ready_table_without_a_port_or_a_listen_port_fails() {
    let (_, problem) = problem("[processes.a]\nargv = [\"a\"]\nready = { timeout_seconds = 5 }\n");
    assert!(matches!(problem, ManifestProblem::Invalid { .. }));
}

#[test]
fn a_manifest_of_version_1_parses_and_a_higher_version_fails_as_newer() {
    assert!(parse("version = 1\n").is_ok());
    let (line, problem) = problem("\nversion = 2\n");
    assert_eq!(line, Some(2));
    assert_eq!(problem, ManifestProblem::Newer { version: 2 });
    assert!(matches!(
        self::problem("version = 0\n").1,
        ManifestProblem::Invalid { .. }
    ));
}

#[test]
fn a_cwd_that_leaves_the_repository_through_a_symbolic_link_fails_on_read() {
    let dir = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(outside.path(), dir.path().join("web")).unwrap();
    crate::testing::write(
        dir.path().join("mxv.toml"),
        "[processes.web]\nargv = [\"true\"]\ncwd = \"web\"\n",
    );
    let error = Manifest::read(dir.path()).unwrap_err();
    assert!(
        matches!(&error.problem, ManifestProblem::Invalid { message } if message.contains("symbolic link")),
        "{error:?}"
    );
}

const WITH_CONTAINERS: &str = r#"
ports = ["api", "dynamodb", "localstack"]

[containers.dynamodb]
image = "amazon/dynamodb-local:2.5.4"
command = ["-jar", "DynamoDBLocal.jar", "-sharedDb", "-dbPath", "/data"]
ports = { 8000 = "dynamodb" }
volumes = { data = "/data" }

[containers.localstack]
image = "localstack/localstack:4.0.3"
env = { SERVICES = "s3,sqs" }
ports = { 4566 = "localstack" }
ready = { timeout_seconds = 90 }

[processes.api]
argv = ["cargo", "run", "--bin", "api"]
ports = { PORT = "api", DYNAMODB_PORT = "dynamodb", LOCALSTACK_PORT = "localstack" }
listen = "api"
depends_on = ["dynamodb", "localstack"]
"#;

fn container_problem(body: &str) -> (Option<usize>, ManifestProblem) {
    problem(&format!(
        "ports = [\"db\", \"other\"]\n\n[containers.db]\n{body}"
    ))
}

fn invalid_message(body: &str) -> String {
    let problem = container_problem(body).1;
    let ManifestProblem::Invalid { message } = problem else {
        panic!("expected an invalid manifest, got {problem:?}");
    };
    message
}

#[test]
fn a_manifest_of_containers_and_a_process_parses_with_the_containers_defaults() {
    let manifest = parse(WITH_CONTAINERS).unwrap();
    let dynamodb = &manifest.containers["dynamodb"];
    assert_eq!(dynamodb.image, "amazon/dynamodb-local:2.5.4");
    assert_eq!(dynamodb.command.as_ref().unwrap()[0], "-jar");
    assert_eq!(
        dynamodb.ports,
        [Published {
            container: 8000,
            port: "dynamodb".to_owned()
        }]
    );
    assert_eq!(dynamodb.volumes["data"], "/data");
    let ready = dynamodb.ready.as_ref().unwrap();
    assert_eq!(ready.check, ReadyCheck::Port("dynamodb".to_owned()));
    assert_eq!(ready.timeout, DEFAULT_READY_TIMEOUT);
    let localstack = &manifest.containers["localstack"];
    assert!(localstack.command.is_none());
    assert_eq!(localstack.env["SERVICES"], "s3,sqs");
    assert_eq!(
        localstack.ready.as_ref().unwrap().timeout,
        Duration::from_secs(90)
    );
}

#[test]
fn the_start_order_puts_the_containers_that_a_process_depends_on_first() {
    let manifest = parse(WITH_CONTAINERS).unwrap();
    assert_eq!(
        texts(&manifest.start_order(&["api".to_owned()]).unwrap()),
        ["dynamodb", "localstack", "api"]
    );
    assert_eq!(
        manifest.unit("dynamodb"),
        Some(Unit::Container(&manifest.containers["dynamodb"]))
    );
    assert_eq!(
        manifest.unit("api"),
        Some(Unit::Process(&manifest.processes["api"]))
    );
    assert_eq!(manifest.unit("search"), None);
}

#[test]
fn a_container_may_depend_on_a_process() {
    let manifest = parse(
        "ports = [\"db\"]\n\n[processes.seed]\nargv = [\"true\"]\n\n[containers.db]\nimage = \"busybox:1.37.0\"\nports = { 80 = \"db\" }\ndepends_on = [\"seed\"]\n",
    )
    .unwrap();
    assert_eq!(texts(&manifest.units_in_order()), ["seed", "db"]);
}

#[test]
fn an_image_without_a_tag_or_with_the_latest_tag_fails_as_unpinned() {
    for image in ["busybox", "busybox:latest", "localhost:5000/busybox"] {
        let message = invalid_message(&format!("image = \"{image}\"\n"));
        assert!(message.contains("pin"), "{image}: {message}");
    }
}

#[test]
fn an_image_pinned_by_digest_or_by_a_registry_and_tag_parses() {
    for image in [
        "busybox@sha256:2919d0172f7524b2d8df9e50066a682669e6d170ac0f6a49676d54358fe970b5",
        "localhost:5000/team/busybox:1.37.0",
    ] {
        let text = format!("[containers.db]\nimage = \"{image}\"\n");
        assert_eq!(parse(&text).unwrap().containers["db"].image, image);
    }
}

#[test]
fn an_image_that_starts_with_a_dash_fails_as_invalid() {
    let message = invalid_message("image = \"--privileged:1\"\n");
    assert!(message.contains("image"), "{message}");
}

#[test]
fn a_container_without_an_image_fails_as_invalid() {
    let (line, problem) = container_problem("ports = { 80 = \"db\" }\n");
    assert_eq!(line, Some(3));
    assert!(matches!(problem, ManifestProblem::Invalid { .. }));
}

#[test]
fn a_container_port_that_is_not_a_number_from_1_to_65535_fails_with_its_line() {
    for key in ["0", "65536", "http"] {
        let (line, problem) = container_problem(&format!(
            "image = \"busybox:1.37.0\"\nports = {{ {key} = \"db\" }}\n"
        ));
        assert_eq!(line, Some(5), "{key}");
        assert!(matches!(problem, ManifestProblem::Invalid { .. }), "{key}");
    }
}

#[test]
fn a_container_that_publishes_an_undeclared_port_fails_with_its_line() {
    let (line, _) = container_problem("image = \"busybox:1.37.0\"\nports = { 80 = \"nope\" }\n");
    assert_eq!(line, Some(5));
}

#[test]
fn a_port_that_a_container_publishes_and_a_process_listens_on_fails_as_two_listeners() {
    let (_, problem) = problem(
        "ports = [\"db\"]\n\n[containers.db]\nimage = \"busybox:1.37.0\"\nports = { 80 = \"db\" }\n\n[processes.api]\nargv = [\"true\"]\nports = { PORT = \"db\" }\nlisten = \"db\"\n",
    );
    let ManifestProblem::Invalid { message } = problem else {
        panic!("{problem:?}");
    };
    assert!(message.contains("at most one listener"), "{message}");
}

#[test]
fn a_container_and_a_process_with_one_name_fail_as_invalid() {
    let (_, problem) = problem(
        "[containers.db]\nimage = \"busybox:1.37.0\"\n\n[processes.db]\nargv = [\"true\"]\n",
    );
    let ManifestProblem::Invalid { message } = problem else {
        panic!("{problem:?}");
    };
    assert!(
        message.contains("both a process and a container"),
        "{message}"
    );
}

#[test]
fn a_volume_path_that_is_not_absolute_or_holds_a_colon_fails_as_invalid() {
    for path in ["data", "/data:ro", "/data,x"] {
        let message = invalid_message(&format!(
            "image = \"busybox:1.37.0\"\nvolumes = {{ data = \"{path}\" }}\n"
        ));
        assert!(message.contains("volume"), "{path}: {message}");
    }
}

#[test]
fn a_volume_name_with_a_slash_fails_as_invalid() {
    let message =
        invalid_message("image = \"busybox:1.37.0\"\nvolumes = { \"a/b\" = \"/data\" }\n");
    assert!(message.contains("volume"), "{message}");
}

/// Returns the line and the problem of a container with one volume and
/// `owner = <value>`, whose key is on line 6 of the manifest.
fn owner_problem(value: &str) -> (Option<usize>, ManifestProblem) {
    container_problem(&format!(
        "image = \"busybox:1.37.0\"\nvolumes = {{ data = \"/data\" }}\nowner = {value}\n"
    ))
}

#[test]
fn a_container_owner_that_is_a_numeric_uid_a_uid_gid_or_keep_is_read_unchanged() {
    for owner in ["999", "999:999", "0", "0:0", "4294967294:1", "keep"] {
        let manifest = parse(&format!(
            "[containers.db]\nimage = \"busybox:1.37.0\"\nvolumes = {{ data = \"/data\" }}\nowner = \"{owner}\"\n"
        ))
        .unwrap();
        assert_eq!(manifest.containers["db"].owner.as_deref(), Some(owner));
    }
}

#[test]
fn a_container_without_an_owner_key_has_no_owner() {
    let manifest =
        parse("[containers.db]\nimage = \"busybox:1.37.0\"\nvolumes = { data = \"/data\" }\n")
            .unwrap();
    assert_eq!(manifest.containers["db"].owner, None);
}

#[test]
fn a_container_owner_that_names_a_user_or_a_group_fails_as_invalid_on_its_line() {
    for owner in ["postgres", "postgres:postgres", "999:staff", "app:999"] {
        let (line, problem) = owner_problem(&format!("\"{owner}\""));
        assert_eq!(line, Some(6), "{owner}");
        let ManifestProblem::Invalid { message } = problem else {
            panic!("{owner}: expected an invalid manifest, got {problem:?}");
        };
        assert!(message.contains(&quoted(owner).to_string()), "{message}");
        assert_eq!(message.contains(owner), is_quotable(owner), "{message}");
        assert!(message.contains("`db`"), "{message}");
        assert!(message.contains("keep"), "{message}");
    }
}

#[test]
fn a_malformed_container_owner_fails_as_invalid_on_its_line() {
    for owner in [
        "",
        "999:",
        ":999",
        "+999",
        "-1",
        " 999",
        "999:999:999",
        "KEEP",
        "4294967296",
    ] {
        let (line, problem) = owner_problem(&format!("\"{owner}\""));
        assert_eq!(line, Some(6), "{owner:?}");
        assert!(
            matches!(problem, ManifestProblem::Invalid { .. }),
            "{owner:?}: {problem:?}"
        );
    }
}

#[test]
fn a_container_owner_with_the_id_that_chown_reads_as_unchanged_fails_as_invalid_on_its_line() {
    for owner in ["4294967295", "4294967295:0", "0:4294967295"] {
        let (line, problem) = owner_problem(&format!("\"{owner}\""));
        assert_eq!(line, Some(6), "{owner}");
        assert!(
            matches!(problem, ManifestProblem::Invalid { .. }),
            "{owner}: {problem:?}"
        );
    }
}

#[test]
fn a_container_owner_that_is_not_a_string_fails_on_its_line() {
    let (line, _) = owner_problem("999");
    assert_eq!(line, Some(6));
}

#[test]
fn a_container_owner_on_a_container_that_mounts_no_volume_fails_as_invalid_on_its_line() {
    for owner in ["999:999", "keep"] {
        let (line, problem) = container_problem(&format!(
            "image = \"busybox:1.37.0\"\nowner = \"{owner}\"\n"
        ));
        assert_eq!(line, Some(5), "{owner}");
        let ManifestProblem::Invalid { message } = problem else {
            panic!("{owner}: expected an invalid manifest, got {problem:?}");
        };
        assert!(message.contains("no volume"), "{message}");
    }
}

#[test]
fn a_ready_table_of_a_container_that_publishes_two_ports_must_name_one() {
    let message = invalid_message(
        "image = \"busybox:1.37.0\"\nports = { 80 = \"db\", 81 = \"other\" }\nready = { timeout_seconds = 5 }\n",
    );
    assert!(message.contains("ready"), "{message}");
    let manifest = parse(
        "ports = [\"db\", \"other\"]\n\n[containers.db]\nimage = \"busybox:1.37.0\"\nports = { 80 = \"db\", 81 = \"other\" }\nready = { port = \"other\" }\n",
    )
    .unwrap();
    assert_eq!(
        manifest.containers["db"].ready.as_ref().unwrap().check,
        ReadyCheck::Port("other".to_owned())
    );
}

#[test]
fn a_container_ready_port_that_it_does_not_publish_fails() {
    let message = invalid_message(
        "image = \"busybox:1.37.0\"\nports = { 80 = \"db\" }\nready = { port = \"other\" }\n",
    );
    assert!(message.contains("publish"), "{message}");
}

#[test]
fn a_container_that_publishes_no_port_has_no_readiness_check() {
    let manifest = parse("[containers.db]\nimage = \"busybox:1.37.0\"\n").unwrap();
    assert!(manifest.containers["db"].ready.is_none());
}

#[test]
fn an_unknown_key_of_a_container_fails_and_names_the_key() {
    let (_, problem) = container_problem("image = \"busybox:1.37.0\"\nbinds = []\n");
    assert_eq!(
        problem,
        ManifestProblem::UnknownKey {
            key: Some("binds".to_owned())
        }
    );
}

#[test]
fn a_container_name_or_a_volume_name_with_a_dot_fails_as_invalid() {
    let (_, problem) = problem("[containers.\"db.x\"]\nimage = \"busybox:1.37.0\"\n");
    assert!(
        matches!(problem, ManifestProblem::Invalid { .. }),
        "{problem:?}"
    );
    let message =
        invalid_message("image = \"busybox:1.37.0\"\nvolumes = { \"data.x\" = \"/data\" }\n");
    assert!(message.contains("volume"), "{message}");
}

#[test]
fn a_container_ready_table_with_a_log_pattern_fails_as_invalid() {
    let message = invalid_message(
        "image = \"busybox:1.37.0\"\nports = { 80 = \"db\" }\nready = { log = \"ready\" }\n",
    );
    assert!(message.contains("`log`"), "{message}");
}

#[test]
fn an_env_value_names_host_ports_with_port_placeholders_and_doubles_braces_for_literal_ones() {
    let manifest = parse(
        "ports = [\"api\", \"db\"]\n[processes.a]\nargv = [\"true\"]\nenv = { API_URL = \"http://127.0.0.1:{port.api}/v1\", DB = \"{port.db}\", JSON = \"{{\\\"a\\\": 1}}\", PLAIN = \"info\" }\n",
    )
    .unwrap();
    let env = &manifest.processes["a"].env;
    let ports = BTreeMap::from([("api".to_owned(), 24001), ("db".to_owned(), 24002)]);
    assert_eq!(env["API_URL"].render(&ports), "http://127.0.0.1:24001/v1");
    assert_eq!(env["DB"].render(&ports), "24002");
    assert_eq!(env["JSON"].render(&ports), "{\"a\": 1}");
    assert_eq!(env["PLAIN"].render(&ports), "info");
    assert_eq!(env["PLAIN"], "info");
    assert_eq!(env["API_URL"].ports().collect::<Vec<_>>(), ["api"]);
}

#[test]
fn a_port_placeholder_that_names_an_undeclared_port_fails_with_its_line() {
    let (line, problem) = problem(
        "ports = [\"api\"]\n[processes.a]\nargv = [\"true\"]\nenv = { URL = \"127.0.0.1:{port.web}\" }\n",
    );
    assert_eq!(line, Some(4));
    assert!(matches!(problem, ManifestProblem::Invalid { message } if message.contains("`web`")));
}

#[test]
fn a_brace_that_opens_no_port_placeholder_fails_with_its_line() {
    for value in ["{api}", "{port.api", "a}b", "{port.}", "{ port.api }"] {
        let (line, problem) = problem(&format!(
            "ports = [\"api\"]\n[processes.a]\nargv = [\"true\"]\nenv = {{ URL = \"{value}\" }}\n"
        ));
        assert_eq!(line, Some(4), "{value}");
        assert!(
            matches!(&problem, ManifestProblem::Invalid { message } if message.contains("`URL`")),
            "{value}: {problem:?}"
        );
    }
}

#[test]
fn an_env_value_reads_doubled_braces_as_literals_and_single_braces_as_port_placeholders() {
    let ports = BTreeMap::from([("api".to_owned(), 1)]);
    let cases = [
        ("", ""),
        ("plain", "plain"),
        ("{{", "{"),
        ("}}", "}"),
        ("a{{b}}c", "a{b}c"),
        ("{{}}", "{}"),
        ("{port.api}", "1"),
        ("x{port.api}y", "x1y"),
        ("{port.api}tail", "1tail"),
        ("head{port.api}", "head1"),
        ("{port.api}{port.api}", "11"),
        ("{{port.api}}", "{port.api}"),
        ("{{{port.api}}}", "{1}"),
        ("{port.api}}}", "1}"),
        ("é{port.api}ü", "é1ü"),
    ];
    for (text, rendered) in cases {
        let value = EnvValue::parse(text).unwrap_or_else(|reason| panic!("{text}: {reason:?}"));
        assert_eq!(value.render(&ports), rendered, "{text}");
        assert_eq!(value, text, "{text}");
    }
}

#[test]
fn a_doubled_brace_around_a_port_placeholder_is_literal_text_beside_a_real_placeholder() {
    let manifest = parse(
        "ports = [\"api\"]\n[processes.a]\nargv = [\"true\"]\nenv = { URL = \"{{port.api}}={port.api}\" }\n",
    )
    .unwrap();
    let url = &manifest.processes["a"].env["URL"];
    let ports = BTreeMap::from([("api".to_owned(), 24001)]);
    assert_eq!(url.render(&ports), "{port.api}=24001");
    assert_eq!(url.ports().collect::<Vec<_>>(), ["api"]);
}

#[test]
fn an_env_variable_name_is_an_ascii_letter_or_underscore_then_letters_digits_and_underscores() {
    for name in ["A", "_", "LOG", "a1_b"] {
        let manifest = parse(&format!(
            "[processes.a]\nargv = [\"true\"]\nenv = {{ \"{name}\" = \"x\" }}\n"
        ))
        .unwrap_or_else(|error| panic!("{name}: {error:?}"));
        assert_eq!(manifest.processes["a"].env[name], "x", "{name}");
    }
    for name in ["", "1A", "A-B", "A=B", "É", "A B"] {
        let (line, problem) = problem(&format!(
            "[processes.a]\nargv = [\"true\"]\nenv = {{ \"{name}\" = \"x\" }}\n"
        ));
        assert_eq!(line, Some(3), "{name}");
        assert!(
            matches!(&problem, ManifestProblem::Invalid { message } if *message == format!("{} of `a` is not an environment variable name", quoted(name))),
            "{name}: {problem:?}"
        );
    }
}

#[test]
fn a_readiness_check_on_a_log_pattern_needs_no_port() {
    let manifest = parse(
        "[processes.worker]\nargv = [\"cargo\", \"run\", \"--bin\", \"worker\"]\nready = { log = \"^worker ready\", timeout_seconds = 300 }\n",
    )
    .unwrap();
    let ready = manifest.processes["worker"].ready.as_ref().unwrap();
    assert_eq!(ready.timeout, Duration::from_secs(300));
    let ReadyCheck::Log(pattern) = &ready.check else {
        panic!("{:?}", ready.check);
    };
    assert_eq!(pattern.as_str(), "^worker ready");
    assert!(pattern.is_match("worker ready on queue jobs"));
    assert!(!pattern.is_match("compiling worker ready"));
}

#[test]
fn a_readiness_check_with_both_a_port_and_a_log_pattern_fails_with_its_line() {
    let (line, problem) = problem(
        "ports = [\"api\"]\n[processes.a]\nargv = [\"true\"]\nports = { PORT = \"api\" }\nready = { port = \"api\", log = \"ready\" }\n",
    );
    assert_eq!(line, Some(5));
    assert!(matches!(problem, ManifestProblem::Invalid { message } if message.contains("log")));
}

#[test]
fn a_log_pattern_that_is_not_a_regular_expression_fails_with_its_line() {
    let (line, problem) = problem("[processes.a]\nargv = [\"true\"]\nready = { log = \"(\" }\n");
    assert_eq!(line, Some(3));
    assert!(
        matches!(&problem, ManifestProblem::Invalid { message } if message.contains("regular expression") && message.contains("unclosed group") && !message.contains('\n')),
        "{problem:?}"
    );
}

#[test]
fn an_empty_log_pattern_fails_with_its_line_and_names_the_process() {
    let (line, problem) = problem("[processes.a]\nargv = [\"true\"]\nready = { log = \"\" }\n");
    assert_eq!(line, Some(3));
    assert!(
        matches!(&problem, ManifestProblem::Invalid { message } if message.contains("`a`") && message.contains("is empty")),
        "{problem:?}"
    );
}

#[test]
fn the_env_values_of_processes_and_containers_print_as_redacted_and_render_for_the_environment() {
    let manifest = parse(
        "ports = [\"api\"]\n[processes.a]\nargv = [\"true\"]\nenv = { TOKEN = \"s3cret-{port.api}\" }\n[containers.db]\nimage = \"busybox:1.37.0\"\nenv = { PASSWORD = \"hunter2-secret\" }\n",
    )
    .unwrap();
    let printed = format!("{manifest:?}");
    assert!(!printed.contains("s3cret"), "{printed}");
    assert!(!printed.contains("hunter2"), "{printed}");
    assert!(printed.contains("<redacted>"), "{printed}");
    let token = &manifest.processes["a"].env["TOKEN"];
    assert_eq!(format!("{token:?}"), "<redacted>");
    let ports = BTreeMap::from([("api".to_owned(), 24001)]);
    let rendered = token.render(&ports);
    assert_eq!(format!("{rendered:?}"), "<redacted>");
    assert_eq!(rendered.expose_secret(), "s3cret-24001");
    assert_eq!(
        manifest.containers["db"].env["PASSWORD"].expose_secret(),
        "hunter2-secret"
    );
}

#[test]
fn a_manifest_declares_disposable_paths_and_directories_to_clone_as_globs() {
    let manifest = parse(
        r#"
disposable = ["web/test-results/", "coverage/"]
clone_on_new = ["node_modules/", "web/.venv/"]
"#,
    )
    .unwrap();
    let disposable: Vec<&str> = manifest
        .disposable
        .iter()
        .map(|glob| glob.as_str())
        .collect();
    assert_eq!(disposable, ["web/test-results/", "coverage/"]);
    let cloned: Vec<&str> = manifest
        .clone_on_new
        .iter()
        .map(|glob| glob.as_str())
        .collect();
    assert_eq!(cloned, ["node_modules/", "web/.venv/"]);
}

#[test]
fn a_manifest_without_globs_declares_no_disposable_paths_and_no_directories_to_clone() {
    let manifest = parse("").unwrap();
    assert!(manifest.disposable.is_empty());
    assert!(manifest.clone_on_new.is_empty());
}

#[test]
fn an_absolute_disposable_glob_fails_as_invalid_with_its_line() {
    let (line, problem) =
        problem("ports = []\ndisposable = [\n  \"web/\",\n  \"/tmp/cache/\",\n]\n");
    assert_eq!(line, Some(4));
    let ManifestProblem::Invalid { message } = problem else {
        panic!("{problem:?}");
    };
    assert!(message.contains("/tmp/cache/"), "{message}");
    assert!(message.contains("absolute"), "{message}");
}

#[test]
fn a_disposable_glob_that_leaves_the_repository_fails_as_invalid_with_its_line() {
    let (line, problem) = problem("disposable = [\"../other/target/\"]\n");
    assert_eq!(line, Some(1));
    assert!(
        matches!(problem, ManifestProblem::Invalid { .. }),
        "{problem:?}"
    );
}

#[test]
fn a_clone_glob_that_names_target_fails_as_invalid_with_its_line() {
    let (line, problem) = problem("\nclone_on_new = [\"target/\"]\n");
    assert_eq!(line, Some(2));
    let ManifestProblem::Invalid { message } = problem else {
        panic!("{problem:?}");
    };
    assert!(message.contains("target"), "{message}");
}

#[test]
fn a_clone_glob_that_leaves_the_repository_fails_as_invalid() {
    let (_, problem) = problem("clone_on_new = [\"../node_modules/\"]\n");
    assert!(
        matches!(problem, ManifestProblem::Invalid { .. }),
        "{problem:?}"
    );
}

#[test]
fn a_disposable_glob_that_could_match_any_ignored_path_fails_as_invalid_with_its_line() {
    for glob in ["*", "**", "**/*", "*/", "?*", ".env"] {
        let (line, problem) = problem(&format!("ports = []\ndisposable = [{glob:?}]\n"));
        assert_eq!(line, Some(2), "{glob}");
        let ManifestProblem::Invalid { message } = problem else {
            panic!("{glob}: {problem:?}");
        };
        assert!(message.contains("directory"), "{message}");
        assert!(
            message.contains("only the config file's `disposable`"),
            "{message}"
        );
    }
}

#[test]
fn a_clone_glob_that_could_match_any_ignored_directory_fails_as_invalid() {
    let (line, problem) = problem("clone_on_new = [\"*/\"]\n");
    assert_eq!(line, Some(1));
    let ManifestProblem::Invalid { message } = problem else {
        panic!("{problem:?}");
    };
    assert!(!message.contains("config file"), "{message}");
}

/// The manifest of an application whose four processes each run under the
/// sandbox, with the containers that two of them use.
const SANDBOXED: &str = r#"
ports = ["auth", "api", "web", "dynamodb", "localstack"]

[containers.dynamodb]
image = "amazon/dynamodb-local:2.5.4"
ports = { 8000 = "dynamodb" }

[containers.localstack]
image = "localstack/localstack:4.0.3"
ports = { 4566 = "localstack" }

[processes.auth]
argv = ["cargo", "run", "--bin", "auth"]
ports = { PORT = "auth" }
listen = "auth"
permissions = { write = ["target"], listen = ["auth"] }

[processes.server]
argv = ["cargo", "run", "--bin", "server"]
ports = { PORT = "api", AUTH_PORT = "auth", DYNAMODB_PORT = "dynamodb", LOCALSTACK_PORT = "localstack" }
listen = "api"
depends_on = ["auth", "dynamodb", "localstack"]

[processes.server.permissions]
write = ["target"]
listen = ["api"]
connect = ["auth", "dynamodb", "localstack"]

[processes.worker]
argv = ["cargo", "run", "--bin", "worker"]
ports = { DYNAMODB_PORT = "dynamodb", LOCALSTACK_PORT = "localstack" }
ready = { log = "^worker ready" }
depends_on = ["dynamodb", "localstack"]
permissions = { write = ["target"], connect = ["dynamodb", "localstack"] }

[processes.web]
argv = ["pnpm", "run", "dev"]
cwd = "web"
ports = { PORT = "web", API_PORT = "api", AUTH_PORT = "auth" }
listen = "web"
depends_on = ["server", "auth"]
permissions = { write = ["web/node_modules/.vite"], listen = ["web"], connect = ["server", "auth"] }
"#;

/// Returns a manifest whose process `app` listens on `api`, receives
/// `other` and depends on the container `db`, with the permissions table
/// `permissions`, which starts on line 12.
fn with_permissions(permissions: &str) -> String {
    format!(
        "ports = [\"api\", \"other\", \"db\", \"spare\"]\n\n[containers.db]\nimage = \"postgres:17.2\"\nports = {{ 5432 = \"db\" }}\n\n[processes.app]\nargv = [\"true\"]\nports = {{ PORT = \"api\", OTHER_PORT = \"other\" }}\nlisten = \"api\"\ndepends_on = [\"db\"]\n{permissions}"
    )
}

/// Returns the problem of the manifest of [`with_permissions`].
fn permissions_problem(permissions: &str) -> (Option<usize>, ManifestProblem) {
    problem(&with_permissions(permissions))
}

/// Returns the message of the invalid manifest of [`permissions_problem`].
fn permissions_message(permissions: &str) -> (Option<usize>, String) {
    match permissions_problem(permissions) {
        (line, ManifestProblem::Invalid { message }) => (line, message),
        other => panic!("expected an invalid manifest, got {other:?}"),
    }
}

#[test]
fn a_process_with_permissions_parses_its_writes_listen_ports_and_connections() {
    let manifest = parse(SANDBOXED).unwrap();
    let server = manifest.processes["server"].permissions.as_ref().unwrap();
    assert_eq!(server.write, BTreeSet::from(["target".to_owned()]));
    assert_eq!(server.listen, BTreeSet::from(["api".to_owned()]));
    assert_eq!(texts(&server.connect), ["auth", "dynamodb", "localstack"]);
    let web = manifest.processes["web"].permissions.as_ref().unwrap();
    assert_eq!(
        web.write,
        BTreeSet::from(["web/node_modules/.vite".to_owned()])
    );
    assert_eq!(texts(&web.connect), ["auth", "server"]);
    let worker = manifest.processes["worker"].permissions.as_ref().unwrap();
    assert!(worker.listen.is_empty());
}

#[test]
fn an_empty_permissions_table_grants_nothing_and_an_absent_one_leaves_the_process_unsandboxed() {
    let manifest = parse(
        "[processes.a]\nargv = [\"true\"]\n\n[processes.a.permissions]\n\n[processes.b]\nargv = [\"true\"]\n",
    )
    .unwrap();
    assert_eq!(
        manifest.processes["a"].permissions,
        Some(Permissions::default())
    );
    assert_eq!(manifest.processes["b"].permissions, None);
}

#[test]
fn a_write_path_may_be_state() {
    let manifest = parse(
        "[processes.a]\nargv = [\"true\"]\npermissions = { write = [\"$STATE\", \"./out\"] }\n",
    )
    .unwrap();
    assert_eq!(
        manifest.processes["a"].permissions.as_ref().unwrap().write,
        BTreeSet::from(["$STATE", "./out"].map(str::to_owned))
    );
}

#[test]
fn a_write_path_that_is_absolute_leaves_the_checkout_or_names_all_of_it_fails_with_its_line() {
    for (path, says) in [
        ("/tmp/out", "absolute"),
        ("../other", "`..`"),
        ("web/../target", "`..`"),
        ("", "empty"),
        (".", "whole checkout"),
        ("$HOME/out", "$STATE"),
        ("out\\\\dir", "backslash"),
    ] {
        let (line, message) = permissions_message(&format!(
            "\n[processes.app.permissions]\nwrite = [{path:?}]\n"
        ));
        assert_eq!(line, Some(14), "{path}");
        assert!(message.contains("`app`"), "{path}: {message}");
        assert!(message.contains(says), "{path}: {message}");
    }
}

#[test]
fn a_listen_port_that_the_process_neither_listens_on_nor_receives_fails_with_its_line() {
    let (line, message) = permissions_message("permissions = { listen = [\"api\", \"spare\"] }\n");
    assert_eq!(line, Some(12));
    assert!(message.contains("`spare`"), "{message}");
    assert!(message.contains("receive"), "{message}");
}

#[test]
fn a_listen_port_that_the_manifest_does_not_declare_fails_with_its_line() {
    let (line, message) = permissions_message("permissions = { listen = [\"api\", \"nope\"] }\n");
    assert_eq!(line, Some(12));
    assert!(message.contains("`nope`"), "{message}");
    assert!(message.contains("does not declare"), "{message}");
}

#[test]
fn a_port_that_the_process_receives_may_be_a_listen_port_of_its_permissions() {
    let manifest = parse(&with_permissions(
        "permissions = { listen = [\"api\", \"other\"] }\n",
    ))
    .unwrap();
    assert_eq!(
        manifest.processes["app"]
            .permissions
            .as_ref()
            .unwrap()
            .listen,
        BTreeSet::from(["api", "other"].map(str::to_owned))
    );
}

#[test]
fn a_sandboxed_process_whose_permissions_do_not_name_its_listen_port_fails_with_its_line() {
    let (line, message) = permissions_message("permissions = { listen = [\"other\"] }\n");
    assert_eq!(line, Some(12));
    assert!(message.contains("listens on `api`"), "{message}");
    assert!(message.contains("listen = [\"api\"]"), "{message}");
}

#[test]
fn a_connection_to_a_unit_that_the_manifest_does_not_declare_fails_with_its_line() {
    let (line, message) = permissions_message(
        "permissions = { listen = [\"api\"], connect = [\"db\", \"example.com\"] }\n",
    );
    assert_eq!(line, Some(12));
    assert!(message.contains("`example.com`"), "{message}");
    assert!(message.contains("external host"), "{message}");
}

#[test]
fn a_connection_to_a_unit_that_the_process_does_not_depend_on_fails_and_says_to_depend_on_it() {
    let text = "ports = [\"api\"]\n\n[processes.api]\nargv = [\"true\"]\nports = { PORT = \"api\" }\nlisten = \"api\"\n\n[processes.web]\nargv = [\"true\"]\npermissions = { connect = [\"api\"] }\n";
    let (line, problem) = problem(text);
    assert_eq!(line, Some(10));
    let ManifestProblem::Invalid { message } = problem else {
        panic!("{problem:?}");
    };
    assert!(message.contains("depends_on"), "{message}");
    assert!(message.contains("`api`"), "{message}");
}

#[test]
fn secrets_in_a_processs_permissions_fails_as_an_unknown_key() {
    let (line, problem) =
        permissions_problem("\n[processes.app.permissions]\nsecrets = [\"TOKEN\"]\n");
    assert_eq!(line, Some(14));
    assert_eq!(
        problem,
        ManifestProblem::UnknownKey {
            key: Some("secrets".to_owned())
        }
    );
}

#[test]
fn permissions_of_a_container_fail_with_its_line_and_say_that_only_processes_take_them() {
    let (line, message) = match container_problem(
        "image = \"postgres:17.2\"\npermissions = { write = [\"data\"] }\n",
    ) {
        (line, ManifestProblem::Invalid { message }) => (line, message),
        other => panic!("{other:?}"),
    };
    assert_eq!(line, Some(5));
    assert!(message.contains("`db`"), "{message}");
    assert!(message.contains("host process"), "{message}");
}

#[test]
fn a_top_level_permissions_table_fails_with_its_line_and_names_the_processs_table() {
    let (line, problem) = problem("ports = []\n\n[permissions]\nwrite = [\"target\"]\n");
    assert_eq!(line, Some(3));
    let ManifestProblem::Invalid { message } = problem else {
        panic!("{problem:?}");
    };
    assert!(
        message.contains("[processes.<name>.permissions]"),
        "{message}"
    );
}

#[test]
fn renaming_a_manifest_renames_the_listen_ports_and_connections_of_its_permissions() {
    let renamed = merged(&parse(SANDBOXED).unwrap(), "inbox");
    let server = renamed.processes["inbox-server"]
        .permissions
        .as_ref()
        .unwrap();
    assert_eq!(server.write, BTreeSet::from(["target".to_owned()]));
    assert_eq!(server.listen, BTreeSet::from(["inbox-api".to_owned()]));
    assert_eq!(
        texts(&server.connect),
        ["inbox-auth", "inbox-dynamodb", "inbox-localstack"]
    );
}

#[test]
fn a_listen_permission_on_another_processs_listen_port_fails_with_its_line() {
    let text = "ports = [\"api\", \"web\"]\n\n[processes.api]\nargv = [\"true\"]\nports = { PORT = \"api\" }\nlisten = \"api\"\n\n[processes.web]\nargv = [\"true\"]\nports = { PORT = \"web\", API_PORT = \"api\" }\nlisten = \"web\"\ndepends_on = [\"api\"]\npermissions = { listen = [\"web\", \"api\"] }\n";
    let (line, problem) = problem(text);
    assert_eq!(line, Some(13));
    let ManifestProblem::Invalid { message } = problem else {
        panic!("{problem:?}");
    };
    assert!(
        message.contains("`api` listens on or publishes"),
        "{message}"
    );
}

#[test]
fn a_listen_permission_on_a_containers_published_port_fails_with_its_line() {
    let text = "ports = [\"db\"]\n\n[containers.db]\nimage = \"postgres:17.2\"\nports = { 5432 = \"db\" }\n\n[processes.app]\nargv = [\"true\"]\nports = { DB_PORT = \"db\" }\ndepends_on = [\"db\"]\npermissions = { listen = [\"db\"] }\n";
    let (line, problem) = problem(text);
    assert_eq!(line, Some(11));
    let ManifestProblem::Invalid { message } = problem else {
        panic!("{problem:?}");
    };
    assert!(
        message.contains("`db` listens on or publishes"),
        "{message}"
    );
}

#[test]
fn a_listen_permission_on_a_port_that_a_joined_unit_listens_on_fails_with_its_line() {
    let joined = Joined {
        ports: vec!["api-http".to_owned()],
        units: vec!["api-server".to_owned()],
        listened: vec![("api-http".to_owned(), "api-server".to_owned())],
        checkouts: vec!["api".to_owned()],
        services: BTreeMap::new(),
    };
    let error = Manifest::parse_joining(
        "[processes.proxy]\nargv = [\"true\"]\nports = { UPSTREAM = \"api-http\" }\npermissions = { listen = [\"api-http\"] }\n",
        Path::new("/ws/mxv.toml"),
        &joined,
    )
    .unwrap_err();
    assert_eq!(error.line, Some(4));
    let ManifestProblem::Invalid { message } = error.problem else {
        panic!("{:?}", error.problem);
    };
    assert!(
        message.contains("`api-server` listens on or publishes"),
        "{message}"
    );
}

#[test]
fn a_write_path_inside_the_checkouts_git_fails_with_its_line_in_any_case() {
    for path in [".git", ".git/hooks", "./.GIT/x", ".Git"] {
        let (line, message) = permissions_message(&format!(
            "\n[processes.app.permissions]\nwrite = [{path:?}]\nlisten = [\"api\"]\n"
        ));
        assert_eq!(line, Some(14), "{path}");
        assert!(message.contains("`.git`"), "{path}: {message}");
    }
}

/// Returns the problem of a workspace manifest of the checkouts `api` and
/// `web` whose process `proxy` runs in `api` and may write `write`.
fn workspace_write_message(write: &str) -> String {
    let joined = Joined {
        checkouts: vec!["api".to_owned(), "web".to_owned()],
        ..Joined::default()
    };
    let error = Manifest::parse_joining(
        &format!("[processes.proxy]\nargv = [\"true\"]\ncwd = \"api\"\npermissions = {{ write = [{write:?}] }}\n"),
        Path::new("/ws/mxv.toml"),
        &joined,
    )
    .unwrap_err();
    assert_eq!(error.line, Some(4), "{write}");
    let ManifestProblem::Invalid { message } = error.problem else {
        panic!("{write}: {:?}", error.problem);
    };
    message
}

#[test]
fn a_workspace_manifests_write_path_that_names_a_whole_checkout_fails_with_its_line() {
    let message = workspace_write_message("api");
    assert!(message.contains("whole checkout `api`"), "{message}");
    assert!(
        message.contains("relative to the workspace's directory"),
        "{message}"
    );
    assert!(!message.contains("relative to the checkout"), "{message}");
}

#[test]
fn a_workspace_manifests_write_path_outside_every_checkout_fails_with_its_line() {
    let message = workspace_write_message("notes/out");
    assert!(
        message.contains("none of the workspace's checkouts"),
        "{message}"
    );
    assert!(message.contains("\"api\", \"web\""), "{message}");
}

#[test]
fn a_workspace_manifests_write_path_inside_a_checkout_parses() {
    let joined = Joined {
        checkouts: vec!["api".to_owned(), "web".to_owned()],
        ..Joined::default()
    };
    let manifest = Manifest::parse_joining(
        "[processes.proxy]\nargv = [\"true\"]\ncwd = \"api\"\npermissions = { write = [\"api/target\"] }\n",
        Path::new("/ws/mxv.toml"),
        &joined,
    )
    .unwrap();
    assert_eq!(
        manifest.processes["proxy"]
            .permissions
            .as_ref()
            .unwrap()
            .write,
        BTreeSet::from(["api/target".to_owned()])
    );
}

#[test]
fn a_task_section_reads_its_dir_argv_needs_and_gate() {
    let manifest = parse(
        r#"
[service.queues]
kind = "sqs"
queues.jobs = {}

[tasks.test]
dir = "server"
argv = ["cargo", "nextest", "run"]
needs = ["queues"]
gate = false
"#,
    )
    .unwrap();
    let task = &manifest.tasks[&TaskName::new("test").unwrap()];
    assert_eq!(task.dir, Path::new("server"));
    assert_eq!(task.argv.words(), ["cargo", "nextest", "run"]);
    assert_eq!(task.needs, ["queues"]);
    assert!(!task.gate);
}

#[test]
fn a_task_defaults_to_the_top_of_the_checkout_and_takes_a_place() {
    let manifest = parse("[tasks.test]\nargv = [\"true\"]\n").unwrap();
    let task = &manifest.tasks[&TaskName::new("test").unwrap()];
    assert_eq!(task.dir, Path::new("."));
    assert!(task.needs.is_empty());
    assert!(task.gate);
}

#[test]
fn a_task_with_an_empty_argv_fails_on_its_line() {
    let (line, problem) = problem("[tasks.test]\nargv = []\n");
    assert_eq!(line, Some(2));
    assert!(matches!(problem, ManifestProblem::Invalid { .. }));
}

#[test]
fn a_task_whose_dir_leaves_the_repository_fails() {
    let (_, problem) = problem("[tasks.test]\nargv = [\"true\"]\ndir = \"../other\"\n");
    assert!(matches!(
        problem,
        ManifestProblem::Invalid { message } if message.contains("dir")
    ));
}

#[test]
fn a_task_that_needs_an_undeclared_service_fails() {
    let (_, problem) = problem("[tasks.test]\nargv = [\"true\"]\nneeds = [\"missing\"]\n");
    assert!(matches!(
        problem,
        ManifestProblem::Invalid { message } if message.contains("missing")
    ));
}

#[test]
fn a_task_with_a_name_that_breaks_the_unit_rule_fails() {
    let (_, problem) = problem("[tasks.\"lint:fix\"]\nargv = [\"true\"]\n");
    assert!(matches!(
        problem,
        ManifestProblem::Invalid { message } if message.contains("task name")
    ));
}

#[test]
fn a_task_with_an_unknown_key_fails_with_that_key() {
    let (_, problem) = problem("[tasks.test]\nargv = [\"true\"]\nshell = true\n");
    assert!(matches!(
        problem,
        ManifestProblem::UnknownKey { key } if key.as_deref() == Some("shell")
    ));
}

#[test]
fn the_actions_section_stays_reserved_beside_tasks() {
    let (_, problem) = problem("[tasks.test]\nargv = [\"true\"]\n\n[actions.other]\nrun = 1\n");
    assert!(matches!(problem, ManifestProblem::Reserved { section } if section == "actions"));
}

#[test]
fn a_renamed_manifest_keeps_its_tasks_under_their_own_names() {
    let manifest = parse("[tasks.test]\nargv = [\"true\"]\n").unwrap();
    let renamed = merged(&manifest, "app");
    assert!(renamed.tasks.contains_key(&TaskName::new("test").unwrap()));
}

#[test]
fn a_route_must_name_a_declared_port_and_appear_once() {
    let manifest = parse("ports = [\"web\", \"api\"]\nroutes = [\"web\"]\n").unwrap();
    assert_eq!(manifest.routes, ["web"]);
    let (line, undeclared) = problem("ports = [\"web\"]\nroutes = [\"api\"]\n");
    assert_eq!(line, Some(2));
    assert!(
        matches!(&undeclared, ManifestProblem::Invalid { message } if message.contains("`api`") && message.contains("ports")),
        "{undeclared:?}"
    );
    let (line, twice) = problem("ports = [\"web\"]\nroutes = [\"web\", \"web\"]\n");
    assert_eq!(line, Some(2));
    assert!(
        matches!(&twice, ManifestProblem::Invalid { message } if message.contains("twice")),
        "{twice:?}"
    );
}

#[test]
fn two_routes_with_the_same_host_label_fail_as_invalid() {
    let (_, problem) = problem("ports = [\"a_b\", \"a-b\"]\nroutes = [\"a_b\", \"a-b\"]\n");
    assert!(
        matches!(&problem, ManifestProblem::Invalid { message } if message.contains("a-b")),
        "{problem:?}"
    );
}

#[test]
fn a_route_whose_label_is_longer_than_a_dns_label_fails_as_invalid() {
    let long = "p".repeat(64);
    let text = format!("ports = [\"{long}\"]\nroutes = [\"{long}\"]\n");
    let (_, problem) = problem(&text);
    assert!(
        matches!(&problem, ManifestProblem::Invalid { message } if message.contains("63")),
        "{problem:?}"
    );
}

#[test]
fn a_renamed_manifest_prefixes_its_routes_like_its_ports() {
    let manifest = parse("ports = [\"http\"]\nroutes = [\"http\"]\n").unwrap();
    let renamed = merged(&manifest, "api");
    assert_eq!(renamed.routes, ["api-http"]);
}

#[test]
fn a_manifest_that_joins_others_may_route_one_of_their_ports() {
    let mut joined = Joined::default();
    joined.add(&parse("ports = [\"api-http\"]\n").unwrap());
    let manifest = Manifest::parse_joining(
        "routes = [\"api-http\"]\n",
        Path::new("/workspace/mxv.toml"),
        &joined,
    )
    .unwrap();
    assert_eq!(manifest.routes, ["api-http"]);
}

const HOSTED: &str = r#"ports = ["web", "api"]
routes = ["web"]

[processes.web]
argv = ["pnpm", "dev"]
ports = { PORT = "web" }
listen = "web"
hosts = ["local.app.example.com", "alt.app.example.com"]
"#;

#[test]
fn a_process_that_listens_on_a_routed_port_may_list_extra_hosts() {
    let manifest = parse(HOSTED).unwrap();
    assert_eq!(
        manifest.processes["web"].hosts,
        ["local.app.example.com", "alt.app.example.com"]
    );
}

#[test]
fn a_container_that_publishes_one_routed_port_may_list_extra_hosts() {
    let manifest = parse(
        r#"ports = ["web"]
routes = ["web"]

[containers.web]
image = "nginx:1.27"
ports = { 80 = "web" }
hosts = ["local.app.example.com"]
"#,
    )
    .unwrap();
    assert_eq!(manifest.containers["web"].hosts, ["local.app.example.com"]);
}

#[test]
fn a_unit_without_hosts_has_none() {
    let manifest = parse(APP).unwrap();
    assert!(manifest.processes["api"].hosts.is_empty());
}

fn invalid_hosts(text: &str) -> (Option<usize>, String) {
    match problem(text) {
        (line, ManifestProblem::Invalid { message }) => (line, message),
        other => panic!("expected an invalid manifest, got {other:?}"),
    }
}

#[test]
fn hosts_on_a_process_that_listens_on_no_routed_port_fail_on_the_hosts_line() {
    let (line, message) = invalid_hosts(
        r#"ports = ["web", "api"]
routes = ["web"]

[processes.api]
argv = ["api"]
ports = { PORT = "api" }
listen = "api"
hosts = ["local.app.example.com"]
"#,
    );
    assert_eq!(line, Some(8));
    assert!(
        message.contains("`api`") && message.contains("routes"),
        "{message}"
    );
}

#[test]
fn hosts_on_a_process_that_listens_on_nothing_fail() {
    let (line, message) = invalid_hosts(
        "ports = [\"web\"]\nroutes = [\"web\"]\n[processes.idle]\nargv = [\"x\"]\nhosts = [\"local.app.example.com\"]\n",
    );
    assert_eq!(line, Some(5));
    assert!(message.contains("`idle`"), "{message}");
}

#[test]
fn hosts_on_a_container_that_publishes_two_routed_ports_fail() {
    let (line, message) = invalid_hosts(
        r#"ports = ["web", "admin"]
routes = ["web", "admin"]

[containers.proxy]
image = "nginx:1.27"
ports = { 80 = "web", 8080 = "admin" }
hosts = ["local.app.example.com"]
"#,
    );
    assert_eq!(line, Some(7));
    assert!(
        message.contains("`proxy`") && message.contains("more than one"),
        "{message}"
    );
}

fn with_host(host: &str) -> String {
    HOSTED.replace(
        "[\"local.app.example.com\", \"alt.app.example.com\"]",
        &format!("[{host:?}]"),
    )
}

#[test]
fn a_host_that_is_not_a_lower_case_dns_name_fails_on_its_line() {
    let long_label = format!("{}.example.com", "a".repeat(64));
    let long_name = format!("{}.example.com", vec!["a".repeat(60); 5].join("."));
    for host in [
        "Local.App.Example.com",
        "local_app.example.com",
        "local..example.com",
        ".example.com",
        "example.com.",
        "",
        "local app.example.com",
        long_label.as_str(),
        long_name.as_str(),
    ] {
        let (line, message) = invalid_hosts(&with_host(host));
        assert_eq!(line, Some(8), "{host:?}");
        assert!(message.contains("DNS name"), "{host:?}: {message}");
    }
}

#[test]
fn a_host_that_is_an_ip_address_localhost_or_below_mxv_localhost_fails() {
    for host in [
        "127.0.0.1",
        "::1",
        "localhost",
        "mxv.localhost",
        "web.demo.mxv.localhost",
    ] {
        let (line, message) = invalid_hosts(&with_host(host));
        assert_eq!(line, Some(8), "{host:?}");
        assert!(
            message.contains(&quoted(host).to_string()),
            "{host:?}: {message}"
        );
        assert_eq!(
            message.contains(host),
            is_quotable(host),
            "{host:?}: {message}"
        );
    }
}

#[test]
fn a_name_below_another_localhost_domain_is_allowed() {
    let manifest = parse(&with_host("app.test.localhost")).unwrap();
    assert_eq!(manifest.processes["web"].hosts, ["app.test.localhost"]);
}

#[test]
fn the_same_host_twice_in_one_manifest_fails_on_the_second_line() {
    let (line, message) = invalid_hosts(
        r#"ports = ["web", "work"]
routes = ["web", "work"]

[processes.web]
argv = ["web"]
ports = { PORT = "web" }
listen = "web"
hosts = ["local.app.example.com"]

[processes.worker]
argv = ["worker"]
ports = { PORT = "work" }
listen = "work"
hosts = ["local.app.example.com"]
"#,
    );
    assert_eq!(line, Some(14));
    assert!(message.contains("twice"), "{message}");
}

#[test]
fn a_renamed_manifest_keeps_the_hosts_of_its_units() {
    let manifest = parse(HOSTED).unwrap();
    let renamed = merged(&manifest, "app");
    assert_eq!(
        renamed.processes["app-web"].hosts,
        ["local.app.example.com", "alt.app.example.com"]
    );
}

#[test]
fn a_secret_declares_its_check_command_and_its_sign_in_command() {
    let manifest = parse(
        "[secrets.aws]\ncheck = [\"aws\", \"sts\", \"get-caller-identity\"]\nsign_in = \"aws sso login --profile work\"\n",
    )
    .unwrap();
    let secret = &manifest.secrets["aws"];
    assert_eq!(secret.check.words(), ["aws", "sts", "get-caller-identity"]);
    assert_eq!(secret.sign_in, "aws sso login --profile work");
}

#[test]
fn a_secret_without_a_sign_in_command_fails_at_its_line() {
    let (line, problem) = problem("[secrets.aws]\ncheck = [\"true\"]\n");
    assert_eq!(line, Some(1));
    assert!(
        matches!(problem, ManifestProblem::Invalid { .. }),
        "{problem:?}"
    );
}

#[test]
fn a_secret_with_an_empty_check_fails_and_names_the_secret() {
    let (_, problem) = problem("[secrets.aws]\ncheck = []\nsign_in = \"x\"\n");
    assert!(
        matches!(&problem, ManifestProblem::Invalid { message } if message.contains("`aws`")),
        "{problem:?}"
    );
}

#[test]
fn a_secret_with_an_unknown_key_fails_with_that_key() {
    let (_, problem) =
        problem("[secrets.aws]\ncheck = [\"true\"]\nsign_in = \"x\"\nvalue = \"hunter2\"\n");
    assert!(
        matches!(problem, ManifestProblem::UnknownKey { key } if key.as_deref() == Some("value"))
    );
}

#[test]
fn a_sign_in_command_with_a_control_character_fails() {
    let (_, problem) = problem("[secrets.aws]\ncheck = [\"true\"]\nsign_in = \"x\\u001b[2Jy\"\n");
    assert!(
        matches!(&problem, ManifestProblem::Invalid { message } if message.contains("holds U+001B, a control character")),
        "{problem:?}"
    );
}

#[test]
fn a_sign_in_command_longer_than_200_characters_or_with_two_spaces_in_a_row_fails() {
    for (sign_in, named) in [
        ("w".repeat(201), "holds 201 characters, more than the 200"),
        ("aws  login".to_owned(), "holds two spaces in a row"),
    ] {
        let (_, problem) = problem(&format!(
            "[secrets.aws]\ncheck = [\"true\"]\nsign_in = \"{sign_in}\"\n"
        ));
        assert!(
            matches!(&problem, ManifestProblem::Invalid { message } if message.contains(named)),
            "{problem:?}"
        );
    }
}

#[test]
fn a_sign_in_command_of_200_characters_with_single_spaces_parses() {
    let sign_in = format!("aws login {}", "w".repeat(190));
    let manifest = parse(&format!(
        "[secrets.aws]\ncheck = [\"true\"]\nsign_in = \"{sign_in}\"\n"
    ))
    .unwrap();
    assert_eq!(manifest.secrets["aws"].sign_in, sign_in);
}

/// Returns a manifest of the one process `cli` whose third line sets
/// `starmap` to `value`, written as TOML.
fn with_starmap(value: &str) -> String {
    format!("[processes.cli]\nargv = [\"true\"]\nstarmap = {value}\ncwd = \"cli\"\n")
}

#[test]
fn a_starmap_key_names_one_file_relative_to_the_checkout_whatever_the_cwd() {
    let manifest = parse(&with_starmap("\"cli/starmap.toml\"")).unwrap();
    let cli = &manifest.processes["cli"];
    assert_eq!(cli.cwd, Path::new("cli"));
    assert_eq!(cli.starmap.as_deref(), Some(Path::new("cli/starmap.toml")));
}

#[test]
fn a_starmap_value_loses_its_leading_dot_slash_and_its_repeated_and_trailing_slashes() {
    let manifest = parse(&with_starmap("\"./cli//starmap.toml/\"")).unwrap();
    assert_eq!(
        manifest.processes["cli"].starmap.as_deref(),
        Some(Path::new("cli/starmap.toml"))
    );
}

#[test]
fn a_process_without_a_starmap_key_holds_none() {
    let manifest = parse(APP).unwrap();
    assert_eq!(manifest.processes["web"].starmap, None);
}

#[test]
fn a_starmap_value_that_is_not_a_string_fails_as_invalid_with_its_line() {
    let (line, problem) = problem(&with_starmap("3"));
    assert_eq!(line, Some(3));
    assert!(
        matches!(problem, ManifestProblem::Invalid { .. }),
        "{problem:?}"
    );
}

#[test]
fn an_empty_absolute_or_parent_starmap_value_fails_as_invalid_with_the_process_and_its_line() {
    for (value, reason) in [
        ("\"\"", "is empty"),
        ("\".\"", "is empty"),
        ("\"./\"", "is empty"),
        ("\"/cli/starmap.toml\"", "is absolute"),
        ("\"cli/../starmap.toml\"", "holds `..`"),
        ("\"../starmap.toml\"", "holds `..`"),
    ] {
        let (line, problem) = problem(&with_starmap(value));
        assert_eq!(line, Some(3), "{value}");
        assert!(
            matches!(&problem, ManifestProblem::Invalid { message } if message.contains(reason) && message.contains("`cli`")),
            "{value}: {problem:?}"
        );
    }
}

#[test]
fn a_starmap_key_on_a_container_fails_as_an_unknown_key_with_its_line() {
    let (line, problem) =
        problem("[containers.db]\nimage = \"postgres:16.4\"\nstarmap = \"starmap.toml\"\n");
    assert_eq!(line, Some(3));
    assert!(
        matches!(&problem, ManifestProblem::UnknownKey { key } if key.as_deref() == Some("starmap")),
        "{problem:?}"
    );
}

/// Returns a manifest whose task `report` has the keys `more`, on line 3.
fn report(more: &str) -> String {
    format!("[tasks.report]\nargv = [\"true\"]\n{more}\n")
}

#[test]
fn a_task_keeps_the_secrets_and_the_starmap_file_that_it_names() {
    let text =
        report("secrets = [\"DATABASE_URL\", \"STRIPE_KEY\"]\nstarmap = \"./jobs//own.toml\"");
    let manifest = parse(&text).unwrap();
    let task = &manifest.tasks[&TaskName::new("report").unwrap()];
    assert_eq!(task.secrets, ["DATABASE_URL", "STRIPE_KEY"]);
    assert_eq!(task.starmap.as_deref(), Some(Path::new("jobs/own.toml")));

    let manifest = parse(&report("")).unwrap();
    let task = &manifest.tasks[&TaskName::new("report").unwrap()];
    assert!(task.secrets.is_empty());
    assert_eq!(task.starmap, None);
}

#[test]
fn a_secret_of_a_task_that_is_no_variable_a_repeat_or_mxv_s_own_fails_with_its_line() {
    let own = "in `secrets`, and mxv gives the task that variable itself";
    for (secrets, reason) in [
        ("\"A=B\"", "is not an environment variable name"),
        ("\"\"", "is not an environment variable name"),
        ("\"KEY\", \"KEY\"", "lists `KEY` twice"),
        ("\"PATH\"", own),
        ("\"HOME\"", own),
        ("\"AI_AGENT\"", own),
        ("\"MXV_PORT_WEB\"", own),
        ("\"LD_PRELOAD\"", "configures the dynamic loader"),
        ("\"DYLD_LIBRARY_PATH\"", "configures the dynamic loader"),
    ] {
        let (line, message) = invalid(&report(&format!("secrets = [{secrets}]")));
        assert_eq!(line, Some(3), "{secrets}");
        assert!(message.contains(reason), "{secrets}: {message}");
        assert!(message.contains("`report`"), "{secrets}: {message}");
    }
    // No value of another kind is read as the name of a variable or a file.
    for keys in [
        "secrets = [2026-12-25]",
        "secrets = [1]",
        "secrets = [true]",
        "secrets = \"KEY\"",
        "secrets = [[\"KEY\"]]",
        "starmap = 2026-12-25",
    ] {
        assert!(parse(&report(keys)).is_err(), "{keys}");
    }
}

#[test]
fn a_secret_of_a_task_that_a_needed_service_also_sets_fails() {
    let service = "[service.db]\nkind = \"postgres\"\nenv = { DB_URL = \"{url}\" }\n\n";
    for (variable, reason) in [
        (
            "DB_URL",
            "lists the secret `DB_URL`, which the service `db` that it needs also sets",
        ),
        (
            "PGPASSWORD",
            "a task that needs a postgres service receives only the PG variables",
        ),
        (
            "AWS_PROFILE",
            "`AWS_REGION` is the only AWS_ variable that a task may list",
        ),
    ] {
        let secrets = format!("secrets = [\"{variable}\"]");
        let needs = report(&format!("{secrets}\nneeds = [\"db\"]"));
        let (_, message) = invalid(&format!("{service}{needs}"));
        assert!(message.contains(reason), "{variable}: {message}");
        assert!(
            message.starts_with("the task `report`"),
            "{variable}: {message}"
        );
        parse(&format!("{service}{}", report(&secrets))).unwrap();
    }
}

#[test]
fn a_starmap_file_of_a_task_is_checked_as_that_of_a_process() {
    let (line, message) = invalid(&report("starmap = \"../starmap.toml\""));
    assert_eq!(line, Some(3));
    assert!(message.contains("of `report` holds `..`"), "{message}");

    let dir = tempfile::tempdir().unwrap();
    let error = parse_in(dir.path(), &report("starmap = \"own.toml\"")).unwrap_err();
    assert_eq!(
        error.problem,
        ManifestProblem::StarmapFile {
            unit: "report".to_owned(),
            file: "own.toml".into(),
            found: StarmapFound::Missing,
        }
    );
}

#[test]
fn a_unit_cannot_take_the_name_of_a_task_entry() {
    for unit in ["mxv-task-report", "mxv-task"] {
        for table in [
            format!("[processes.{unit}]\nargv = [\"true\"]\n"),
            format!("[containers.{unit}]\nimage = \"redis:7.4\"\n"),
        ] {
            let (_, message) = invalid(&table);
            assert!(message.contains("starts with `mxv-`"), "{unit}: {message}");
        }
    }
}

#[test]
fn parsing_without_a_checkout_accepts_a_starmap_file_that_does_not_exist() {
    let manifest = parse(&with_starmap("\"cli/missing.toml\"")).unwrap();
    assert_eq!(
        manifest.processes["cli"].starmap.as_deref(),
        Some(Path::new("cli/missing.toml"))
    );
}

/// Parses `text` as the `mxv.toml` of `checkout`, as a read from disk
/// does.
fn parse_in(checkout: &Path, text: &str) -> Result<Manifest, ManifestError> {
    Manifest::parse_at(
        text,
        &checkout.join("mxv.toml"),
        checkout,
        &Joined::default(),
    )
}

/// Returns a temporary checkout with the directory `cli`.
fn checkout() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("cli")).unwrap();
    dir
}

/// Asserts that `error` is the starmap file problem of `cli` on line 3
/// for `file`, found as `found`.
fn assert_starmap_file(error: &ManifestError, file: &str, found: StarmapFound) {
    assert_eq!(error.line, Some(3), "{error:?}");
    assert_eq!(
        error.problem,
        ManifestProblem::StarmapFile {
            unit: "cli".to_owned(),
            file: PathBuf::from(file),
            found,
        }
    );
}

#[test]
fn reading_a_checkout_accepts_a_starmap_file_that_is_a_regular_file() {
    let dir = checkout();
    crate::testing::write(dir.path().join("cli/starmap.toml"), "");
    let manifest = parse_in(dir.path(), &with_starmap("\"cli/starmap.toml\"")).unwrap();
    assert_eq!(
        manifest.processes["cli"].starmap.as_deref(),
        Some(Path::new("cli/starmap.toml"))
    );
}

#[test]
fn reading_a_checkout_refuses_a_starmap_file_that_does_not_exist() {
    let dir = checkout();
    let error = parse_in(dir.path(), &with_starmap("\"cli/starmap.toml\"")).unwrap_err();
    assert_starmap_file(&error, "cli/starmap.toml", StarmapFound::Missing);
    assert!(
        error
            .to_string()
            .ends_with(":3: the starmap file `cli/starmap.toml` of `cli` does not exist"),
        "{error}"
    );
}

#[test]
fn reading_a_checkout_refuses_a_starmap_file_that_is_a_symbolic_link_inside_the_checkout() {
    let dir = checkout();
    crate::testing::write(dir.path().join("cli/real.toml"), "");
    std::os::unix::fs::symlink("real.toml", dir.path().join("cli/starmap.toml")).unwrap();
    let error = parse_in(dir.path(), &with_starmap("\"cli/starmap.toml\"")).unwrap_err();
    assert_starmap_file(&error, "cli/starmap.toml", StarmapFound::Link);
}

#[test]
fn reading_a_checkout_refuses_a_starmap_file_that_is_a_directory() {
    let dir = checkout();
    let error = parse_in(dir.path(), &with_starmap("\"cli\"")).unwrap_err();
    assert_starmap_file(&error, "cli", StarmapFound::NotAFile);
}

#[test]
fn reading_a_checkout_refuses_a_starmap_file_below_a_linked_directory_that_leaves_the_checkout() {
    let dir = checkout();
    let outside = tempfile::tempdir().unwrap();
    crate::testing::write(outside.path().join("starmap.toml"), "");
    std::os::unix::fs::symlink(outside.path(), dir.path().join("cli/shared")).unwrap();
    let error = parse_in(dir.path(), &with_starmap("\"cli/shared/starmap.toml\"")).unwrap_err();
    assert_starmap_file(&error, "cli/shared/starmap.toml", StarmapFound::Link);
}

#[test]
fn reading_a_checkout_accepts_a_starmap_file_below_a_linked_directory_inside_the_checkout() {
    let dir = checkout();
    std::fs::create_dir(dir.path().join("specs")).unwrap();
    crate::testing::write(dir.path().join("specs/starmap.toml"), "");
    std::os::unix::fs::symlink("../specs", dir.path().join("cli/shared")).unwrap();
    let manifest = parse_in(dir.path(), &with_starmap("\"cli/shared/starmap.toml\"")).unwrap();
    assert_eq!(
        manifest.processes["cli"].starmap.as_deref(),
        Some(Path::new("cli/shared/starmap.toml"))
    );
}

#[test]
fn an_unknown_key_that_is_not_a_plain_name_fails_on_its_line_without_naming_it() {
    for (text, line) in [
        ("ports = []\n\"op://Vault/Item/FAKESECRET7\" = 1\n", 2),
        (
            "[processes.a]\nargv = [\"true\"]\n\"ghp_FAKESECRET8\" = 1\n",
            3,
        ),
    ] {
        let error = parse(text).unwrap_err();
        assert_eq!(error.line, Some(line), "{text}");
        assert_eq!(
            error.problem,
            ManifestProblem::UnknownKey { key: None },
            "{text}"
        );
        let said = error.to_string();
        assert!(!said.contains("FAKESECRET"), "{said}");
        assert!(!said.contains("://"), "{said}");
    }
}

#[test]
fn an_unknown_key_that_is_a_plain_name_is_named() {
    let error = parse("[processes.a]\nargv = [\"true\"]\ncommand = 1\n").unwrap_err();
    assert!(error.to_string().contains("`command`"), "{error}");
}

#[test]
fn a_key_path_through_a_key_that_is_not_a_plain_name_quotes_none_of_that_key() {
    for text in [
        "[processes.\"op://Vault/Item/FAKESECRET7c\"]\ncwd = \".\"\n",
        "[processes.a]\nargv = [\"true\"]\nenv = { \"op://Vault/Item/FAKESECRET9\" = 7 }\n",
        &format!(
            "[processes.a]\nargv = [\"true\"]\nenv = {{ {} = 7 }}\n",
            "X".repeat(300)
        ),
    ] {
        let (_, message) = line_and_message(text);
        assert!(!message.contains("FAKESECRET"), "{message}");
        assert!(!message.contains("://"), "{message}");
        assert!(!message.contains("XXXX"), "{message}");
        assert!(message.contains("processes."), "{message}");
    }
}

#[test]
fn the_ignored_tables_of_a_manifest_text_are_its_near_misses_and_phase_s_process_with_their_lines()
{
    let ignored = crate::manifest::ignored_tables(
        "version = 1\n\n[need.x]\nrepo = \"github.com/acme/a\"\n\n[process.web]\ncmd = \"x\"\n\n[app]\nname = \"a\"\n",
    );
    let lines: Vec<usize> = ignored.iter().map(|table| table.line).collect();
    assert_eq!(lines, [3, 6], "{ignored:?}");
    assert!(ignored[0].message.contains("`[need]`"), "{ignored:?}");
    assert!(ignored[0].message.contains("`needs`"), "{ignored:?}");
}

#[test]
fn an_ignored_table_whose_name_is_not_a_plain_name_is_not_quoted() {
    let ignored = crate::manifest::ignored_tables("[\"nee:s\"]\nx = 1\n");
    let [table] = ignored.as_slice() else {
        panic!("{ignored:?}");
    };
    assert!(!table.message.contains("nee:s"), "{ignored:?}");
}

#[test]
fn a_checkout_needs_entry_names_its_prefixed_service() {
    let manifest = parse(
        "[service.db]\nkind = \"postgres\"\n\n[service.store]\nkind = \"dynamodb\"\n\n[processes.web]\nargv = [\"web\"]\nneeds = [\"db\", \"store\"]\n\n[tasks.migrate]\nargv = [\"migrate\"]\nneeds = [\"db\"]\n",
    )
    .unwrap();
    let renamed = merged(&manifest, "api");
    // Only a postgres service takes the prefix: every other kind shares
    // its backend's resources by name.
    assert_eq!(
        renamed.services.keys().collect::<Vec<_>>(),
        ["api-db", "store"]
    );
    assert_eq!(renamed.processes["api-web"].needs, ["api-db", "store"]);
    assert_eq!(
        renamed.tasks[&TaskName::new("migrate").unwrap()].needs,
        ["api-db"]
    );
}

/// Returns the line and the message of the `Invalid` problem of `text`.
fn invalid(text: &str) -> (Option<usize>, String) {
    match problem(text) {
        (line, ManifestProblem::Invalid { message }) => (line, message),
        (_, other) => panic!("expected an invalid manifest, got {other:?}"),
    }
}

#[test]
fn a_command_whose_program_is_empty_fails_with_its_line_and_says_the_program_is_empty() {
    let cases = [
        (
            "[processes.a]\nargv = [\"\"]\n",
            "the process `a` has an argv whose first word, the program, is empty",
        ),
        (
            "[processes.a]\nargv = [\"\", \"serve\"]\n",
            "the process `a` has an argv whose first word, the program, is empty",
        ),
        (
            "[tasks.test]\nargv = [\"\"]\n",
            "the task `test` has an argv whose first word, the program, is empty",
        ),
        (
            "[secrets.aws]\ncheck = [\"\"]\nsign_in = \"x\"\n",
            "the secret `aws` has a check whose first word, the program, is empty",
        ),
    ];
    for (text, sentence) in cases {
        assert_eq!(invalid(text), (Some(2), sentence.to_owned()), "{text}");
    }
    assert_eq!(
        invalid("[processes.a]\nargv = [\"true\"]\nbuild = [\"\"]\n"),
        (
            Some(3),
            "the process `a` has a build whose first word, the program, is empty".to_owned()
        )
    );
}

#[test]
fn an_empty_command_keeps_its_sentence() {
    let cases = [
        (
            "[processes.a]\nargv = []\n",
            "the process `a` has an empty argv, which needs at least the program",
        ),
        (
            "[tasks.test]\nargv = []\n",
            "the task `test` has an empty argv, which needs at least the program",
        ),
        (
            "[secrets.aws]\ncheck = []\nsign_in = \"x\"\n",
            "the secret `aws` has an empty check, which needs at least the program",
        ),
    ];
    for (text, sentence) in cases {
        assert_eq!(invalid(text), (Some(2), sentence.to_owned()), "{text}");
    }
    assert_eq!(
        invalid("[processes.a]\nargv = [\"true\"]\nbuild = []\n").1,
        "the process `a` has an empty build, which needs at least the program"
    );
}

#[test]
fn a_refused_task_name_says_which_rule_it_breaks() {
    let rule = " is not a task name, which holds 1 to 64 letters, digits, '-' and '_' and starts with a letter or a digit: ";
    let long = "a".repeat(65);
    let cases = [
        (String::new(), "it is empty"),
        (long, "it is longer than 64 bytes"),
        (
            "-x".to_owned(),
            "it starts with a character other than a letter or a digit",
        ),
        (
            "lint:fix".to_owned(),
            "it holds a character other than a letter, a digit, '-' or '_'",
        ),
    ];
    for (name, reason) in cases {
        let (_, message) = invalid(&format!("[tasks.\"{name}\"]\nargv = [\"true\"]\n"));
        assert!(
            message.ends_with(&format!("{rule}{reason}")),
            "{name}: {message}"
        );
    }
}

/// Each refused `env` value, with the reason it is refused.
const REFUSED_ENV_VALUES: [(&str, BadEnvValue); 17] = [
    ("{", BadEnvValue::UnclosedBrace),
    ("}", BadEnvValue::LoneClosingBrace),
    ("a}b", BadEnvValue::LoneClosingBrace),
    ("}{", BadEnvValue::LoneClosingBrace),
    ("{}", BadEnvValue::NotAPortPlaceholder),
    ("{{{", BadEnvValue::UnclosedBrace),
    ("}}}", BadEnvValue::LoneClosingBrace),
    ("{port", BadEnvValue::UnclosedBrace),
    ("{port}", BadEnvValue::NotAPortPlaceholder),
    ("{port.api", BadEnvValue::UnclosedBrace),
    ("{{port.api}", BadEnvValue::LoneClosingBrace),
    ("{port.api}}", BadEnvValue::LoneClosingBrace),
    ("{port.api}{", BadEnvValue::UnclosedBrace),
    ("{port.{api}}", BadEnvValue::BadPortName),
    ("{port.a.b}", BadEnvValue::BadPortName),
    ("{port.}", BadEnvValue::BadPortName),
    ("{nope}{port.api}", BadEnvValue::NotAPortPlaceholder),
];

#[test]
fn a_refused_env_value_gives_the_reason_of_its_first_bad_brace() {
    for (text, reason) in REFUSED_ENV_VALUES {
        assert_eq!(EnvValue::parse(text).err(), Some(reason), "{text}");
    }
}

#[test]
fn a_refused_env_value_says_which_rule_it_breaks_and_never_quotes_the_value() {
    for (text, reason) in REFUSED_ENV_VALUES {
        let value = format!("FAKESECRET80{text}");
        let (line, message) = invalid(&format!(
            "ports = [\"api\"]\n[processes.a]\nargv = [\"true\"]\nenv = {{ URL = \"{value}\" }}\n"
        ));
        let sentence = match reason {
            BadEnvValue::LoneClosingBrace => {
                "the value of `URL` in `a` has a `}` that closes no placeholder; write `}}` for a literal brace"
            }
            BadEnvValue::UnclosedBrace => {
                "the value of `URL` in `a` has a `{` with no `}` after it; write `{{` for a literal brace"
            }
            BadEnvValue::NotAPortPlaceholder => {
                "the value of `URL` in `a` has a placeholder that is not a port placeholder such as `{port.api}`; write `{{` and `}}` for literal braces"
            }
            BadEnvValue::BadPortName => {
                "the value of `URL` in `a` has a port placeholder whose name is not a port name, which holds 1 to 64 letters, digits, '-' and '_'"
            }
        };
        assert_eq!(line, Some(4), "{text}");
        assert_eq!(message, sentence, "{text}");
        assert!(!message.contains("FAKESECRET80"), "{text}");
    }
}
