#![expect(clippy::disallowed_methods, reason = "the tests read the real clock")]

use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

use phase::{AppName, EnvironmentSource as _, ProcessName, WorkspaceId};
use tempfile::TempDir;

use crate::manifest::Manifest;
use crate::name::WorkspaceName;
use crate::needs::Holder;
use crate::phase_plan::{
    BindTarget, Built, CallerEnvironment, CheckoutMirror, CheckoutOrigin, Inputs, MAIN,
    MissingRepo, NeedTarget, ProxyUrls, RefusedBind, Unrunnable, UnrunnableKind, build,
    permissions,
};
use crate::testing::write;

mod quoted;

/// A merged manifest of two checkouts, `catalogue` and `shelf`. The
/// catalogue's api listens on `catalogue-http` and also uses
/// `catalogue-admin`, its worker listens on no port, and the shelf's web
/// process reads `shelf/starmap.toml`.
const MERGED: &str = r#"
ports = ["catalogue-http", "catalogue-admin", "catalogue-db", "shelf-http"]

[containers.catalogue-store]
image = "postgres:17.2"
ports = { 5432 = "catalogue-db" }

[processes.catalogue-api]
argv = ["catalogue"]
cwd = "catalogue"
ports = { PORT = "catalogue-http", ADMIN_PORT = "catalogue-admin" }
listen = "catalogue-http"

[processes.catalogue-worker]
argv = ["worker"]
cwd = "catalogue"

[processes.shelf-web]
argv = ["shelf"]
ports = { PORT = "shelf-http" }
listen = "shelf-http"
env = { CATALOGUE_NOTE = "set by the manifest" }
"#;

/// The host ports of [`MERGED`].
fn ports() -> BTreeMap<String, u16> {
    BTreeMap::from([
        ("catalogue-http".to_owned(), 41_000),
        ("catalogue-admin".to_owned(), 41_001),
        ("shelf-http".to_owned(), 41_002),
        ("catalogue-db".to_owned(), 41_003),
    ])
}

/// Returns a starmap file that declares the variable `name` as provided
/// with `bind`, required unless `optional`.
fn variable(name: &str, bind: &str, optional: bool) -> String {
    let unset = if optional { "optional" } else { "required" };
    format!(
        "[variables.{name}]\npurpose = \"A value of another unit.\"\ntype = \"string\"\nunset = \"{unset}\"\nshow = \"shown\"\nsource = \"provided\"\nbind = {bind}\n\n"
    )
}

/// A workspace directory whose `shelf/starmap.toml` holds `spec`.
fn workspace_with(spec: &str) -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("shelf")).unwrap();
    write(dir.path().join("shelf/starmap.toml"), spec);
    dir
}

/// Returns the roots of a workspace in `dir` with the checkouts
/// `catalogue` and `shelf`: each checkout, then the workspace's directory.
fn roots_of(dir: &Path) -> Vec<std::path::PathBuf> {
    vec![dir.join("catalogue"), dir.join("shelf"), dir.to_path_buf()]
}

/// Builds the plan of [`MERGED`] in `dir` with `ports` and `urls`.
fn plan_in(
    dir: &Path,
    ports: &BTreeMap<String, u16>,
    urls: ProxyUrls,
) -> Result<Built, Unrunnable> {
    let manifest = Manifest::parse(MERGED, Path::new("/repo/mxv.toml")).unwrap();
    let workspace = WorkspaceName::try_from("triage".to_owned()).unwrap();
    let id = WorkspaceId::try_from("ws-1".to_owned()).unwrap();
    build(&Inputs {
        manifest: &manifest,
        workspace: &workspace,
        id: &id,
        checkout: &dir.join("shelf"),
        roots: roots_of(dir),
        ports,
        workspace_dir: None,
        grace: Duration::from_secs(5),
        caller: &CallerEnvironment::default(),
        own_command: None,
        urls,
        read_starmaps: true,
        origins: Vec::new(),
        native: Default::default(),
    })
}

/// Returns the variables that `built` gives the app `name`.
fn resolved(built: &Built, name: &str) -> BTreeMap<String, String> {
    let applied = built
        .environment
        .resolve(
            &AppName::try_from(name.to_owned()).unwrap(),
            &ProcessName::try_from(MAIN.to_owned()).unwrap(),
            Instant::now(),
        )
        .unwrap();
    #[expect(
        clippy::disallowed_methods,
        reason = "the test builds a command only to read the variables that the environment applies to it, and never runs it"
    )]
    let mut command = Command::new("true");
    command.env_clear();
    applied.apply_as(&mut command, &|name| Some(name.to_owned()));
    command
        .get_envs()
        .filter_map(|(name, value)| Some((name.to_str()?.to_owned(), value?.to_str()?.to_owned())))
        .collect()
}

/// Returns the shelf's variables when its starmap file holds `spec`.
fn shelf_variables(spec: &str) -> BTreeMap<String, String> {
    let dir = workspace_with(spec);
    resolved(
        &plan_in(dir.path(), &ports(), ProxyUrls::default()).unwrap(),
        "shelf-web",
    )
}

/// Returns the failure of the plan when the shelf's starmap file holds
/// `spec`.
fn shelf_failure(spec: &str) -> Unrunnable {
    let dir = workspace_with(spec);
    match plan_in(dir.path(), &ports(), ProxyUrls::default()) {
        Ok(_) => panic!("the plan was built"),
        Err(unrunnable) => unrunnable,
    }
}

/// Returns the proxy's routes of the workspace `triage` when the proxy
/// serves `catalogue-http` alone.
fn routed() -> ProxyUrls {
    use crate::proxy::{Declared, derive};
    let declared = Declared::new(
        WorkspaceName::try_from("triage".to_owned()).unwrap(),
        vec!["catalogue-http".to_owned()],
        BTreeMap::from([("catalogue-http".to_owned(), 41_000)]),
        BTreeMap::new(),
        BTreeMap::new(),
    );
    ProxyUrls::of(
        &WorkspaceName::try_from("triage".to_owned()).unwrap(),
        &derive(vec![declared]).served,
        "127.0.0.1:443".parse().unwrap(),
        crate::proxy::DOMAIN,
    )
}

#[test]
fn the_port_provider_returns_the_host_port_of_a_units_listen_port() {
    let vars = shelf_variables(&variable(
        "CATALOGUE_PORT",
        r#"{ provided = "multiverse/port", process = "catalogue/api" }"#,
        false,
    ));
    assert_eq!(vars["CATALOGUE_PORT"], "41000");
}

#[test]
fn the_port_provider_returns_the_host_port_of_a_named_port_of_a_unit() {
    let vars = shelf_variables(&variable(
        "CATALOGUE_ADMIN",
        r#"{ provided = "multiverse/port", process = "catalogue/api", port = "admin" }"#,
        false,
    ));
    assert_eq!(vars["CATALOGUE_ADMIN"], "41001");
}

#[test]
fn the_url_provider_returns_a_loopback_url_for_a_port_that_the_proxy_does_not_serve() {
    let vars = shelf_variables(&variable(
        "CATALOGUE_URL",
        r#"{ provided = "multiverse/url", app = "catalogue/api" }"#,
        false,
    ));
    assert_eq!(vars["CATALOGUE_URL"], "http://127.0.0.1:41000");
}

#[test]
fn the_url_provider_returns_the_proxy_url_for_a_port_that_the_proxy_serves() {
    let dir = workspace_with(&variable(
        "CATALOGUE_URL",
        r#"{ provided = "multiverse/url", app = "catalogue/api" }"#,
        false,
    ));
    let built = plan_in(dir.path(), &ports(), routed()).unwrap();
    assert_eq!(
        resolved(&built, "shelf-web")["CATALOGUE_URL"],
        "https://catalogue-http.triage.mxv.localhost"
    );
}

#[test]
fn a_unit_of_another_checkout_resolves_by_its_merged_name() {
    let vars = shelf_variables(&variable(
        "CATALOGUE_PORT",
        r#"{ provided = "multiverse/port", app = "catalogue/api" }"#,
        false,
    ));
    assert_eq!(vars["CATALOGUE_PORT"], "41000");
    let failure = shelf_failure(&variable(
        "CATALOGUE_PORT",
        r#"{ provided = "multiverse/port", app = "api" }"#,
        false,
    ));
    assert!(
        matches!(&failure.kind, UnrunnableKind::ProvidedUnknown(binds) if unit_and_port(binds.first()).0 == "api"),
        "{failure:?}"
    );
}

#[test]
fn an_unknown_unit_fails_with_a_message_that_names_the_unit_and_the_port() {
    let failure = shelf_failure(&variable(
        "CATALOGUE_URL",
        r#"{ provided = "multiverse/url", app = "catalogue/search" }"#,
        false,
    ));
    assert_eq!(
        bind_names(&failure),
        [("CATALOGUE_URL", "catalogue/search", "listen")],
        "{failure:?}"
    );
    assert_eq!(failure.unit.as_deref(), Some("shelf-web"));
    assert!(
        failure.message.contains("\"catalogue/search\""),
        "{failure:?}"
    );
    assert!(
        failure
            .message
            .contains("the listen port of \"catalogue/search\""),
        "{failure:?}"
    );
}

#[test]
fn a_known_unit_is_admitted() {
    let vars = shelf_variables(&variable(
        "CATALOGUE_URL",
        r#"{ provided = "multiverse/url", app = "catalogue/api" }"#,
        false,
    ));
    assert!(vars.contains_key("CATALOGUE_URL"));
}

#[test]
fn an_unknown_port_fails_with_a_message_that_names_the_unit_and_the_port() {
    let failure = shelf_failure(&variable(
        "CATALOGUE_PORT",
        r#"{ provided = "multiverse/port", app = "catalogue/api", port = "grpc" }"#,
        false,
    ));
    assert_eq!(
        bind_names(&failure),
        [("CATALOGUE_PORT", "catalogue/api", "grpc")],
        "{failure:?}"
    );
    assert!(failure.message.contains("\"catalogue/api\""), "{failure:?}");
    assert!(failure.message.contains("\"grpc\""), "{failure:?}");
}

#[test]
fn a_known_port_is_admitted() {
    let vars = shelf_variables(&variable(
        "CATALOGUE_PORT",
        r#"{ provided = "multiverse/port", app = "catalogue/api", port = "http" }"#,
        false,
    ));
    assert_eq!(vars["CATALOGUE_PORT"], "41000");
}

#[test]
fn a_unit_with_no_listen_port_fails_with_a_message_that_names_the_unit_and_the_port() {
    let failure = shelf_failure(&variable(
        "WORKER_PORT",
        r#"{ provided = "multiverse/port", process = "catalogue/worker" }"#,
        false,
    ));
    assert_eq!(
        bind_names(&failure),
        [("WORKER_PORT", "catalogue/worker", "listen")],
        "{failure:?}"
    );
    assert!(
        failure.message.contains("\"catalogue/worker\""),
        "{failure:?}"
    );
    assert!(
        failure.message.contains("listens on no port"),
        "{failure:?}"
    );
}

#[test]
fn a_unit_with_a_listen_port_is_admitted_without_a_port() {
    let vars = shelf_variables(&variable(
        "CATALOGUE_PORT",
        r#"{ provided = "multiverse/port", process = "catalogue/api" }"#,
        false,
    ));
    assert_eq!(vars["CATALOGUE_PORT"], "41000");
}

#[test]
fn a_bind_with_both_process_and_app_fails_with_a_message_that_names_the_unit_and_the_port() {
    let failure = shelf_failure(&variable(
        "CATALOGUE_PORT",
        r#"{ provided = "multiverse/port", process = "catalogue/api", app = "catalogue/api" }"#,
        false,
    ));
    assert!(
        matches!(&failure.kind, UnrunnableKind::ProvidedUnknown(binds) if unit_and_port(binds.first()).0 == "catalogue/api" && unit_and_port(binds.first()).1 == "listen"),
        "{failure:?}"
    );
    assert!(failure.message.contains("both"), "{failure:?}");
    assert!(failure.message.contains("\"catalogue/api\""), "{failure:?}");
}

#[test]
fn a_bind_with_only_app_is_admitted() {
    let vars = shelf_variables(&variable(
        "CATALOGUE_PORT",
        r#"{ provided = "multiverse/port", app = "catalogue/api" }"#,
        false,
    ));
    assert_eq!(vars["CATALOGUE_PORT"], "41000");
}

#[test]
fn a_bind_with_an_unknown_qualifier_fails_with_provided_unknown() {
    let failure = shelf_failure(&variable(
        "CATALOGUE_PORT",
        r#"{ provided = "multiverse/port", app = "catalogue/api", scheme = "https" }"#,
        false,
    ));
    assert!(
        matches!(&failure.kind, UnrunnableKind::ProvidedUnknown(_)),
        "{failure:?}"
    );
    assert!(failure.message.contains("\"scheme\""), "{failure:?}");
}

#[test]
fn a_provided_name_that_starts_with_ld_or_dyld_fails_with_a_message_that_names_it() {
    for name in ["LD_LIBRARY_PATH", "DYLD_LIBRARY_PATH"] {
        let failure = shelf_failure(&variable(
            name,
            r#"{ provided = "multiverse/port", app = "catalogue/api" }"#,
            false,
        ));
        assert!(matches!(failure.kind, UnrunnableKind::Plan), "{failure:?}");
        assert!(
            failure
                .message
                .contains(&format!("it receives the variable \"{name}\"")),
            "{failure:?}"
        );
    }
}

#[test]
fn a_provided_ordinary_name_is_admitted() {
    let vars = shelf_variables(&variable(
        "LDFLAGS",
        r#"{ provided = "multiverse/port", app = "catalogue/api" }"#,
        false,
    ));
    assert_eq!(vars["LDFLAGS"], "41000");
}

#[test]
fn a_manifest_variable_beats_a_provided_one() {
    let vars = shelf_variables(&variable(
        "CATALOGUE_NOTE",
        r#"{ provided = "multiverse/url", app = "catalogue/api" }"#,
        false,
    ));
    assert_eq!(vars["CATALOGUE_NOTE"], "set by the manifest");
}

#[test]
fn a_provided_variable_beats_a_passed_through_one() {
    let dir = workspace_with(&variable(
        "TZ",
        r#"{ provided = "multiverse/port", app = "catalogue/api" }"#,
        false,
    ));
    let manifest = Manifest::parse(MERGED, Path::new("/repo/mxv.toml")).unwrap();
    let workspace = WorkspaceName::try_from("triage".to_owned()).unwrap();
    let id = WorkspaceId::try_from("ws-1".to_owned()).unwrap();
    let caller = CallerEnvironment::from_vars([("TZ".into(), "UTC".into())]);
    let ports = ports();
    let shelf = dir.path().join("shelf");
    let built = build(&Inputs {
        manifest: &manifest,
        workspace: &workspace,
        id: &id,
        checkout: &shelf,
        roots: roots_of(dir.path()),
        ports: &ports,
        workspace_dir: None,
        grace: Duration::from_secs(5),
        caller: &caller,
        own_command: None,
        urls: ProxyUrls::default(),
        read_starmaps: true,
        origins: Vec::new(),
        native: Default::default(),
    })
    .unwrap();
    assert_eq!(resolved(&built, "shelf-web")["TZ"], "41000");
    let shelf = built
        .plan
        .apps()
        .iter()
        .find(|app| app.name.as_str() == "shelf-web")
        .unwrap();
    assert!(
        !shelf.processes[0]
            .optional_env
            .iter()
            .any(|name| name == "TZ"),
        "{shelf:?}"
    );
}

#[test]
fn an_optional_variable_whose_port_has_no_host_port_yet_is_left_out() {
    let dir = workspace_with(&variable(
        "CATALOGUE_URL",
        r#"{ provided = "multiverse/url", app = "catalogue/api" }"#,
        true,
    ));
    let mut ports = ports();
    ports.remove("catalogue-http");
    let manifest = Manifest::parse(MERGED, Path::new("/repo/mxv.toml")).unwrap();
    let workspace = WorkspaceName::try_from("triage".to_owned()).unwrap();
    let id = WorkspaceId::try_from("ws-1".to_owned()).unwrap();
    let shelf = dir.path().join("shelf");
    let inputs = Inputs {
        manifest: &manifest,
        workspace: &workspace,
        id: &id,
        checkout: &shelf,
        roots: roots_of(dir.path()),
        ports: &ports,
        workspace_dir: None,
        grace: Duration::from_secs(5),
        caller: &CallerEnvironment::default(),
        own_command: None,
        urls: ProxyUrls::default(),
        read_starmaps: true,
        origins: Vec::new(),
        native: Default::default(),
    };
    let process = &manifest.processes["shelf-web"];
    let values = super::values(&inputs, "shelf-web", process).unwrap().values;
    assert!(values.is_empty(), "{values:?}");
    write(
        dir.path().join("shelf/starmap.toml"),
        variable(
            "CATALOGUE_URL",
            r#"{ provided = "multiverse/url", app = "catalogue/api" }"#,
            false,
        ),
    );
    let failure = super::values(&inputs, "shelf-web", process).unwrap_err();
    assert!(
        matches!(&failure.kind, UnrunnableKind::ProvidedUnassigned(bind) if bind.app == "catalogue/api" && bind.port == "http"),
        "{failure:?}"
    );
}

#[test]
fn a_starmap_file_that_does_not_parse_fails_with_starmap_invalid() {
    let failure = shelf_failure("[variables.BROKEN]\npurpose = 3\n");
    assert!(
        matches!(&failure.kind, UnrunnableKind::StarmapInvalid { file: Some(file) } if file == std::path::Path::new("starmap.toml")),
        "{failure:?}"
    );
    assert!(failure.message.contains("does not parse"), "{failure:?}");
    assert!(
        failure
            .message
            .contains("line 2 (starmap::spec::bad_value)"),
        "{failure:?}"
    );
    assert!(!failure.message.contains("`starmap check`"), "{failure:?}");
}

#[test]
fn a_starmap_file_with_a_toml_syntax_error_names_the_line_of_the_error() {
    let failure = shelf_failure("[variables.BROKEN]\npurpose = \"unclosed\ntype = \"string\"\n");
    assert!(
        matches!(&failure.kind, UnrunnableKind::StarmapInvalid { .. }),
        "{failure:?}"
    );
    assert!(
        failure.message.contains("line 2 (starmap::spec::syntax)"),
        "{failure:?}"
    );
    assert!(!failure.message.contains("unclosed"), "{failure:?}");
}

#[test]
fn problems_of_one_kind_on_one_line_are_named_once_when_other_problems_come_between() {
    let failure = shelf_failure(
        "variables = { A = { purpose = 1 }, B = { purpose = 2 }, C = { purpose = 3 } }\n",
    );
    assert!(
        matches!(&failure.kind, UnrunnableKind::StarmapInvalid { .. }),
        "{failure:?}"
    );
    for named in [
        "line 1 (starmap::spec::bad_value)",
        "line 1 (starmap::spec::missing_field)",
    ] {
        assert_eq!(
            failure.message.matches(named).count(),
            1,
            "{named} in {failure:?}"
        );
    }
}

#[test]
fn a_malformed_secret_reference_fails_without_its_value_or_its_variable_in_the_message() {
    let failure = shelf_failure(
        "[variables.CLIENT_SECRET]\npurpose = \"The client secret.\"\ntype = \"string\"\nunset = \"required\"\nshow = \"withheld\"\nsource = \"secret\"\nbind = { one-password = \"op://acme-staging/harness-client\" }\n",
    );
    assert!(
        matches!(&failure.kind, UnrunnableKind::StarmapInvalid { .. }),
        "{failure:?}"
    );
    assert!(
        failure
            .message
            .contains("line 7 (starmap::spec::bad_value)"),
        "{failure:?}"
    );
    for leaked in ["op://", "acme-staging/harness-client", "CLIENT_SECRET"] {
        assert!(!failure.message.contains(leaked), "{failure:?}");
    }
}

#[test]
fn a_starmap_file_over_the_size_limit_lists_its_code_without_a_line() {
    let failure = shelf_failure(&"#".repeat(starmap::Spec::MAX_BYTES + 1));
    assert!(
        matches!(&failure.kind, UnrunnableKind::StarmapInvalid { .. }),
        "{failure:?}"
    );
    assert!(
        failure
            .message
            .ends_with("does not parse: starmap::spec::too_large"),
        "{failure:?}"
    );
    assert!(!failure.message.contains("line "), "{failure:?}");
}

#[test]
fn a_starmap_file_that_parses_is_admitted() {
    let vars = shelf_variables("");
    assert_eq!(vars["CATALOGUE_NOTE"], "set by the manifest");
}

#[test]
fn a_process_without_a_starmap_file_gets_no_provided_variable() {
    let dir = tempfile::tempdir().unwrap();
    let built = plan_in(dir.path(), &ports(), ProxyUrls::default()).unwrap();
    let vars = resolved(&built, "shelf-web");
    assert!(!vars.contains_key("CATALOGUE_URL"), "{vars:?}");
}

#[test]
fn the_permissions_check_refuses_a_wrong_bind_with_no_ports_given() {
    let dir = workspace_with(&variable(
        "CATALOGUE_URL",
        r#"{ provided = "multiverse/url", app = "catalogue/search" }"#,
        false,
    ));
    let manifest = Manifest::parse(MERGED, Path::new("/repo/mxv.toml")).unwrap();
    let workspace = WorkspaceName::try_from("triage".to_owned()).unwrap();
    let id = WorkspaceId::try_from("ws-1".to_owned()).unwrap();
    let none = BTreeMap::new();
    let shelf = dir.path().join("shelf");
    let inputs = Inputs {
        manifest: &manifest,
        workspace: &workspace,
        id: &id,
        checkout: &shelf,
        roots: roots_of(dir.path()),
        ports: &none,
        workspace_dir: None,
        grace: Duration::from_secs(5),
        caller: &CallerEnvironment::default(),
        own_command: None,
        urls: ProxyUrls::default(),
        read_starmaps: true,
        origins: Vec::new(),
        native: Default::default(),
    };
    let failure = permissions(&inputs, &["shelf-web".parse().unwrap()]).unwrap_err();
    assert!(
        matches!(&failure.kind, UnrunnableKind::ProvidedUnknown(binds) if unit_and_port(binds.first()).0 == "catalogue/search"),
        "{failure:?}"
    );
}

#[test]
fn a_container_named_with_one_of_its_published_ports_gives_that_host_port() {
    let vars = shelf_variables(&variable(
        "STORE_PORT",
        r#"{ provided = "multiverse/port", app = "catalogue/store", port = "db" }"#,
        false,
    ));
    assert_eq!(vars["STORE_PORT"], "41003");
}

#[test]
fn a_container_named_without_a_port_fails_because_it_listens_on_no_port() {
    let failure = shelf_failure(&variable(
        "STORE_PORT",
        r#"{ provided = "multiverse/port", app = "catalogue/store" }"#,
        false,
    ));
    assert!(
        matches!(&failure.kind, UnrunnableKind::ProvidedUnknown(binds) if unit_and_port(binds.first()).0 == "catalogue/store" && unit_and_port(binds.first()).1 == "listen"),
        "{failure:?}"
    );
    assert!(failure.message.contains("`db`"), "{failure:?}");
}

#[test]
fn a_starmap_key_names_the_file_that_the_process_reads_in_place_of_the_default() {
    let dir = workspace_with(&variable(
        "DEFAULT_ONLY",
        r#"{ provided = "multiverse/port", app = "catalogue/api" }"#,
        false,
    ));
    std::fs::create_dir_all(dir.path().join("shelf/config")).unwrap();
    write(
        dir.path().join("shelf/config/shelf.toml"),
        variable(
            "NAMED_ONLY",
            r#"{ provided = "multiverse/url", app = "catalogue/api" }"#,
            false,
        ),
    );
    let text = MERGED.replace(
        "[processes.shelf-web]\n",
        "[processes.shelf-web]\nstarmap = \"config/shelf.toml\"\n",
    );
    let manifest = Manifest::parse(&text, Path::new("/repo/mxv.toml")).unwrap();
    let workspace = WorkspaceName::try_from("triage".to_owned()).unwrap();
    let id = WorkspaceId::try_from("ws-1".to_owned()).unwrap();
    let ports = ports();
    let shelf = dir.path().join("shelf");
    let inputs = Inputs {
        manifest: &manifest,
        workspace: &workspace,
        id: &id,
        checkout: &shelf,
        roots: roots_of(dir.path()),
        ports: &ports,
        workspace_dir: None,
        grace: Duration::from_secs(5),
        caller: &CallerEnvironment::default(),
        own_command: None,
        urls: ProxyUrls::default(),
        read_starmaps: true,
        origins: Vec::new(),
        native: Default::default(),
    };
    let found = super::values(&inputs, "shelf-web", &manifest.processes["shelf-web"])
        .unwrap()
        .values;
    assert_eq!(
        found,
        BTreeMap::from([("NAMED_ONLY".to_owned(), "http://127.0.0.1:41000".to_owned())])
    );
}

#[test]
fn a_provided_variable_named_path_is_unrunnable() {
    let failure = shelf_failure(&variable(
        "PATH",
        r#"{ provided = "multiverse/port", app = "catalogue/api" }"#,
        false,
    ));
    assert_eq!(failure.kind, UnrunnableKind::Plan);
    assert!(failure.message.contains("PATH"), "{failure:?}");
}

#[test]
fn a_default_starmap_file_that_is_a_symbolic_link_fails_with_starmap_invalid() {
    let dir = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    write(
        outside.path().join("starmap.toml"),
        variable(
            "CATALOGUE_PORT",
            r#"{ provided = "multiverse/port", app = "catalogue/api" }"#,
            false,
        ),
    );
    std::fs::create_dir_all(dir.path().join("shelf")).unwrap();
    std::os::unix::fs::symlink(
        outside.path().join("starmap.toml"),
        dir.path().join("shelf/starmap.toml"),
    )
    .unwrap();
    let Err(failure) = plan_in(dir.path(), &ports(), ProxyUrls::default()) else {
        panic!("the plan was built");
    };
    assert!(
        matches!(&failure.kind, UnrunnableKind::StarmapInvalid { .. }),
        "{failure:?}"
    );
    assert!(failure.message.contains("symbolic link"), "{failure:?}");
}

#[test]
fn a_bare_unit_name_names_a_unit_of_the_processs_own_checkout() {
    let vars = shelf_variables(&variable(
        "OWN_PORT",
        r#"{ provided = "multiverse/port", process = "web" }"#,
        false,
    ));
    assert_eq!(vars["OWN_PORT"], "41002");
}

#[test]
fn a_checkout_that_the_workspace_does_not_have_fails_with_provided_unknown() {
    let failure = shelf_failure(&variable(
        "CATALOGUE_PORT",
        r#"{ provided = "multiverse/port", app = "library/api" }"#,
        false,
    ));
    assert!(
        matches!(&failure.kind, UnrunnableKind::ProvidedUnknown(binds) if unit_and_port(binds.first()).0 == "library/api"),
        "{failure:?}"
    );
    assert!(
        failure.message.contains("no checkout \"library\""),
        "{failure:?}"
    );
}

#[test]
fn a_merged_name_does_not_name_a_unit_of_another_checkout() {
    let failure = shelf_failure(&variable(
        "CATALOGUE_PORT",
        r#"{ provided = "multiverse/port", app = "catalogue-api" }"#,
        false,
    ));
    assert!(
        matches!(&failure.kind, UnrunnableKind::ProvidedUnknown(binds) if unit_and_port(binds.first()).0 == "catalogue-api"),
        "{failure:?}"
    );
}

/// Returns the plan of [`MERGED`] when the shelf's starmap file holds
/// `spec`, with every host port.
fn shelf_plan(spec: &str) -> Built {
    let dir = workspace_with(spec);
    plan_in(dir.path(), &ports(), ProxyUrls::default()).unwrap()
}

#[test]
fn an_optional_variable_bound_to_a_checkout_that_the_workspace_lacks_is_left_unset_with_one_note() {
    let built = shelf_plan(&variable(
        "LEDGER_URL",
        r#"{ provided = "multiverse/url", app = "ledger/api" }"#,
        true,
    ));
    let vars = resolved(&built, "shelf-web");
    assert!(!vars.contains_key("LEDGER_URL"), "{vars:?}");
    let notes = built.notes.get("shelf-web").cloned().unwrap_or_default();
    assert_eq!(notes.len(), 1, "{notes:?}");
    let crate::runs::ProcessNote::ProvidedSkipped {
        variable,
        checkout,
        message,
    } = &notes[0]
    else {
        panic!("{notes:?}");
    };
    assert_eq!(variable, "LEDGER_URL");
    assert_eq!(checkout, "ledger");
    assert_eq!(
        message,
        "left LEDGER_URL unset, because the workspace has no checkout \"ledger\""
    );
    assert!(!notes[0].is_warning());
}

#[test]
fn an_optional_variable_bound_to_a_checkout_that_the_workspace_has_resolves_to_its_host_port() {
    let built = shelf_plan(&variable(
        "CATALOGUE_URL",
        r#"{ provided = "multiverse/url", app = "catalogue/api" }"#,
        true,
    ));
    assert_eq!(
        resolved(&built, "shelf-web")["CATALOGUE_URL"],
        "http://127.0.0.1:41000"
    );
    assert!(built.notes.get("shelf-web").is_none_or(Vec::is_empty));
}

#[test]
fn a_required_variable_bound_to_a_checkout_that_the_workspace_lacks_still_fails_with_provided_unknown()
 {
    let failure = shelf_failure(&variable(
        "LEDGER_URL",
        r#"{ provided = "multiverse/url", app = "ledger/api" }"#,
        false,
    ));
    assert!(
        matches!(&failure.kind, UnrunnableKind::ProvidedUnknown(binds) if unit_and_port(binds.first()).0 == "ledger/api"),
        "{failure:?}"
    );
}

#[test]
fn an_optional_bind_to_a_unit_that_a_present_checkout_lacks_still_fails_with_provided_unknown() {
    let failure = shelf_failure(&variable(
        "CATALOGUE_URL",
        r#"{ provided = "multiverse/url", app = "catalogue/apii" }"#,
        true,
    ));
    assert!(
        matches!(&failure.kind, UnrunnableKind::ProvidedUnknown(binds) if unit_and_port(binds.first()).0 == "catalogue/apii"),
        "{failure:?}"
    );
    let built = shelf_plan(&variable(
        "CATALOGUE_URL",
        r#"{ provided = "multiverse/url", app = "catalogue/api" }"#,
        true,
    ));
    assert!(resolved(&built, "shelf-web").contains_key("CATALOGUE_URL"));
}

#[test]
fn an_optional_bind_to_a_port_that_a_present_unit_lacks_still_fails_with_provided_unknown() {
    let failure = shelf_failure(&variable(
        "CATALOGUE_PORT",
        r#"{ provided = "multiverse/port", app = "catalogue/api", port = "grpc" }"#,
        true,
    ));
    assert!(
        matches!(&failure.kind, UnrunnableKind::ProvidedUnknown(binds) if unit_and_port(binds.first()).1 == "grpc"),
        "{failure:?}"
    );
    let built = shelf_plan(&variable(
        "CATALOGUE_PORT",
        r#"{ provided = "multiverse/port", app = "catalogue/api", port = "admin" }"#,
        true,
    ));
    assert_eq!(resolved(&built, "shelf-web")["CATALOGUE_PORT"], "41001");
}

#[test]
fn the_permissions_check_admits_an_optional_bind_to_a_missing_checkout_with_no_ports_given() {
    let dir = workspace_with(&variable(
        "LEDGER_URL",
        r#"{ provided = "multiverse/url", app = "ledger/api" }"#,
        true,
    ));
    let manifest = Manifest::parse(MERGED, Path::new("/repo/mxv.toml")).unwrap();
    let workspace = WorkspaceName::try_from("triage".to_owned()).unwrap();
    let id = WorkspaceId::try_from("ws-1".to_owned()).unwrap();
    let none = BTreeMap::new();
    let shelf = dir.path().join("shelf");
    let inputs = Inputs {
        manifest: &manifest,
        workspace: &workspace,
        id: &id,
        checkout: &shelf,
        roots: roots_of(dir.path()),
        ports: &none,
        workspace_dir: None,
        grace: Duration::from_secs(5),
        caller: &CallerEnvironment::default(),
        own_command: None,
        urls: ProxyUrls::default(),
        read_starmaps: true,
        origins: Vec::new(),
        native: Default::default(),
    };
    let granted = permissions(&inputs, &["shelf-web".parse().unwrap()]);
    assert!(granted.is_ok(), "{:?}", granted.err());
}

/// Returns the unit and port that `bind` names, or an empty unit and the
/// port `listen` when it names no unit.
fn unit_and_port(bind: &RefusedBind) -> (&str, &str) {
    match &bind.target {
        BindTarget::Unit { app, port, .. } => (app.as_str(), port.as_str()),
        BindTarget::Need(_) | BindTarget::Deployed { .. } | BindTarget::Unread => ("", "listen"),
    }
}

/// Returns the checkout or deployed folder that `bind` names, if any.
fn checkout_of(bind: &RefusedBind) -> Option<&str> {
    match &bind.target {
        BindTarget::Unit { checkout, .. } => checkout.as_deref(),
        BindTarget::Need(need) => need.deployed.as_deref(),
        BindTarget::Deployed { folder } => Some(folder),
        BindTarget::Unread => None,
    }
}

/// Returns the need that `bind` names, if it names one.
fn need_of(bind: &RefusedBind) -> Option<&NeedTarget> {
    match &bind.target {
        BindTarget::Need(need) => Some(need),
        BindTarget::Unit { .. } | BindTarget::Deployed { .. } | BindTarget::Unread => None,
    }
}

/// Returns the origin of the missing repository of the need that `bind`
/// names, if it names one.
fn repo_of(bind: &RefusedBind) -> Option<String> {
    need_of(bind)
        .and_then(|need| need.missing_repo.as_ref())
        .map(|repo| repo.origin.to_string())
}

/// Returns the variable, unit and port of each bind that `failure` lists,
/// or panics when it is not [`UnrunnableKind::ProvidedUnknown`].
fn bind_names(failure: &Unrunnable) -> Vec<(&str, &str, &str)> {
    let UnrunnableKind::ProvidedUnknown(binds) = &failure.kind else {
        panic!("not provided_unknown: {failure:?}");
    };
    binds
        .iter()
        .map(|bind| {
            (
                bind.variable.as_str(),
                unit_and_port(bind).0,
                unit_and_port(bind).1,
            )
        })
        .collect()
}

/// Returns the failure of the permissions check of `shelf-web`, with no
/// host ports given, when the shelf's starmap file holds `spec`.
fn permissions_failure(spec: &str) -> Unrunnable {
    let dir = workspace_with(spec);
    let manifest = Manifest::parse(MERGED, Path::new("/repo/mxv.toml")).unwrap();
    let workspace = WorkspaceName::try_from("triage".to_owned()).unwrap();
    let id = WorkspaceId::try_from("ws-1".to_owned()).unwrap();
    let none = BTreeMap::new();
    let shelf = dir.path().join("shelf");
    let inputs = Inputs {
        manifest: &manifest,
        workspace: &workspace,
        id: &id,
        checkout: &shelf,
        roots: roots_of(dir.path()),
        ports: &none,
        workspace_dir: None,
        grace: Duration::from_secs(5),
        caller: &CallerEnvironment::default(),
        own_command: None,
        urls: ProxyUrls::default(),
        read_starmaps: true,
        origins: Vec::new(),
        native: Default::default(),
    };
    match permissions(&inputs, &["shelf-web".parse().unwrap()]) {
        Ok(_) => panic!("the permissions check passed"),
        Err(unrunnable) => unrunnable,
    }
}

#[test]
fn two_required_binds_to_two_missing_checkouts_fail_once_and_the_failure_lists_both() {
    let spec = variable(
        "LEDGER_URL",
        r#"{ provided = "multiverse/url", app = "ledger/api" }"#,
        false,
    ) + &variable(
        "LIBRARY_PORT",
        r#"{ provided = "multiverse/port", app = "library/api", port = "http" }"#,
        false,
    );
    for failure in [permissions_failure(&spec), shelf_failure(&spec)] {
        assert_eq!(
            bind_names(&failure),
            [
                ("LEDGER_URL", "ledger/api", "listen"),
                ("LIBRARY_PORT", "library/api", "http"),
            ],
            "{failure:?}"
        );
        let UnrunnableKind::ProvidedUnknown(binds) = &failure.kind else {
            panic!("{failure:?}");
        };
        assert_eq!(binds.len(), 2);
        for (bind, checkout) in binds.iter().zip(["ledger", "library"]) {
            assert_eq!(bind.unit, "shelf-web", "{bind:?}");
            assert_eq!(checkout_of(bind), Some(checkout), "{bind:?}");
            assert!(
                bind.reason
                    .contains(&format!("the workspace has no checkout \"{checkout}\"")),
                "{bind:?}"
            );
            assert!(bind.message.contains(&bind.variable), "{bind:?}");
            assert!(
                bind.message.contains("starmap.toml\" of `shelf-web`"),
                "{bind:?}"
            );
        }
        assert_eq!(failure.unit.as_deref(), Some("shelf-web"));
        assert!(
            failure.message.contains("2 provided variables"),
            "{failure:?}"
        );
    }
}

#[test]
fn a_wrong_qualifier_and_a_missing_checkout_in_one_file_are_both_listed() {
    let failure = permissions_failure(
        &(variable(
            "CATALOGUE_PORT",
            r#"{ provided = "multiverse/port", app = "catalogue/api", scheme = "https" }"#,
            false,
        ) + &variable(
            "LEDGER_URL",
            r#"{ provided = "multiverse/url", app = "ledger/api" }"#,
            false,
        )),
    );
    assert_eq!(
        bind_names(&failure),
        [
            ("CATALOGUE_PORT", "catalogue/api", "listen"),
            ("LEDGER_URL", "ledger/api", "listen"),
        ],
        "{failure:?}"
    );
    let UnrunnableKind::ProvidedUnknown(binds) = &failure.kind else {
        panic!("{failure:?}");
    };
    assert!(binds.first().reason.contains("\"scheme\""), "{failure:?}");
}

#[test]
fn an_optional_bind_to_a_missing_checkout_is_not_listed_beside_a_refused_bind() {
    let spec = variable(
        "LEDGER_URL",
        r#"{ provided = "multiverse/url", app = "ledger/api" }"#,
        true,
    ) + &variable(
        "LIBRARY_URL",
        r#"{ provided = "multiverse/url", app = "library/api" }"#,
        false,
    );
    for failure in [permissions_failure(&spec), shelf_failure(&spec)] {
        assert_eq!(
            bind_names(&failure),
            [("LIBRARY_URL", "library/api", "listen")],
            "{failure:?}"
        );
    }
}

#[test]
fn an_optional_bind_to_a_unit_that_a_present_checkout_lacks_is_listed_beside_a_required_one() {
    let failure = permissions_failure(
        &(variable(
            "CATALOGUE_URL",
            r#"{ provided = "multiverse/url", app = "catalogue/apii" }"#,
            true,
        ) + &variable(
            "LIBRARY_URL",
            r#"{ provided = "multiverse/url", app = "library/api" }"#,
            false,
        )),
    );
    assert_eq!(
        bind_names(&failure),
        [
            ("CATALOGUE_URL", "catalogue/apii", "listen"),
            ("LIBRARY_URL", "library/api", "listen"),
        ],
        "{failure:?}"
    );
}

/// Returns the result of the permissions check of `units`, with no host
/// ports given, in a workspace whose merged manifest is `manifest` and whose files
/// below the shelf's checkout are `files`, each a relative path and its
/// text.
fn permissions_of(
    manifest: &Manifest,
    files: &[(&str, &str)],
    units: &[&str],
) -> Result<BTreeMap<AppName, phase::Grant>, Unrunnable> {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("shelf/catalogue")).unwrap();
    for (path, body) in files {
        write(dir.path().join("shelf").join(path), body);
    }
    let workspace = WorkspaceName::try_from("triage".to_owned()).unwrap();
    let id = WorkspaceId::try_from("ws-1".to_owned()).unwrap();
    let none = BTreeMap::new();
    let shelf = dir.path().join("shelf");
    let inputs = Inputs {
        manifest,
        workspace: &workspace,
        id: &id,
        checkout: &shelf,
        roots: roots_of(dir.path()),
        ports: &none,
        workspace_dir: None,
        grace: Duration::from_secs(5),
        caller: &CallerEnvironment::default(),
        own_command: None,
        urls: ProxyUrls::default(),
        read_starmaps: true,
        origins: Vec::new(),
        native: Default::default(),
    };
    let units: Vec<phase::AppName> = units.iter().map(|unit| unit.parse().unwrap()).collect();
    permissions(&inputs, &units)
}

/// A starmap file that binds the required `LEDGER_URL` to the checkout
/// `ledger`, which the workspace does not have.
fn ledger_bind() -> String {
    variable(
        "LEDGER_URL",
        r#"{ provided = "multiverse/url", app = "ledger/api" }"#,
        false,
    )
}

#[test]
fn the_permissions_check_reports_an_invalid_starmap_file_alone_beside_another_units_wrong_bind() {
    let manifest = merged();
    let bind = ledger_bind();
    let files = [
        ("catalogue/starmap.toml", bind.as_str()),
        ("starmap.toml", "[variables.BROKEN]\npurpose = 3\n"),
    ];
    for units in [
        ["catalogue-api", "shelf-web"],
        ["shelf-web", "catalogue-api"],
    ] {
        let failure = permissions_of(&manifest, &files, &units).unwrap_err();
        assert!(
            matches!(&failure.kind, UnrunnableKind::StarmapInvalid { file: Some(file) } if file.ends_with("starmap.toml") && !file.to_string_lossy().contains("catalogue")),
            "{units:?}: {failure:?}"
        );
        assert_eq!(failure.unit.as_deref(), Some("shelf-web"), "{failure:?}");
    }
    let failure =
        permissions_of(&manifest, &files[..1], &["catalogue-api", "shelf-web"]).unwrap_err();
    assert_eq!(
        bind_names(&failure),
        [("LEDGER_URL", "ledger/api", "listen")],
        "{failure:?}"
    );
}

/// Returns [`MERGED`], parsed.
fn merged() -> Manifest {
    Manifest::parse(MERGED, Path::new("/repo/mxv.toml")).unwrap()
}

/// Returns [`MERGED`] with a process `stray` that runs in a directory
/// outside every checkout of the workspace, which the plan cannot place.
/// A workspace manifest gives each process an absolute `cwd`, which a
/// checkout's own manifest cannot, so the test sets it after parsing.
fn with_stray() -> Manifest {
    let text = format!("{MERGED}\n[processes.stray]\nargv = [\"stray\"]\ncwd = \"stray\"\n");
    let mut manifest = Manifest::parse(&text, Path::new("/repo/mxv.toml")).unwrap();
    manifest.processes.get_mut("stray").unwrap().cwd = std::path::PathBuf::from("/nowhere/stray");
    manifest
}

#[test]
fn a_wrong_bind_is_reported_ahead_of_another_units_plan_failure_in_either_order() {
    let manifest = with_stray();
    let bind = ledger_bind();
    let files = [("starmap.toml", bind.as_str())];
    for units in [["shelf-web", "stray"], ["stray", "shelf-web"]] {
        let failure = permissions_of(&manifest, &files, &units).unwrap_err();
        assert_eq!(
            bind_names(&failure),
            [("LEDGER_URL", "ledger/api", "listen")],
            "{units:?}: {failure:?}"
        );
    }
    let failure = permissions_of(&manifest, &[], &["shelf-web", "stray"]).unwrap_err();
    assert_eq!(failure.kind, UnrunnableKind::Plan, "{failure:?}");
    assert_eq!(failure.unit.as_deref(), Some("stray"), "{failure:?}");
}

/// The needs of the shelf's `mxv.toml`: the catalogue's `http` port, its
/// unit `api`, its port `admin`, and a port of the ledger, which the
/// workspace has no checkout of.
const SHELF_NEEDS: &str = r#"
[needs.catalogue-http]
repo = "github.com/acme/catalogue"
from = "http"

[needs.catalogue-api]
repo = "github.com/acme/catalogue"
from = "api"

[needs.catalogue-admin]
repo = "github.com/acme/catalogue"
from = "admin"

[needs.ledger-http]
repo = "github.com/acme/ledger"
from = "http"

[needs.library-http]
repo = "github.com/acme/library"
from = "http"

[needs.catalogue-search]
repo = "github.com/acme/catalogue"
from = "search"

[needs.pricing]
contract = "acme.pricing"
from = "http"
"#;

/// The checkouts of [`MERGED`] with the keys of their mirrors: `catalogue`
/// from `github.com/acme/<catalogue>` and `shelf` from
/// `github.com/acme/shelf`.
fn origins_with(catalogue: &str) -> Vec<CheckoutOrigin> {
    vec![
        CheckoutOrigin {
            folder: "catalogue".to_owned(),
            mirror: CheckoutMirror::Key(format!("github.com/acme/{catalogue}.git").into()),
        },
        CheckoutOrigin {
            folder: "shelf".to_owned(),
            mirror: CheckoutMirror::Key("github.com/acme/shelf.git".into()),
        },
    ]
}

/// Returns [`MERGED`] whose shelf checkout's `mxv.toml` declares `needs`.
fn merged_with_needs(needs: &str) -> Manifest {
    let mut manifest = merged();
    let parsed = crate::needs::parse(needs, &|_| false);
    manifest
        .needs
        .insert(Holder::Checkout("shelf".to_owned()), parsed.declared);
    manifest
}

/// Builds the plan of [`MERGED`], whose shelf declares [`SHELF_NEEDS`],
/// with every host port, when the shelf's starmap file holds `spec` and
/// the workspace's checkouts are `origins`, and also runs the permissions
/// check of `shelf-web` with no host ports given.
fn with_needs(
    spec: &str,
    needs: &str,
    origins: Vec<CheckoutOrigin>,
) -> (
    Result<Built, Unrunnable>,
    Result<BTreeMap<AppName, phase::Grant>, Unrunnable>,
) {
    let dir = workspace_with(spec);
    let manifest = merged_with_needs(needs);
    let workspace = WorkspaceName::try_from("triage".to_owned()).unwrap();
    let id = WorkspaceId::try_from("ws-1".to_owned()).unwrap();
    let ports = ports();
    let none = BTreeMap::new();
    let caller = CallerEnvironment::default();
    let shelf = dir.path().join("shelf");
    let inputs = |ports| Inputs {
        manifest: &manifest,
        workspace: &workspace,
        id: &id,
        checkout: &shelf,
        roots: roots_of(dir.path()),
        ports,
        workspace_dir: None,
        grace: Duration::from_secs(5),
        caller: &caller,
        own_command: None,
        urls: ProxyUrls::default(),
        read_starmaps: true,
        origins: origins.clone(),
        native: Default::default(),
    };
    (
        build(&inputs(&ports)),
        permissions(&inputs(&none), &["shelf-web".parse().unwrap()]),
    )
}

/// Returns the shelf's variables when its starmap file holds `spec` and
/// its needs are [`SHELF_NEEDS`].
fn need_variables(spec: &str, origins: Vec<CheckoutOrigin>) -> BTreeMap<String, String> {
    let (built, granted) = with_needs(spec, SHELF_NEEDS, origins);
    assert!(granted.is_ok(), "{:?}", granted.err());
    resolved(&built.unwrap(), "shelf-web")
}

/// Returns the binds that the plan and the permissions check refuse when
/// the shelf's starmap file holds `spec` and its needs are `needs`, after
/// checking that both refuse the same binds.
fn need_refusals(spec: &str, needs: &str) -> Vec<crate::phase_plan::RefusedBind> {
    let (built, granted) = with_needs(spec, needs, origins_with("catalogue"));
    let (Err(built), Err(granted)) = (built, granted) else {
        panic!("a need bind was not refused");
    };
    let listed = |failure: &Unrunnable| {
        let UnrunnableKind::ProvidedUnknown(binds) = &failure.kind else {
            panic!("not provided_unknown: {failure:?}");
        };
        binds.iter().cloned().collect::<Vec<_>>()
    };
    assert_eq!(listed(&built), listed(&granted));
    listed(&built)
}

#[test]
fn a_need_bind_resolves_to_the_url_of_the_port_its_need_names_in_the_checkout_of_its_repository() {
    let vars = need_variables(
        &variable(
            "CATALOGUE_URL",
            r#"{ provided = "multiverse/url", need = "catalogue-http" }"#,
            false,
        ),
        origins_with("catalogue"),
    );
    assert_eq!(vars["CATALOGUE_URL"], "http://127.0.0.1:41000");
}

#[test]
fn a_need_bind_matches_its_repository_by_origin_whatever_the_checkouts_folder() {
    let spec = variable(
        "CATALOGUE_URL",
        r#"{ provided = "multiverse/url", need = "books-http" }"#,
        false,
    );
    let needs = "[needs.books-http]\nrepo = \"github.com/acme/books\"\nfrom = \"http\"\n";
    let (built, granted) = with_needs(&spec, needs, origins_with("books"));
    assert!(granted.is_ok(), "{:?}", granted.err());
    assert_eq!(
        resolved(&built.unwrap(), "shelf-web")["CATALOGUE_URL"],
        "http://127.0.0.1:41000"
    );
}

#[test]
fn a_checkout_without_a_mirror_matches_a_need_by_its_folder() {
    let mut origins = origins_with("catalogue");
    origins[0].mirror = CheckoutMirror::Worktree;
    let vars = need_variables(
        &variable(
            "CATALOGUE_URL",
            r#"{ provided = "multiverse/url", need = "catalogue-http" }"#,
            false,
        ),
        origins,
    );
    assert_eq!(vars["CATALOGUE_URL"], "http://127.0.0.1:41000");
}

#[test]
fn a_port_need_bind_gives_the_host_port_of_a_named_port_or_of_a_units_listen_port() {
    let vars = need_variables(
        &(variable(
            "ADMIN_PORT",
            r#"{ provided = "multiverse/port", need = "catalogue-admin" }"#,
            false,
        ) + &variable(
            "API_PORT",
            r#"{ provided = "multiverse/port", need = "catalogue-api" }"#,
            false,
        )),
        origins_with("catalogue"),
    );
    assert_eq!(vars["ADMIN_PORT"], "41001");
    assert_eq!(vars["API_PORT"], "41000");
}

#[test]
fn required_need_binds_to_missing_repositories_are_refused_with_their_origins() {
    let binds = need_refusals(
        &(variable(
            "LEDGER_URL",
            r#"{ provided = "multiverse/url", need = "ledger-http" }"#,
            false,
        ) + &variable(
            "LIBRARY_PORT",
            r#"{ provided = "multiverse/port", need = "library-http" }"#,
            false,
        )),
        SHELF_NEEDS,
    );
    let found: Vec<(&str, Option<&str>, Option<String>)> = binds
        .iter()
        .map(|bind| {
            (
                bind.variable.as_str(),
                need_of(bind).map(|need| need.name.as_str()),
                repo_of(bind),
            )
        })
        .collect();
    assert_eq!(
        found,
        [
            (
                "LEDGER_URL",
                Some("ledger-http"),
                Some("github.com/acme/ledger".to_owned())
            ),
            (
                "LIBRARY_PORT",
                Some("library-http"),
                Some("github.com/acme/library".to_owned())
            ),
        ]
    );
    for bind in &binds {
        assert!(
            need_of(bind)
                .map(|need| need.file.as_path())
                .is_some_and(|file| file.ends_with("shelf/mxv.toml")),
            "{bind:?}"
        );
        assert_eq!(checkout_of(bind), None, "{bind:?}");
        assert!(
            bind.message.contains(&format!(
                "binds {} to the need \"{}\"",
                bind.variable,
                need_of(bind).map(|need| need.name.as_str()).unwrap()
            )),
            "{bind:?}"
        );
        assert!(
            bind.reason.contains(&format!(
                "the workspace has no checkout of \"{}\"",
                repo_of(bind).unwrap()
            )),
            "{bind:?}"
        );
    }
}

#[test]
fn an_optional_need_bind_to_a_missing_repository_is_left_unset_with_one_note() {
    let (built, granted) = with_needs(
        &variable(
            "LEDGER_URL",
            r#"{ provided = "multiverse/url", need = "ledger-http" }"#,
            true,
        ),
        SHELF_NEEDS,
        origins_with("catalogue"),
    );
    assert!(granted.is_ok(), "{:?}", granted.err());
    let built = built.unwrap();
    assert!(!resolved(&built, "shelf-web").contains_key("LEDGER_URL"));
    let notes = built.notes.get("shelf-web").cloned().unwrap_or_default();
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert_eq!(
        notes[0].message(),
        "left LEDGER_URL unset, because the workspace has no checkout of \"github.com/acme/ledger\", which the need \"ledger-http\" names"
    );
}

#[test]
fn a_need_beside_app_or_port_is_refused() {
    for bind in [
        r#"{ provided = "multiverse/url", need = "catalogue-http", app = "catalogue/api" }"#,
        r#"{ provided = "multiverse/url", need = "catalogue-http", port = "http" }"#,
    ] {
        let binds = need_refusals(&variable("CATALOGUE_URL", bind, false), SHELF_NEEDS);
        assert_eq!(binds.len(), 1, "{binds:?}");
        assert!(
            binds[0]
                .reason
                .contains("`need` takes no `process`, `app` or `port` beside it"),
            "{binds:?}"
        );
        assert_eq!(
            need_of(&binds[0]).map(|need| need.name.as_str()),
            Some("catalogue-http")
        );
    }
}

#[test]
fn an_undeclared_a_refused_and_a_contract_need_are_refused_and_say_why() {
    let refused_need = "[needs.ledger-http]\nrepo = \"github.com/acme/ledger\"\nfrom = \"http\"\noptional = true\n";
    for (needs, need, said) in [
        (SHELF_NEEDS, "auth-api", "declares no need \"auth-api\""),
        (
            refused_need,
            "ledger-http",
            "a [needs.*] table that mxv refused",
        ),
        (SHELF_NEEDS, "pricing", "names the contract `acme.pricing`"),
        (
            SHELF_NEEDS,
            "catalogue-search",
            "has no port or unit `search`",
        ),
    ] {
        let binds = need_refusals(
            &variable(
                "SOME_URL",
                &format!(r#"{{ provided = "multiverse/url", need = "{need}" }}"#),
                false,
            ),
            needs,
        );
        assert_eq!(binds.len(), 1, "{binds:?}");
        assert!(binds[0].reason.contains(said), "{need}: {binds:?}");
        assert_eq!(repo_of(&binds[0]), None, "{binds:?}");
    }
}

#[test]
fn a_folder_bind_to_a_missing_checkout_names_the_repository_of_a_need_with_that_name() {
    let binds = need_refusals(
        &variable(
            "LEDGER_URL",
            r#"{ provided = "multiverse/url", app = "ledger/api" }"#,
            false,
        ),
        SHELF_NEEDS,
    );
    assert_eq!(binds.len(), 1, "{binds:?}");
    let bind = &binds[0];
    assert!(
        bind.reason.contains(
            "names the repository \"github.com/acme/ledger\", which is likely the one to add"
        ),
        "{bind:?}"
    );
    assert_eq!(repo_of(bind), None, "{bind:?}");
    assert_eq!(need_of(bind), None, "{bind:?}");
    assert_eq!(checkout_of(bind), Some("ledger"), "{bind:?}");
}

#[test]
fn a_folder_bind_that_no_needs_repository_names_keeps_the_text_it_had() {
    let binds = need_refusals(
        &variable(
            "SHOP_URL",
            r#"{ provided = "multiverse/url", app = "shop/api" }"#,
            false,
        ),
        SHELF_NEEDS,
    );
    assert_eq!(
        binds[0].reason,
        "the workspace has no checkout \"shop\"; its checkouts are \"catalogue\", \"shelf\""
    );
}

/// Returns the plan and the permissions check of the process `unit` of
/// `manifest` in `dir`, whose checkouts are `checkouts` below `dir`, whose
/// manifest checkout is `dir/<checkouts[0]>` and whose mirrors are
/// `origins`, with every host port of `ports` given to the plan.
fn plan_of_unit(
    manifest: &Manifest,
    dir: &Path,
    checkouts: &[&str],
    unit: &str,
    origins: Vec<CheckoutOrigin>,
    ports: &BTreeMap<String, u16>,
) -> (
    Result<Built, Unrunnable>,
    Result<BTreeMap<AppName, phase::Grant>, Unrunnable>,
) {
    let workspace = WorkspaceName::try_from("triage".to_owned()).unwrap();
    let id = WorkspaceId::try_from("ws-1".to_owned()).unwrap();
    let none = BTreeMap::new();
    let caller = CallerEnvironment::default();
    let checkout = dir.join(checkouts[0]);
    let roots: Vec<std::path::PathBuf> = checkouts
        .iter()
        .map(|folder| dir.join(folder))
        .chain([dir.to_path_buf()])
        .collect();
    let inputs = |ports| Inputs {
        manifest,
        workspace: &workspace,
        id: &id,
        checkout: &checkout,
        roots: roots.clone(),
        ports,
        workspace_dir: None,
        grace: Duration::from_secs(5),
        caller: &caller,
        own_command: None,
        urls: ProxyUrls::default(),
        read_starmaps: true,
        origins: origins.clone(),
        native: Default::default(),
    };
    (
        build(&inputs(ports)),
        permissions(&inputs(&none), &[unit.parse().unwrap()]),
    )
}

/// The need of the catalogue's `http` port, as the workspace manifest
/// declares it.
const WORKSPACE_NEEDS: &str =
    "[needs.catalogue-http]\nrepo = \"github.com/acme/catalogue\"\nfrom = \"http\"\n";

/// A required `CATALOGUE_URL` bound to the need `catalogue-http`.
fn catalogue_need() -> String {
    variable(
        "CATALOGUE_URL",
        r#"{ provided = "multiverse/url", need = "catalogue-http" }"#,
        false,
    )
}

#[test]
fn a_process_of_the_workspace_directory_reads_the_workspace_manifests_needs() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path().join("starmap.toml"), catalogue_need());
    let text = format!("{MERGED}\n[processes.hub]\nargv = [\"hub\"]\ncwd = \"hub\"\n");
    let mut manifest = Manifest::parse(&text, Path::new("/repo/mxv.toml")).unwrap();
    manifest.processes.get_mut("hub").unwrap().cwd = dir.path().to_path_buf();
    manifest.needs.insert(
        Holder::Workspace,
        crate::needs::parse(WORKSPACE_NEEDS, &|_| false).declared,
    );
    let (built, granted) = plan_of_unit(
        &manifest,
        dir.path(),
        &["shelf", "catalogue"],
        "hub",
        origins_with("catalogue"),
        &ports(),
    );
    assert!(granted.is_ok(), "{:?}", granted.err());
    assert_eq!(
        resolved(&built.unwrap(), "hub")["CATALOGUE_URL"],
        "http://127.0.0.1:41000"
    );
}

#[test]
fn a_process_of_one_of_several_checkouts_does_not_read_the_workspace_manifests_needs() {
    let dir = workspace_with(&catalogue_need());
    let mut manifest = merged();
    manifest.needs.insert(
        Holder::Workspace,
        crate::needs::parse(WORKSPACE_NEEDS, &|_| false).declared,
    );
    let (built, granted) = plan_of_unit(
        &manifest,
        dir.path(),
        &["shelf", "catalogue"],
        "shelf-web",
        origins_with("catalogue"),
        &ports(),
    );
    for failure in [built.err().unwrap(), granted.err().unwrap()] {
        let UnrunnableKind::ProvidedUnknown(binds) = &failure.kind else {
            panic!("{failure:?}");
        };
        assert!(
            binds
                .first()
                .reason
                .contains("declares no need \"catalogue-http\""),
            "{failure:?}"
        );
    }
}

#[test]
fn a_process_of_the_only_checkout_reads_the_workspace_manifests_needs() {
    let dir = workspace_with(&variable(
        "OWN_URL",
        r#"{ provided = "multiverse/url", need = "own-http" }"#,
        false,
    ));
    let mut manifest = Manifest::parse(
        "ports = [\"http\"]\n\n[processes.web]\nargv = [\"web\"]\nports = { PORT = \"http\" }\nlisten = \"http\"\n",
        Path::new("/repo/mxv.toml"),
    )
    .unwrap();
    manifest.needs.insert(
        Holder::Workspace,
        crate::needs::parse(
            "[needs.own-http]\nrepo = \"github.com/acme/shelf\"\nfrom = \"http\"\n",
            &|_| false,
        )
        .declared,
    );
    let origins = vec![CheckoutOrigin {
        folder: "shelf".to_owned(),
        mirror: CheckoutMirror::Key("github.com/acme/shelf.git".into()),
    }];
    let (built, granted) = plan_of_unit(
        &manifest,
        dir.path(),
        &["shelf"],
        "web",
        origins,
        &BTreeMap::from([("http".to_owned(), 42_000)]),
    );
    assert!(granted.is_ok(), "{:?}", granted.err());
    assert_eq!(
        resolved(&built.unwrap(), "web")["OWN_URL"],
        "http://127.0.0.1:42000"
    );
}

#[test]
fn a_mirror_matches_a_need_only_by_its_whole_key() {
    for mirror in [
        CheckoutMirror::Key("local/srv/github.com/acme/catalogue.git".into()),
        CheckoutMirror::Elsewhere,
    ] {
        let mut origins = origins_with("catalogue");
        origins[0].mirror = mirror.clone();
        let (built, granted) = with_needs(&catalogue_need(), SHELF_NEEDS, origins);
        for failure in [built.err().unwrap(), granted.err().unwrap()] {
            let UnrunnableKind::ProvidedUnknown(binds) = &failure.kind else {
                panic!("{mirror:?}: {failure:?}");
            };
            assert_eq!(
                repo_of(binds.first()).as_deref(),
                Some("github.com/acme/catalogue"),
                "{mirror:?}"
            );
        }
    }
}

/// The needs of the shelf, whose ledger origin is a URL with a password.
const SECRET_NEEDS: &str = "[needs.ledger-http]\nrepo = \"https://someone:s3cret@github.com/acme/ledger\"\nfrom = \"http\"\n";

#[test]
fn a_password_in_a_needs_repository_url_reaches_no_refusal_or_note() {
    let binds = need_refusals(
        &(variable(
            "LEDGER_URL",
            r#"{ provided = "multiverse/url", need = "ledger-http" }"#,
            false,
        ) + &variable(
            "LEDGER_API",
            r#"{ provided = "multiverse/url", app = "ledger/api" }"#,
            false,
        )),
        SECRET_NEEDS,
    );
    assert_eq!(binds.len(), 2, "{binds:?}");
    assert!(!format!("{binds:?}").contains("s3cret"), "{binds:?}");
    let need = binds
        .iter()
        .find(|bind| bind.variable == "LEDGER_URL")
        .unwrap();
    assert_eq!(repo_of(need), None, "{binds:?}");
    let (built, _) = with_needs(
        &variable(
            "LEDGER_URL",
            r#"{ provided = "multiverse/url", need = "ledger-http" }"#,
            true,
        ),
        SECRET_NEEDS,
        origins_with("catalogue"),
    );
    let Err(refused) = built else {
        panic!("a need whose repo holds a password is refused, so its bind is too");
    };
    assert!(!format!("{refused:?}").contains("s3cret"), "{refused:?}");
}

#[test]
fn a_folder_bind_names_the_checkout_that_already_holds_a_needs_repository() {
    let mut origins = origins_with("catalogue");
    origins[0].mirror = CheckoutMirror::Key("github.com/acme/ledger.git".into());
    let (built, _) = with_needs(
        &variable(
            "LEDGER_URL",
            r#"{ provided = "multiverse/url", app = "ledger/api" }"#,
            false,
        ),
        SHELF_NEEDS,
        origins,
    );
    let failure = built.err().unwrap();
    let UnrunnableKind::ProvidedUnknown(binds) = &failure.kind else {
        panic!("{failure:?}");
    };
    let reason = &binds.first().reason;
    assert!(
        reason.contains(
            "names the repository \"github.com/acme/ledger\", which the workspace has as the checkout \"catalogue\""
        ),
        "{reason}"
    );
    assert!(!reason.contains("likely the one to add"), "{reason}");
}

#[test]
fn an_ssh_origin_keeps_its_user_name_and_a_need_whose_repo_holds_a_password_prints_none() {
    let bind = variable(
        "LEDGER_URL",
        r#"{ provided = "multiverse/url", need = "ledger-http" }"#,
        false,
    );
    let needs = |repo: &str| format!("[needs.ledger-http]\nrepo = \"{repo}\"\nfrom = \"http\"\n");
    let shown = "ssh://git@github.com/acme/ledger";
    let binds = need_refusals(&bind, &needs(shown));
    assert_eq!(repo_of(&binds[0]).as_deref(), Some(shown));
    assert!(binds[0].reason.contains(shown), "{binds:?}");
    for repo in [
        "ssh://git:s3cret@github.com/acme/ledger",
        "https://someone:s3cret@github.com/acme/ledger",
        "someone:s3cret@github.com:acme/ledger",
        "ssh://github.com/acme/ledger/https://u:s3cret@x.example/y",
    ] {
        let binds = need_refusals(&bind, &needs(repo));
        assert_eq!(repo_of(&binds[0]), None, "{repo}");
        assert!(!format!("{binds:?}").contains("s3cret"), "{binds:?}");
    }
}

#[test]
fn a_refused_bind_leaves_out_an_ssh_user_other_than_git() {
    for (repo, shown) in [
        (
            "ssh://deploy@github.com/acme/ledger",
            "\"ssh://github.com/acme/ledger\"",
        ),
        (
            "deploy@github.com:acme/ledger",
            "\"github.com:acme/ledger\"",
        ),
    ] {
        let needs = format!("[needs.ledger-http]\nrepo = \"{repo}\"\nfrom = \"http\"\n");
        for bind in [
            r#"{ provided = "multiverse/url", need = "ledger-http" }"#,
            r#"{ provided = "multiverse/url", app = "ledger/api" }"#,
        ] {
            let binds = need_refusals(&variable("LEDGER_URL", bind, false), &needs);
            for text in [&binds[0].reason, &binds[0].message] {
                assert!(text.contains(shown), "{text}");
                assert!(!text.contains("deploy"), "{text}");
            }
        }
    }
}

/// The shelf's needs: the ledger's `http` port, from
/// `github.com/acme/ledger`, which the workspace has no checkout of.
const LEDGER_NEED: &str =
    "[needs.ledger-http]\nrepo = \"github.com/acme/ledger\"\nfrom = \"http\"\n";

/// Builds the plan of [`MERGED`], whose shelf needs [`LEDGER_NEED`], and
/// whose workspace manifest holds the deployed table `deployed`, and runs
/// the permissions check of `shelf-web`, when the shelf's starmap file
/// holds `spec`.
fn with_deployed(
    spec: &str,
    deployed: &str,
) -> (
    Result<Built, Unrunnable>,
    Result<BTreeMap<AppName, phase::Grant>, Unrunnable>,
) {
    let dir = workspace_with(spec);
    let mut manifest = merged_with_needs(LEDGER_NEED);
    manifest.deployed = Manifest::parse(deployed, Path::new("/work/triage/mxv.toml"))
        .unwrap()
        .deployed;
    let workspace = WorkspaceName::try_from("triage".to_owned()).unwrap();
    let id = WorkspaceId::try_from("ws-1".to_owned()).unwrap();
    let ports = ports();
    let none = BTreeMap::new();
    let caller = CallerEnvironment::default();
    let shelf = dir.path().join("shelf");
    let inputs = |ports| Inputs {
        manifest: &manifest,
        workspace: &workspace,
        id: &id,
        checkout: &shelf,
        roots: roots_of(dir.path()),
        ports,
        workspace_dir: None,
        grace: Duration::from_secs(5),
        caller: &caller,
        own_command: None,
        urls: ProxyUrls::default(),
        read_starmaps: true,
        origins: origins_with("catalogue"),
        native: Default::default(),
    };
    (
        build(&inputs(&ports)),
        permissions(&inputs(&none), &["shelf-web".parse().unwrap()]),
    )
}

/// Returns the shelf's variables when its starmap file holds `spec` and
/// the workspace manifest holds `deployed`.
fn deployed_variables(spec: &str, deployed: &str) -> BTreeMap<String, String> {
    let (built, granted) = with_deployed(spec, deployed);
    assert!(granted.is_ok(), "{:?}", granted.err());
    resolved(&built.unwrap(), "shelf-web")
}

/// Returns the binds that both the plan and the permissions check refuse
/// when the shelf's starmap file holds `spec` and the workspace manifest
/// holds `deployed`.
fn deployed_refusals(spec: &str, deployed: &str) -> Vec<crate::phase_plan::RefusedBind> {
    let (built, granted) = with_deployed(spec, deployed);
    let (Err(built), Err(granted)) = (built, granted) else {
        panic!("the bind was not refused");
    };
    let listed = |failure: &Unrunnable| {
        let UnrunnableKind::ProvidedUnknown(binds) = &failure.kind else {
            panic!("not provided_unknown: {failure:?}");
        };
        binds.iter().cloned().collect::<Vec<_>>()
    };
    assert_eq!(listed(&built), listed(&granted));
    listed(&built)
}

/// A deployed ledger with its repository and URL.
const LEDGER: &str = "[deployed.ledger]\nrepo = \"github.com/acme/ledger\"\nurl = \"https://ledger.staging.acme.example\"\n";

#[test]
fn a_folder_bind_to_a_deployed_provider_receives_its_url_without_the_checkout() {
    let vars = deployed_variables(
        &variable(
            "LEDGER_URL",
            r#"{ provided = "multiverse/url", app = "ledger/api" }"#,
            false,
        ),
        LEDGER,
    );
    assert_eq!(vars["LEDGER_URL"], "https://ledger.staging.acme.example");
}

#[test]
fn a_need_bind_reaches_a_deployed_table_by_origin_key_or_by_folder_when_it_names_no_repository() {
    let spec = variable(
        "LEDGER_URL",
        r#"{ provided = "multiverse/url", need = "ledger-http" }"#,
        false,
    );
    for deployed in [
        LEDGER.to_owned(),
        LEDGER.replace(
            "github.com/acme/ledger",
            "https://github.com/acme/ledger.git",
        ),
        "[deployed.ledger]\nurl = \"https://ledger.staging.acme.example\"\n".to_owned(),
    ] {
        let vars = deployed_variables(&spec, &deployed);
        assert_eq!(
            vars["LEDGER_URL"], "https://ledger.staging.acme.example",
            "{deployed}"
        );
    }
    let binds = deployed_refusals(
        &spec,
        &LEDGER.replace("github.com/acme/ledger", "github.com/other/ledger"),
    );
    assert_eq!(binds.len(), 1);
    assert_eq!(
        repo_of(&binds[0]).as_deref(),
        Some("github.com/acme/ledger")
    );
}

#[test]
fn a_consumers_own_url_wins_over_the_deployed_tables_url() {
    let vars = deployed_variables(
        &variable(
            "LEDGER_URL",
            r#"{ provided = "multiverse/url", app = "ledger/api" }"#,
            false,
        ),
        &format!(
            "{LEDGER}\n[deployed.ledger.consumers.\"shelf/web\"]\nLEDGER_URL = {{ url = \"https://ledger.staging.acme.example/v2\" }}\n"
        ),
    );
    assert_eq!(vars["LEDGER_URL"], "https://ledger.staging.acme.example/v2");
}

#[test]
fn a_port_bind_and_a_required_bind_with_no_url_to_a_deployed_provider_are_refused() {
    let spec = variable(
        "LEDGER_PORT",
        r#"{ provided = "multiverse/port", app = "ledger/api" }"#,
        false,
    ) + &variable(
        "LEDGER_URL",
        r#"{ provided = "multiverse/url", app = "ledger/api" }"#,
        false,
    );
    let binds = deployed_refusals(
        &spec,
        "[deployed.ledger.consumers.\"shelf/other\"]\nLEDGER_URL = { url = \"https://ledger.example\" }\n",
    );
    let reasons: Vec<(&str, &str)> = binds
        .iter()
        .map(|bind| (bind.variable.as_str(), bind.reason.as_str()))
        .collect();
    assert_eq!(reasons.len(), 2, "{reasons:?}");
    assert_eq!(reasons[0].0, "LEDGER_PORT");
    assert!(reasons[0].1.contains("no local port"), "{reasons:?}");
    assert_eq!(reasons[1].0, "LEDGER_URL");
    assert!(
        reasons[1]
            .1
            .contains("gives no URL for LEDGER_URL of \"shelf/web\""),
        "{reasons:?}"
    );
    assert!(binds.iter().all(|bind| checkout_of(bind) == Some("ledger")));
}

#[test]
fn an_optional_bind_to_a_deployed_provider_with_no_url_is_left_unset_with_one_note() {
    for bind in [
        r#"{ provided = "multiverse/url", app = "ledger/api" }"#,
        r#"{ provided = "multiverse/url", need = "ledger-http" }"#,
    ] {
        let spec = variable("LEDGER_URL", bind, true);
        let (built, granted) = with_deployed(
            &spec,
            "[deployed.ledger]\nrepo = \"github.com/acme/ledger\"\n\n[deployed.ledger.consumers.\"shelf/other\"]\nLEDGER_URL = { url = \"https://ledger.example\" }\n",
        );
        assert!(granted.is_ok(), "{bind}: {:?}", granted.err());
        let built = built.unwrap();
        assert!(
            !resolved(&built, "shelf-web").contains_key("LEDGER_URL"),
            "{bind}"
        );
        let notes = &built.notes["shelf-web"];
        assert_eq!(notes.len(), 1, "{bind}: {notes:?}");
        let crate::runs::ProcessNote::ProvidedSkipped {
            variable, message, ..
        } = &notes[0]
        else {
            panic!("not a skip: {notes:?}");
        };
        assert_eq!(variable, "LEDGER_URL");
        assert!(message.contains("[deployed.ledger]"), "{message}");
        assert!(message.contains("no URL"), "{message}");
    }
}

#[test]
fn a_refused_need_bind_names_the_need_and_the_missing_repository_and_no_unit() {
    let binds = need_refusals(
        &variable(
            "LEDGER_URL",
            r#"{ provided = "multiverse/url", need = "ledger-http" }"#,
            false,
        ),
        SHELF_NEEDS,
    );
    let BindTarget::Need(need) = &binds[0].target else {
        panic!("not a need: {binds:?}");
    };
    assert_eq!(need.name, "ledger-http");
    assert!(need.file.ends_with("shelf/mxv.toml"), "{need:?}");
    assert_eq!(need.deployed, None, "{need:?}");
    assert_eq!(
        need.missing_repo,
        Some(MissingRepo {
            origin: crate::RepoOrigin::parse("github.com/acme/ledger").unwrap(),
            in_workspace_manifest: false,
        })
    );
}

#[test]
fn a_refused_unit_bind_names_the_unit_port_and_checkout_and_no_need() {
    let binds = need_refusals(
        &variable(
            "LEDGER_URL",
            r#"{ provided = "multiverse/url", app = "ledger/api" }"#,
            false,
        ),
        SHELF_NEEDS,
    );
    assert_eq!(
        binds[0].target,
        BindTarget::Unit {
            app: "ledger/api".to_owned(),
            port: "listen".to_owned(),
            checkout: Some("ledger".to_owned()),
        }
    );
}

/// Returns the values that phase compares for the app `name` of `built`, by
/// variable name, after it checked that the plan names exactly these.
fn compared(built: &Built, name: &str) -> BTreeMap<String, String> {
    let app = AppName::try_from(name.to_owned()).unwrap();
    let applied = built
        .environment
        .resolve_compared(
            &app,
            &ProcessName::try_from(MAIN.to_owned()).unwrap(),
            Instant::now(),
        )
        .unwrap();
    let values: BTreeMap<String, String> = applied
        .names()
        .into_iter()
        .map(|name| {
            let mut value = Vec::new();
            applied.write_value(&name, &mut value).unwrap();
            (name, String::from_utf8(value).unwrap())
        })
        .collect();
    let process = &built.plan.app(&app).unwrap().processes[0];
    assert!(process.compared.iter().eq(values.keys()), "{process:?}");
    values
}

#[test]
fn a_provided_port_and_url_are_compared_and_one_that_the_file_withholds_is_not() {
    let bind = r#"{ provided = "multiverse/url", process = "catalogue/api" }"#;
    let withheld = variable("CATALOGUE_KEY", bind, false).replace("\"shown\"", "\"withheld\"");
    let port = r#"{ provided = "multiverse/port", process = "catalogue/api" }"#;
    let spec = variable("CATALOGUE_URL", bind, false)
        + &variable("CATALOGUE_PORT", port, false)
        + &withheld;
    let dir = workspace_with(&spec);

    let built = plan_in(dir.path(), &ports(), routed()).unwrap();

    let received = resolved(&built, "shelf-web");
    assert!(received.contains_key("CATALOGUE_KEY"), "{received:?}");
    let compared = compared(&built, "shelf-web");
    assert_eq!(compared["CATALOGUE_PORT"], "41000");
    assert_eq!(compared["CATALOGUE_URL"], received["CATALOGUE_URL"]);
    assert!(compared["CATALOGUE_URL"].starts_with("https://"));
    assert!(!compared.contains_key("CATALOGUE_KEY"), "{compared:?}");
    // The proxy's own variables are not compared.
    assert!(received.contains_key("MXV_DOMAIN"), "{received:?}");
    assert!(!compared.contains_key("MXV_DOMAIN"), "{compared:?}");
}

#[test]
fn the_url_of_a_deployed_provider_is_compared_and_can_hold_no_credential() {
    let spec = variable(
        "LEDGER_URL",
        r#"{ provided = "multiverse/url", app = "ledger/api" }"#,
        false,
    );
    let (built, _) = with_deployed(&spec, LEDGER);

    assert_eq!(
        compared(&built.unwrap(), "shelf-web")["LEDGER_URL"],
        "https://ledger.staging.acme.example"
    );
    let credential = LEDGER.replace("https://", "https://someone:token@");
    assert!(Manifest::parse(&credential, Path::new("/work/triage/mxv.toml")).is_err());
}
