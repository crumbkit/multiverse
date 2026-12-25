use std::path::{Path, PathBuf};

use super::{FedBy, Mode, UnitVariable, UnitVariables, unit_variables};
use crate::Manifest;

/// Writes each of `files`, a path below `dir` and its text, as a person
/// editing a checkout by hand would, and returns the manifest that `dir`
/// holds.
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the files of a checkout that a person would write by hand"
)]
fn checkout(dir: &Path, files: &[(&str, &str)]) -> Manifest {
    for (path, text) in files {
        let path = dir.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    Manifest::read(dir).unwrap().unwrap()
}

/// A server that receives a port, a constant, a value with two port
/// placeholders and a service's templates, and a worker with no file.
const MANIFEST: &str = r#"version = 1
ports = ["http", "admin"]

[service.db]
kind = "postgres"
env = { DATABASE_URL = "{url}", DATABASE_NAME = "{database}", DB_POOL = "4" }

[service.store]
kind = "dynamodb"
tables.inbox = { hash = "pk:S" }
env = { INBOX_TABLE = "{table.inbox}" }

[processes.server]
argv = ["./server"]
ports = { PORT = "http" }
listen = "http"
env = { RUST_LOG = "info", BOTH = "{port.http},{port.admin}" }
needs = ["db"]
starmap = "server/starmap.toml"

[processes.worker]
argv = ["./worker"]
needs = ["store"]

[containers.cache]
image = "valkey/valkey:8.1"
env = { VALKEY_EXTRA_FLAGS = "--save ''" }

[needs.dispatcher-http]
repo = "github.com/acme/dispatcher"
from = "http"
"#;

/// The server's starmap file: a need bind, a bind to its own port, a
/// secret with a 1Password reference, a generated value, an unbound
/// setting and an optional inherited value.
const SPEC: &str = r#"[variables.DISPATCHER_URL]
purpose = "The dispatcher's URL."
type = "string"
unset = "required"
show = "shown"
source = "provided"
bind = { provided = "multiverse/url", need = "dispatcher-http" }

[variables.SELF_PORT]
purpose = "The server's own port."
type = "string"
unset = "optional"
show = "shown"
source = "provided"
bind = { provided = "multiverse/port", process = "server" }

[variables.MAIL_TOKEN]
purpose = "The mail token."
type = "string"
unset = "required"
show = "withheld"
source = "secret"
bind = { one-password = "op://acme/mail/token" }

[variables.SESSION_KEY]
purpose = "The key that signs sessions."
type = "string"
unset = "required"
show = "withheld"
source = "generated"

[variables.REGION_NAME]
purpose = "The region."
type = "string"
unset = "required"
show = "shown"
source = "setting"

[variables.RUST_LOG]
purpose = "The log filter."
type = "string"
unset = "optional"
show = "shown"
source = "setting"
"#;

fn variable(name: &str, secret: bool, required: bool, fed_by: &[FedBy]) -> UnitVariable {
    UnitVariable {
        name: name.to_owned(),
        secret,
        required,
        fed_by: fed_by.to_vec(),
    }
}

fn port(name: &str) -> FedBy {
    FedBy::Port(name.to_owned())
}

fn need(name: &str, output: &str) -> FedBy {
    FedBy::Need {
        need: name.to_owned(),
        output: output.to_owned(),
    }
}

fn read() -> (
    tempfile::TempDir,
    std::collections::BTreeMap<String, UnitVariables>,
) {
    let dir = tempfile::tempdir().unwrap();
    let manifest = checkout(
        dir.path(),
        &[("mxv.toml", MANIFEST), ("server/starmap.toml", SPEC)],
    );
    let units = unit_variables(&manifest, dir.path(), Mode::Local).unwrap();
    (dir, units)
}

#[test]
fn each_variable_of_a_process_says_what_feeds_it_and_none_holds_a_value() {
    let (_dir, units) = read();
    let server = &units["server"];
    assert_eq!(
        server.variables,
        [
            variable("BOTH", false, true, &[port("admin"), port("http")]),
            variable("DATABASE_NAME", false, true, &[need("db", "database")]),
            variable("DATABASE_URL", false, true, &[need("db", "url")]),
            variable("DB_POOL", false, true, &[FedBy::Constant]),
            variable(
                "DISPATCHER_URL",
                false,
                true,
                &[need("dispatcher-http", "url")]
            ),
            variable("MAIL_TOKEN", true, true, &[FedBy::Environment]),
            variable("PORT", false, true, &[port("http")]),
            variable("REGION_NAME", false, true, &[FedBy::Environment]),
            variable("RUST_LOG", false, false, &[FedBy::Constant]),
            variable("SELF_PORT", false, false, &[port("http")]),
            variable("SESSION_KEY", true, true, &[FedBy::Environment]),
        ]
    );
    assert_eq!(server.needs, ["db", "dispatcher-http"]);
    assert_eq!(
        server.bound_needs,
        [("DISPATCHER_URL".to_owned(), "dispatcher-http".to_owned())]
    );
    assert!(units["worker"].bound_needs.is_empty());
}

#[test]
fn a_fed_by_prints_as_its_kind_and_what_it_names() {
    let printed: Vec<String> = [
        port("http"),
        need("db", "table.inbox"),
        FedBy::Constant,
        FedBy::Environment,
    ]
    .iter()
    .map(ToString::to_string)
    .collect();
    assert_eq!(
        printed,
        [
            "port:http",
            "need:db.table.inbox",
            "constant",
            "environment"
        ]
    );
}

#[test]
fn the_starmap_file_is_named_relative_to_the_checkout_with_the_sha256_of_its_bytes() {
    let (_dir, units) = read();
    let starmap = units["server"].starmap.as_ref().unwrap();
    assert_eq!(starmap.path, PathBuf::from("server/starmap.toml"));
    assert_eq!(starmap.digest, crate::canonical::sha256(SPEC.as_bytes()));
}

#[test]
fn a_process_without_a_starmap_file_has_its_services_templates_and_a_container_its_constants() {
    let (_dir, units) = read();
    let worker = &units["worker"];
    assert!(worker.starmap.is_none());
    assert_eq!(
        worker.variables,
        [variable(
            "INBOX_TABLE",
            false,
            true,
            &[need("store", "table.inbox")]
        )]
    );
    assert_eq!(worker.needs, ["store"]);
    let cache = &units["cache"];
    assert_eq!(
        cache.variables,
        [variable(
            "VALKEY_EXTRA_FLAGS",
            false,
            true,
            &[FedBy::Constant]
        )]
    );
    assert!(cache.needs.is_empty() && cache.starmap.is_none());
}

#[test]
fn a_default_starmap_file_in_the_process_s_directory_is_read_and_a_missing_one_is_none() {
    let dir = tempfile::tempdir().unwrap();
    let manifest = checkout(
        dir.path(),
        &[
            (
                "mxv.toml",
                "version = 1\n[processes.web]\nargv = [\"true\"]\ncwd = \"web\"\n[processes.api]\nargv = [\"true\"]\n",
            ),
            ("web/starmap.toml", SPEC),
        ],
    );
    let units = unit_variables(&manifest, dir.path(), Mode::Local).unwrap();
    assert_eq!(
        units["web"].starmap.as_ref().map(|file| file.path.clone()),
        Some(PathBuf::from("web/starmap.toml"))
    );
    assert!(units["api"].starmap.is_none());
}

#[test]
fn a_starmap_file_that_does_not_parse_fails_with_starmap_invalid_and_names_its_unit() {
    let dir = tempfile::tempdir().unwrap();
    let manifest = checkout(
        dir.path(),
        &[
            (
                "mxv.toml",
                "version = 1\n[processes.web]\nargv = [\"true\"]\n",
            ),
            ("starmap.toml", "[variables.X]\nsource = 7\n"),
        ],
    );
    let failure = unit_variables(&manifest, dir.path(), Mode::Local).unwrap_err();
    assert!(
        matches!(&failure.kind, crate::UnrunnableKind::StarmapInvalid { file: Some(file) } if file.ends_with("starmap.toml")),
        "{failure:?}"
    );
    assert_eq!(failure.unit.as_deref(), Some("web"));
}

#[test]
fn a_starmap_file_with_a_spec_key_fails_with_pointer_chain_or_pointer_declares_and_never_reads_its_path()
 {
    // A `spec` path that holds a control character, written as TOML's
    // `\u0007` escape, which starmap's pointer parser refuses as a bad path,
    // so the test fails if mxv's parser ever reads the path of a pointer.
    for (text, code, other) in [
        (
            "spec = \"other\\u0007.toml\"\n",
            "starmap::spec::pointer_chain",
            "starmap::spec::pointer_declares",
        ),
        (
            "spec = \"other\\u0007.toml\"\n\n[variables.X]\npurpose = \"A value.\"\n",
            "starmap::spec::pointer_declares",
            "starmap::spec::pointer_chain",
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let manifest = checkout(
            dir.path(),
            &[
                (
                    "mxv.toml",
                    "version = 1\n[processes.web]\nargv = [\"true\"]\n",
                ),
                ("starmap.toml", text),
            ],
        );
        let failure = unit_variables(&manifest, dir.path(), Mode::Local).unwrap_err();
        assert!(
            matches!(&failure.kind, crate::UnrunnableKind::StarmapInvalid { .. }),
            "{failure:?}"
        );
        assert!(failure.message.contains(code), "{failure:?}");
        assert!(!failure.message.contains(other), "{failure:?}");
        assert!(!failure.message.contains("bad_path"), "{failure:?}");
    }
}

/// Binds that name a unit and one of its ports: the server's own admin
/// port, a unit of another checkout, a unit of the workspace's manifest and
/// a port that the named unit does not have.
const PORT_BINDS: &str = r#"[variables.OWN_ADMIN]
purpose = "The server's admin port."
type = "string"
unset = "optional"
show = "shown"
source = "provided"
bind = { provided = "multiverse/port", process = "server", port = "admin" }

[variables.CATALOGUE_URL]
purpose = "A unit of another checkout."
type = "string"
unset = "optional"
show = "shown"
source = "provided"
bind = { provided = "multiverse/url", app = "catalogue/api", port = "http" }

[variables.GATEWAY_ADMIN]
purpose = "A unit of the workspace's manifest."
type = "string"
unset = "optional"
show = "shown"
source = "provided"
bind = { provided = "multiverse/port", process = "gateway", port = "admin" }

[variables.SIDE_HTTP]
purpose = "A port that side does not have."
type = "string"
unset = "optional"
show = "shown"
source = "provided"
bind = { provided = "multiverse/url", app = "side", port = "http" }
"#;

#[test]
fn a_bind_to_a_port_feeds_it_only_when_this_checkout_s_unit_has_that_port() {
    let dir = tempfile::tempdir().unwrap();
    let manifest_text = MANIFEST.replace(
        "starmap = \"server/starmap.toml\"",
        "starmap = \"server/starmap.toml\"\n\n[processes.side]\nargv = [\"./side\"]\nports = { PORT = \"admin\" }\nlisten = \"admin\"",
    );
    let manifest = checkout(
        dir.path(),
        &[
            ("mxv.toml", manifest_text.as_str()),
            ("server/starmap.toml", PORT_BINDS),
        ],
    );
    let units = unit_variables(&manifest, dir.path(), Mode::Local).unwrap();
    let fed_by = |name: &str| {
        units["server"]
            .variables
            .iter()
            .find(|variable| variable.name == name)
            .map(|variable| variable.fed_by.clone())
    };

    let names = ["OWN_ADMIN", "CATALOGUE_URL", "GATEWAY_ADMIN", "SIDE_HTTP"];
    assert_eq!(
        names.map(|name| (name, fed_by(name))),
        [
            ("OWN_ADMIN", Some(vec![port("admin")])),
            ("CATALOGUE_URL", Some(vec![FedBy::Environment])),
            ("GATEWAY_ADMIN", Some(vec![FedBy::Environment])),
            ("SIDE_HTTP", Some(vec![FedBy::Environment])),
        ]
    );
}

/// A secret that is optional locally and required in production, and a
/// setting with one unset rule for both modes.
const MODE_SPEC: &str = r#"[variables.MAIL_TOKEN]
purpose = "The mail token."
type = "string"
unset = { local = "optional", production = "required" }
show = "withheld"
source = "secret"

[variables.REGION_NAME]
purpose = "The region."
type = "string"
unset = "optional"
show = "shown"
source = "setting"
"#;

#[test]
fn required_follows_the_unset_rule_of_the_chosen_mode_and_a_manifest_only_variable_is_always_required()
 {
    let dir = tempfile::tempdir().unwrap();
    let manifest = checkout(
        dir.path(),
        &[("mxv.toml", MANIFEST), ("server/starmap.toml", MODE_SPEC)],
    );
    let required = |mode: Mode| -> Vec<(String, bool)> {
        unit_variables(&manifest, dir.path(), mode).unwrap()["server"]
            .variables
            .iter()
            .filter(|variable| {
                ["MAIL_TOKEN", "REGION_NAME", "PORT"].contains(&variable.name.as_str())
            })
            .map(|variable| (variable.name.clone(), variable.required))
            .collect()
    };
    let pairs = |mail: bool| {
        vec![
            ("MAIL_TOKEN".to_owned(), mail),
            ("PORT".to_owned(), true),
            ("REGION_NAME".to_owned(), false),
        ]
    };
    assert_eq!(required(Mode::Production), pairs(true));
    assert_eq!(required(Mode::Local), pairs(false));
}
