use std::path::PathBuf;

use crate::needs::{Need, Parsed, Provide, Provider, RefusalCode, parse};

/// The units that the files of these tests declare.
fn units(unit: &str) -> bool {
    matches!(unit, "runner" | "api" | "db" | "worker")
}

fn parsed(text: &str) -> Parsed {
    parse(text, &units)
}

/// Returns the code and line of each refusal of `text`.
fn refused(text: &str) -> Vec<(RefusalCode, Option<usize>)> {
    parsed(text)
        .refusals
        .iter()
        .map(|refusal| (refusal.code, refusal.line))
        .collect()
}

/// Returns the name, origin and `from` of each need of `text`.
fn needs_of(text: &str) -> Vec<(String, String, String)> {
    parsed(text)
        .declared
        .needs
        .iter()
        .map(|need: &Need| {
            let provider = match &need.provider {
                Provider::Repo(origin) => origin.to_string(),
                Provider::Contract(contract) => format!("contract {contract}"),
            };
            (need.name.clone(), provider, need.from.clone())
        })
        .collect()
}

/// The harness's `mxv.toml` of case A, with its needs naming only their
/// providers.
const HARNESS: &str = r#"version = 1
ports = ["http"]
routes = ["http"]

[processes.runner]
argv = ["./target/debug/harness", "serve"]
build = ["cargo", "build", "--bin", "harness"]
ports = { HARNESS_PORT = "http" }
listen = "http"

[needs.dispatcher-http]
repo = "github.com/acme/dispatcher"
from = "http"

[needs.agent-http]
repo = "github.com/acme/agent"
from = "http"
"#;

/// The dispatcher's `mxv.toml` of case A, with its needs naming only their
/// providers.
const DISPATCHER: &str = r#"version = 1
ports = ["http", "db"]

[containers.db]
image = "postgres:17.2"
ports = { 5432 = "db" }

[processes.api]
argv = ["./target/debug/dispatcher"]
ports = { DISPATCHER_PORT = "http" }
listen = "http"
depends_on = ["db"]

[needs.agent-http]
repo = "github.com/acme/agent"
from = "http"

[needs.auth-api]
repo = "github.com/acme/auth"
from = "api"

[needs.harness-events]
repo = "github.com/acme/harness"
from = "http"
"#;

#[test]
fn the_harness_file_of_case_a_parses_into_its_two_needs_with_their_origins_and_from() {
    assert_eq!(refused(HARNESS), []);
    let mut needs = needs_of(HARNESS);
    needs.sort();
    assert_eq!(
        needs,
        [
            (
                "agent-http".to_owned(),
                "github.com/acme/agent".to_owned(),
                "http".to_owned()
            ),
            (
                "dispatcher-http".to_owned(),
                "github.com/acme/dispatcher".to_owned(),
                "http".to_owned()
            ),
        ]
    );
}

#[test]
fn the_dispatcher_file_of_case_a_parses_into_its_three_needs_with_their_origins_and_from() {
    assert_eq!(refused(DISPATCHER), []);
    let mut needs = needs_of(DISPATCHER);
    needs.sort();
    assert_eq!(
        needs,
        [
            (
                "agent-http".to_owned(),
                "github.com/acme/agent".to_owned(),
                "http".to_owned()
            ),
            (
                "auth-api".to_owned(),
                "github.com/acme/auth".to_owned(),
                "api".to_owned()
            ),
            (
                "harness-events".to_owned(),
                "github.com/acme/harness".to_owned(),
                "http".to_owned()
            ),
        ]
    );
}

#[test]
fn a_need_records_the_line_of_its_table() {
    let parsed = parsed(HARNESS);
    let need = parsed
        .declared
        .needs
        .iter()
        .find(|need| need.name == "dispatcher-http")
        .unwrap();
    assert_eq!(need.line, 11);
}

#[test]
fn a_need_names_a_contract_in_place_of_a_repository() {
    let text = "[needs.auth-api]\ncontract = \"acme.auth.v1\"\nfrom = \"api\"\n";
    assert_eq!(refused(text), []);
    assert_eq!(
        needs_of(text),
        [(
            "auth-api".to_owned(),
            "contract acme.auth.v1".to_owned(),
            "api".to_owned()
        )]
    );
}

#[test]
fn a_need_with_as_is_refused_as_moved_with_its_line() {
    let text = "ports = []\n\n[needs.agent-http]\nrepo = \"github.com/acme/agent\"\nfrom = \"http\"\nas = \"AGENT_URL\"\n";
    assert_eq!(refused(text), [(RefusalCode::Moved, Some(3))]);
    assert!(needs_of(text).is_empty());
}

#[test]
fn a_need_with_optional_is_refused_as_moved_with_its_line() {
    let text = "[needs.billing-api]\nrepo = \"github.com/acme/billing\"\nfrom = \"api\"\noptional = true\n";
    assert_eq!(refused(text), [(RefusalCode::Moved, Some(1))]);
}

#[test]
fn the_moved_refusal_says_that_the_starmap_entry_names_the_variable_and_its_unset() {
    let text = "[needs.agent-http]\nrepo = \"github.com/acme/agent\"\nfrom = \"http\"\nas = \"AGENT_URL\"\noptional = true\n";
    let parsed = parsed(text);
    let [refusal] = parsed.refusals.as_slice() else {
        panic!("{:?}", parsed.refusals);
    };
    assert_eq!(refusal.code.as_str(), "mxv::needs::moved");
    assert!(refusal.message.contains("starmap"), "{}", refusal.message);
    assert!(refusal.message.contains("unset"), "{}", refusal.message);
    assert!(
        !refusal.message.contains("AGENT_URL"),
        "{}",
        refusal.message
    );
}

#[test]
fn a_need_whose_repo_holds_a_query_or_a_fragment_is_refused_without_quoting_it() {
    for repo in [
        "https://h.example/acme/auth.git?access_token=SENTINEL41",
        "https://h.example/acme/auth.git#frag-SENTINEL42",
        "https://h.example/acme/auth.git?access_token=SENTINEL41#frag-SENTINEL42",
        "github.com/acme/auth?access_token=SENTINEL41",
    ] {
        let text = format!("ports = []\n[needs.auth-api]\nrepo = \"{repo}\"\nfrom = \"api\"\n");
        let parsed = parsed(&text);
        let [refusal] = parsed.refusals.as_slice() else {
            panic!("{repo}: {:?}", parsed.refusals);
        };
        assert_eq!(refusal.code, RefusalCode::Invalid, "{repo}");
        assert_eq!(refusal.line, Some(2), "{repo}");
        assert!(
            refusal.message.contains("repo of the need `auth-api`"),
            "{}",
            refusal.message
        );
        assert!(
            refusal.message.contains("query or a fragment"),
            "{}",
            refusal.message
        );
        for leaked in [
            "SENTINEL41",
            "SENTINEL42",
            "access_token",
            "frag-",
            "h.example",
        ] {
            assert!(
                !refusal.message.contains(leaked),
                "{leaked} in {}",
                refusal.message
            );
        }
        assert!(parsed.declared.needs.is_empty(), "{repo}");
    }
}

#[test]
fn a_need_whose_repo_names_a_host_that_mxv_does_not_take_says_how_to_write_the_host() {
    for repo in [
        "https://gitea.b\u{fc}cher.example/acme/auth",
        "ssh://git@[fe80::1%25en0]/acme/auth",
        "git@b\u{fc}cher.example:acme/auth",
    ] {
        let text = format!("ports = []\n[needs.auth-api]\nrepo = \"{repo}\"\nfrom = \"api\"\n");
        let parsed = parsed(&text);
        let [refusal] = parsed.refusals.as_slice() else {
            panic!("{repo}: {:?}", parsed.refusals);
        };
        assert_eq!(refusal.code, RefusalCode::Invalid, "{repo}");
        assert_eq!(
            refusal.message,
            "the key repo of the need `auth-api` names a host that mxv does not take; write the host in its ASCII form, such as xn--bcher-kva.example, or use a host name in place of an IPv6 address with a zone",
            "{repo}"
        );
    }
}

#[test]
fn a_need_with_both_a_repository_and_a_contract_is_refused_with_its_line() {
    let text = "ports = []\n[needs.auth-api]\nrepo = \"github.com/acme/auth\"\ncontract = \"acme.auth.v1\"\nfrom = \"api\"\n";
    assert_eq!(refused(text), [(RefusalCode::Invalid, Some(2))]);
}

#[test]
fn a_need_with_neither_a_repository_nor_a_contract_is_refused_with_its_line() {
    let text = "\n\n[needs.auth-api]\nfrom = \"api\"\n";
    assert_eq!(refused(text), [(RefusalCode::ServiceKeys, Some(3))]);
}

#[test]
fn a_need_with_from_and_a_misspelt_repo_key_is_refused_as_invalid_naming_the_key() {
    let parsed = parsed(
        "[needs.dispatcher-http]\nrepoo = \"github.com/acme/dispatcher\"\nfrom = \"http\"\n",
    );
    let [refusal] = parsed.refusals.as_slice() else {
        panic!("{:?}", parsed.refusals);
    };
    assert_eq!(refusal.code, RefusalCode::Invalid);
    assert_eq!(refusal.line, Some(1));
    assert!(
        refusal
            .message
            .contains("the need `dispatcher-http` holds the key repoo"),
        "{}",
        refusal.message
    );
    assert!(
        !refusal.message.contains("github.com/acme/dispatcher"),
        "{}",
        refusal.message
    );
}

#[test]
fn a_need_for_a_shared_service_warns_that_a_process_lists_the_service_in_its_needs_key() {
    let parsed = parsed("[needs.db]\nkind = \"postgres\"\n");
    let [refusal] = parsed.refusals.as_slice() else {
        panic!("{:?}", parsed.refusals);
    };
    assert_eq!(refusal.code.as_str(), "mxv::needs::service_keys");
    assert_eq!(refusal.line, Some(1));
    assert!(
        refusal.message.contains("names a provider"),
        "{}",
        refusal.message
    );
    assert!(
        refusal.message.contains("`needs` key"),
        "{}",
        refusal.message
    );
}

#[test]
fn a_need_whose_repository_is_not_an_origin_is_refused_without_quoting_it() {
    let parsed = parsed("[needs.auth-api]\nrepo = \"not an origin\"\nfrom = \"api\"\n");
    let [refusal] = parsed.refusals.as_slice() else {
        panic!("{:?}", parsed.refusals);
    };
    assert_eq!(refusal.code, RefusalCode::Invalid);
    assert!(
        !refusal.message.contains("not an origin"),
        "{}",
        refusal.message
    );
}

#[test]
fn a_need_without_from_or_with_an_unknown_key_is_refused() {
    assert_eq!(
        refused("[needs.auth-api]\nrepo = \"github.com/acme/auth\"\n"),
        [(RefusalCode::Invalid, Some(1))]
    );
    assert_eq!(
        refused("[needs.auth-api]\nrepo = \"github.com/acme/auth\"\nfrom = \"api\"\nport = 1\n"),
        [(RefusalCode::Invalid, Some(1))]
    );
}

#[test]
fn a_refused_need_leaves_the_other_needs_of_the_file() {
    let text = "[needs.a]\nrepo = \"github.com/acme/auth\"\nfrom = \"api\"\nas = \"X\"\n\n[needs.b]\nrepo = \"github.com/acme/agent\"\nfrom = \"http\"\n";
    assert_eq!(refused(text), [(RefusalCode::Moved, Some(1))]);
    assert_eq!(
        needs_of(text),
        [(
            "b".to_owned(),
            "github.com/acme/agent".to_owned(),
            "http".to_owned()
        )]
    );
}

#[test]
fn the_old_spellings_wants_and_offers_are_refused_as_renamed() {
    let text = "ports = []\n[wants.db]\nfrom = \"x\"\n\n[offers.socket]\nunit = \"api\"\n";
    assert_eq!(
        refused(text),
        [
            (RefusalCode::Renamed, Some(2)),
            (RefusalCode::Renamed, Some(5))
        ]
    );
    let messages: Vec<String> = parsed(text)
        .refusals
        .into_iter()
        .map(|refusal| refusal.message)
        .collect();
    assert!(messages[0].contains("[needs.<name>]"), "{messages:?}");
    assert!(messages[1].contains("[provides.<name>]"), "{messages:?}");
}

#[test]
fn a_socket_provide_parses_with_its_unit_and_path() {
    let text = "[provides.deadband-socket]\nkind = \"socket\"\nunit = \"worker\"\npath = \"run/deadband.sock\"\n";
    let parsed = parsed(text);
    assert_eq!(parsed.refusals, []);
    assert_eq!(
        parsed.declared.provides,
        [Provide {
            name: "deadband-socket".to_owned(),
            unit: "worker".to_owned(),
            path: PathBuf::from("run/deadband.sock"),
            line: 1,
        }]
    );
}

#[test]
fn a_socket_provide_that_names_an_undeclared_unit_is_refused_with_its_line() {
    let text = "ports = []\n\n[provides.deadband-socket]\nkind = \"socket\"\nunit = \"daemon\"\npath = \"run/deadband.sock\"\n";
    let parsed = parsed(text);
    assert_eq!(parsed.declared.provides, []);
    let [refusal] = parsed.refusals.as_slice() else {
        panic!("{:?}", parsed.refusals);
    };
    assert_eq!(refusal.code, RefusalCode::ProvideInvalid);
    assert_eq!(refusal.line, Some(3));
    assert!(
        refusal.message.contains("does not declare"),
        "{}",
        refusal.message
    );
}

#[test]
fn a_provide_of_another_kind_or_with_a_path_outside_the_checkout_is_refused() {
    for text in [
        "[provides.s]\nkind = \"port\"\nunit = \"api\"\npath = \"a.sock\"\n",
        "[provides.s]\nkind = \"socket\"\nunit = \"api\"\npath = \"../a.sock\"\n",
        "[provides.s]\nkind = \"socket\"\nunit = \"api\"\npath = \"/tmp/a.sock\"\n",
        "[provides.s]\nkind = \"socket\"\nunit = \"api\"\n",
        "[provides.s]\nkind = \"socket\"\nunit = \"api\"\npath = \"a.sock\"\nmode = 1\n",
    ] {
        assert_eq!(
            refused(text),
            [(RefusalCode::ProvideInvalid, Some(1))],
            "{text}"
        );
    }
}

#[test]
fn a_file_without_needs_or_provides_declares_none() {
    let parsed = parsed("ports = [\"http\"]\n[processes.api]\nargv = [\"true\"]\n");
    assert_eq!(parsed.refusals, []);
    assert!(parsed.declared.needs.is_empty());
    assert!(parsed.declared.provides.is_empty());
}

#[test]
fn a_top_level_provides_that_is_not_a_table_is_refused_as_a_provide_and_names_its_table() {
    let parsed = parsed("provides = \"x\"\n");
    let [refusal] = parsed.refusals.as_slice() else {
        panic!("{:?}", parsed.refusals);
    };
    assert_eq!(refusal.code, RefusalCode::ProvideInvalid);
    assert_eq!(refusal.line, Some(1));
    assert!(
        refusal.message.contains("[provides.<name>]"),
        "{}",
        refusal.message
    );
}

#[test]
fn a_top_level_needs_that_is_not_a_table_is_refused_as_a_need_and_names_its_table() {
    let parsed = parsed("needs = 1\n");
    let [refusal] = parsed.refusals.as_slice() else {
        panic!("{:?}", parsed.refusals);
    };
    assert_eq!(refusal.code, RefusalCode::Invalid);
    assert!(
        refusal.message.contains("[needs.<name>]"),
        "{}",
        refusal.message
    );
}

/// Writes `files`, each a path below `dir` and its text, as a person
/// editing a checkout by hand would.
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the files of a checkout that a person would write by hand"
)]
fn write_files(dir: &std::path::Path, files: &[(&str, &str)]) {
    for (path, text) in files {
        let path = dir.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
}

/// Returns the manifest of the checkout at `dir`, which holds `files`.
fn checkout(dir: &std::path::Path, files: &[(&str, &str)]) -> crate::Manifest {
    write_files(dir, files);
    crate::Manifest::read(dir).unwrap().unwrap()
}

/// A harness manifest whose process `runner` reads its default starmap
/// file and whose process `jobs` names its own.
const BINDING_HARNESS: &str = r#"version = 1
ports = ["http"]

[processes.runner]
argv = ["true"]
ports = { HARNESS_PORT = "http" }
listen = "http"

[processes.jobs]
argv = ["true"]
starmap = "jobs/starmap.toml"

[needs.dispatcher-http]
repo = "github.com/acme/dispatcher"
from = "http"
"#;

/// A starmap file whose provided variables bind the need
/// `dispatcher-http`, one required and one optional, beside a variable
/// that binds a unit, a secret and a variable of another provider.
const BINDING_SPEC: &str = r#"[variables.DISPATCHER_URL]
purpose = "The dispatcher's URL."
type = "string"
unset = "required"
show = "shown"
source = "provided"
bind = { provided = "multiverse/url", need = "dispatcher-http" }

[variables.DISPATCHER_PORT]
purpose = "The dispatcher's port."
type = "string"
unset = "optional"
show = "shown"
source = "provided"
bind = { provided = "multiverse/port", need = "dispatcher-http" }

[variables.HARNESS_PORT]
purpose = "The harness's own port."
type = "string"
unset = "required"
show = "shown"
source = "provided"
bind = { provided = "multiverse/port", process = "runner" }

[variables.API_TOKEN]
purpose = "The token the harness sends."
type = "string"
unset = "required"
show = "withheld"
source = "secret"
"#;

#[test]
fn the_variables_whose_bind_names_a_need_come_with_their_unit_file_and_whether_local_mode_requires_them()
 {
    let dir = tempfile::tempdir().unwrap();
    let manifest = checkout(
        dir.path(),
        &[
            ("mxv.toml", BINDING_HARNESS),
            ("starmap.toml", BINDING_SPEC),
            ("jobs/starmap.toml", BINDING_SPEC),
        ],
    );
    let found = crate::needs::need_variables(&manifest, dir.path()).unwrap();
    let rows: Vec<(String, String, String, PathBuf, bool)> = found
        .iter()
        .map(|bound| {
            (
                bound.need.clone(),
                bound.variable.clone(),
                bound.unit.clone(),
                bound.file.clone(),
                bound.required,
            )
        })
        .collect();
    assert_eq!(
        rows,
        [
            (
                "dispatcher-http".to_owned(),
                "DISPATCHER_PORT".to_owned(),
                "jobs".to_owned(),
                PathBuf::from("jobs/starmap.toml"),
                false
            ),
            (
                "dispatcher-http".to_owned(),
                "DISPATCHER_URL".to_owned(),
                "jobs".to_owned(),
                PathBuf::from("jobs/starmap.toml"),
                true
            ),
            (
                "dispatcher-http".to_owned(),
                "DISPATCHER_PORT".to_owned(),
                "runner".to_owned(),
                PathBuf::from("starmap.toml"),
                false
            ),
            (
                "dispatcher-http".to_owned(),
                "DISPATCHER_URL".to_owned(),
                "runner".to_owned(),
                PathBuf::from("starmap.toml"),
                true
            ),
        ]
    );
}

#[test]
fn a_process_without_a_starmap_file_binds_no_need() {
    let dir = tempfile::tempdir().unwrap();
    let manifest = checkout(
        dir.path(),
        &[("mxv.toml", "[processes.web]\nargv = [\"true\"]\n")],
    );
    assert!(
        crate::needs::need_variables(&manifest, dir.path())
            .unwrap()
            .is_empty()
    );
}

#[test]
fn a_starmap_file_that_does_not_parse_fails_with_starmap_invalid_and_names_its_unit() {
    let dir = tempfile::tempdir().unwrap();
    let manifest = checkout(
        dir.path(),
        &[
            ("mxv.toml", "[processes.web]\nargv = [\"true\"]\n"),
            ("starmap.toml", "[variables.X]\nsource = 7\n"),
        ],
    );
    let failure = crate::needs::need_variables(&manifest, dir.path()).unwrap_err();
    assert!(
        matches!(&failure.kind, crate::UnrunnableKind::StarmapInvalid { file: Some(file) } if file.ends_with("starmap.toml")),
        "{failure:?}"
    );
    assert_eq!(failure.unit.as_deref(), Some("web"));
}

/// A starmap file whose secret's 1Password reference names a vault and an
/// item but no field, so the file does not parse at line 7.
const MALFORMED_SECRET_SPEC: &str = r#"[variables.CLIENT_SECRET]
purpose = "The client secret that the web process signs in with."
type = "string"
unset = "required"
show = "withheld"
source = "secret"
bind = { one-password = "op://acme-staging/harness-client" }
"#;

#[test]
fn a_starmap_file_with_a_malformed_secret_reference_is_named_by_line_and_code_alone() {
    let dir = tempfile::tempdir().unwrap();
    let manifest = checkout(
        dir.path(),
        &[
            ("mxv.toml", "[processes.web]\nargv = [\"true\"]\n"),
            ("starmap.toml", MALFORMED_SECRET_SPEC),
        ],
    );
    let failure = crate::needs::need_variables(&manifest, dir.path()).unwrap_err();
    assert!(
        failure
            .message
            .contains("does not parse: line 7 (starmap::spec::bad_value)"),
        "{}",
        failure.message
    );
    for leaked in ["op://", "acme-staging/harness-client", "CLIENT_SECRET"] {
        assert!(
            !failure.message.contains(leaked),
            "{leaked} in {}",
            failure.message
        );
    }
}

#[test]
fn the_default_starmap_file_of_a_process_in_the_checkout_s_top_is_named_without_a_dot() {
    let dir = tempfile::tempdir().unwrap();
    let manifest = checkout(
        dir.path(),
        &[
            (
                "mxv.toml",
                "[processes.web]\nargv = [\"true\"]\ncwd = \".\"\n",
            ),
            ("starmap.toml", "[variables.X]\nsource = 7\n"),
        ],
    );
    let failure = crate::needs::need_variables(&manifest, dir.path()).unwrap_err();
    let file = std::path::Path::new("starmap.toml");
    assert!(
        matches!(&failure.kind, crate::UnrunnableKind::StarmapInvalid { file: Some(named) } if named == file),
        "{failure:?}"
    );
    assert!(
        failure
            .message
            .contains(&format!("the starmap file `{}` of `web`", file.display())),
        "{}",
        failure.message
    );
}

/// Returns every refusal message of `text`, joined, for a check that none
/// of them quotes a sentinel.
fn messages(text: &str) -> String {
    parsed(text)
        .refusals
        .iter()
        .map(|refusal| refusal.message.clone())
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn a_provide_whose_path_holds_a_url_or_a_secret_reference_is_refused_without_quoting_it() {
    for path in [
        "https://deploy:FAKEPASS43@api.example.com/v1?access_token=FAKESECRET43",
        "op://Vault/Item/FAKESECRET44",
        "run/FAKESECRET45@host",
        "run/a b FAKESECRET46.sock",
    ] {
        let text = format!(
            "[provides.api-socket]\nkind = \"socket\"\nunit = \"api\"\npath = \"{path}\"\n"
        );
        assert_eq!(
            refused(&text),
            [(RefusalCode::ProvideInvalid, Some(1))],
            "{text}"
        );
        assert!(parsed(&text).declared.provides.is_empty(), "{text}");
        let said = messages(&text);
        assert!(!said.contains("FAKE"), "{said}");
        assert!(!said.contains("://"), "{said}");
    }
}

#[test]
fn a_provide_whose_path_is_a_plain_relative_path_is_accepted() {
    let text = "[provides.api-socket]\nkind = \"socket\"\nunit = \"api\"\npath = \"./run/api_v2-x.sock\"\n";
    assert_eq!(refused(text), []);
    assert_eq!(parsed(text).declared.provides.len(), 1);
}

#[test]
fn a_need_or_provide_whose_name_is_not_a_name_is_refused_on_its_line_without_quoting_it() {
    for text in [
        "[needs.\"op://Vault/Item/FAKESECRET1\"]\nfrom = \"http\"\n",
        "[needs.\"op://Vault/Item/FAKESECRET1\"]\nkind = \"postgres\"\n",
        "[needs.\"op://Vault/Item/FAKESECRET1\"]\nrepo = \"github.com/acme/a\"\nas = \"X\"\n",
        "[needs.\"ghp_FAKESECRET2\"]\nrepo = \"github.com/acme/a\"\ncontract = \"c\"\nfrom = \"http\"\n",
        "[provides.\"https://u:FAKESECRET3@h.example/x\"]\nkind = \"pipe\"\n",
        "[provides.\"op://Vault/FAKESECRET4\"]\nkind = \"socket\"\nunit = \"nope\"\npath = \"a.sock\"\n",
    ] {
        let refusals = refused(text);
        assert_eq!(refusals.len(), 1, "{text}");
        assert_eq!(refusals[0].1, Some(1), "{text}");
        let said = messages(text);
        assert!(!said.contains("FAKESECRET"), "{said}");
        assert!(!said.contains("://"), "{said}");
    }
}

#[test]
fn an_entry_of_needs_that_is_not_a_table_and_not_a_name_is_refused_without_quoting_it() {
    let text = "[needs]\n\"op://Vault/FAKESECRET18\" = \"x\"\n";
    assert_eq!(refused(text), [(RefusalCode::Invalid, Some(2))]);
    let said = messages(text);
    assert!(!said.contains("FAKESECRET"), "{said}");
}

#[test]
fn an_entry_of_needs_that_is_not_a_table_but_is_a_name_is_named() {
    let text = "[needs]\ndb = \"x\"\n";
    assert!(messages(text).contains("`db`"), "{}", messages(text));
}

#[test]
fn an_unknown_key_that_is_not_a_name_is_refused_by_its_line_without_quoting_it() {
    let long = format!(
        "[needs.auth]\nrepo = \"github.com/acme/auth\"\nfrom = \"http\"\n{} = 1\n",
        "x".repeat(24_000)
    );
    for (text, line) in [
        (
            "[needs.auth]\nrepo = \"github.com/acme/auth\"\nfrom = \"http\"\n\"op://Vault/Item/FAKESECRET3b\" = 1\n",
            4,
        ),
        (
            "[needs.auth]\nfrom = \"http\"\n\"ghp_FAKESECRET2\" = \"x\"\n",
            3,
        ),
        (
            "[provides.api-socket]\nkind = \"socket\"\nunit = \"api\"\npath = \"a.sock\"\n\"sign_in FAKESECRET5k\" = 1\n",
            5,
        ),
        (long.as_str(), 4),
    ] {
        let refusals = refused(text);
        assert_eq!(refusals.len(), 1, "{text}");
        let said = messages(text);
        assert!(!said.contains("FAKESECRET"), "{said}");
        assert!(!said.contains("://"), "{said}");
        assert!(!said.contains("xxxx"), "{said}");
        assert!(said.contains(&format!("line {line}")), "{said}");
    }
}
