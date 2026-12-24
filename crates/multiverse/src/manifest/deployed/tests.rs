use std::path::Path;

use crate::manifest::deployed::{ConsumerValue, Deployed, check_folders};
use crate::manifest::{Manifest, ManifestError, ManifestProblem};
use crate::mirror::RepoOrigin;
use crate::needs::Holder;

fn parse(text: &str) -> Result<Manifest, ManifestError> {
    let result = Manifest::parse(text, Path::new("/work/triage/mxv.toml"));
    crate::manifest::raw::tests::agrees(text, &result);
    result
}

/// Returns the message and line of the manifest error of `text`.
fn refused(text: &str) -> (Option<usize>, String) {
    let error = parse(text).unwrap_err();
    let message = if let ManifestProblem::Invalid { message } = &error.problem {
        message.clone()
    } else if let ManifestProblem::UnknownKey { key } = &error.problem {
        format!("unknown key {}", key.as_deref().unwrap_or_default())
    } else {
        panic!("not invalid: {:?}", error.problem)
    };
    (error.line, message)
}

/// The deployed table of the example company's case C: the shared staging
/// auth service, with one URL for every consumer, a client secret for the
/// dispatcher and a URL and client secret of its own for the agent.
const CASE_C: &str = r#"
[deployed.auth]
repo = "github.com/acme/auth"
url = "https://auth.staging.acme.example"

[deployed.auth.consumers."dispatcher/api"]
AUTH_CLIENT_SECRET = { secret = "op://acme-staging/auth-client-dispatcher/credential" }

[deployed.auth.consumers."agent/worker"]
AUTH_API_URL = { url = "https://auth.staging.acme.example/v2" }
AUTH_CLIENT_SECRET = { secret = "op://acme-staging/auth-client-agent/credential" }
"#;

/// Returns `text` parsed as a starmap variable name.
fn name(text: &str) -> starmap::Name {
    text.parse().unwrap()
}

fn auth() -> Deployed {
    parse(CASE_C).unwrap().deployed.remove("auth").unwrap()
}

#[test]
fn a_deployed_table_parses_its_repository_url_and_consumer_entries() {
    let auth = auth();
    assert_eq!(auth.folder, "auth");
    assert_eq!(
        auth.repo.as_ref().map(ToString::to_string).as_deref(),
        Some("github.com/acme/auth")
    );
    assert_eq!(
        auth.url.as_ref().map(|url| url.as_str()),
        Some("https://auth.staging.acme.example")
    );
    assert_eq!(auth.file, Path::new("/work/triage/mxv.toml"));
    assert_eq!(auth.line, 2);
    assert_eq!(
        auth.consumers["agent/worker"][&name("AUTH_API_URL")],
        ConsumerValue::Url("https://auth.staging.acme.example/v2".parse().unwrap())
    );
    assert_eq!(
        auth.consumers["dispatcher/api"][&name("AUTH_CLIENT_SECRET")],
        ConsumerValue::Secret(
            "op://acme-staging/auth-client-dispatcher/credential"
                .parse()
                .unwrap()
        )
    );
}

#[test]
fn a_consumer_entry_keeps_its_variable_as_a_starmap_name_and_its_secret_as_a_1password_reference() {
    let auth = auth();
    let variable = name("AUTH_CLIENT_SECRET");
    let ConsumerValue::Secret(reference) = &auth.consumers["agent/worker"][&variable] else {
        panic!("not a secret: {:?}", auth.consumers["agent/worker"]);
    };
    let reference: &starmap::OnePasswordRef = reference;
    assert_eq!(
        reference.as_str(),
        "op://acme-staging/auth-client-agent/credential"
    );
}

#[test]
fn a_consumer_entry_whose_variable_is_not_a_starmap_name_is_refused() {
    let (_, message) = refused(
        "[deployed.auth.consumers.\"agent/worker\"]\n\"1KEY\" = { secret = \"op://a/b/c\" }\n",
    );
    assert!(message.contains("is not a variable name"), "{message}");
    assert!(
        parse("[deployed.auth.consumers.\"agent/worker\"]\nKEY1 = { secret = \"op://a/b/c\" }\n")
            .is_ok()
    );
}

#[test]
fn a_consumers_own_url_wins_over_the_tables_url() {
    let auth = auth();
    let url = |consumers: &[&str], variable: &str| {
        let consumers: Vec<String> = consumers.iter().map(|key| (*key).to_owned()).collect();
        auth.url_for(&consumers, &name(variable))
            .map(|url| url.as_str().to_owned())
    };
    assert_eq!(
        url(&["agent/worker"], "AUTH_API_URL").as_deref(),
        Some("https://auth.staging.acme.example/v2")
    );
    assert_eq!(
        url(&["dispatcher/api"], "AUTH_API_URL").as_deref(),
        Some("https://auth.staging.acme.example")
    );
}

#[test]
fn a_table_without_a_url_gives_only_its_consumers_urls() {
    let manifest = parse(
        "[deployed.auth.consumers.\"agent/worker\"]\nAUTH_API_URL = { url = \"https://auth.staging.acme.example\" }\n",
    )
    .unwrap();
    let auth = &manifest.deployed["auth"];
    assert!(
        auth.url_for(&["dispatcher/api".to_owned()], &name("AUTH_API_URL"))
            .is_none()
    );
    assert!(
        auth.url_for(&["agent/worker".to_owned()], &name("AUTH_API_URL"))
            .is_some()
    );
}

#[test]
fn a_table_matches_a_needs_repository_by_origin_key_or_by_folder_when_it_names_no_repository() {
    let origin = |text: &str| RepoOrigin::parse(text).unwrap();
    let auth = auth();
    assert!(auth.matches(&origin("github.com/acme/auth")));
    assert!(auth.matches(&origin("https://github.com/acme/auth.git")));
    assert!(!auth.matches(&origin("github.com/other/auth")));
    let bare = parse("[deployed.auth]\nurl = \"https://auth.staging.acme.example\"\n")
        .unwrap()
        .deployed
        .remove("auth")
        .unwrap();
    assert!(bare.matches(&origin("github.com/other/auth")));
    assert!(!bare.matches(&origin("github.com/acme/ledger")));
}

#[test]
fn a_url_with_a_user_name_password_query_or_other_scheme_is_refused() {
    for url in [
        "https://dana@auth.staging.acme.example",
        "https://dana:hunter2@auth.staging.acme.example",
        "https://auth.staging.acme.example/?token=abc",
        "https://auth.staging.acme.example/#access_token=abc",
        "ftp://auth.staging.acme.example",
        "auth.staging.acme.example",
        "https://",
    ] {
        let (line, message) = refused(&format!("\n[deployed.auth]\nurl = \"{url}\"\n"));
        assert_eq!(line, Some(3), "{url}");
        assert!(message.contains("[deployed.auth]"), "{message}");
        assert!(!message.contains("hunter2"), "{message}");
    }
    let (line, message) = refused(
        "[deployed.auth.consumers.\"agent/worker\"]\nAUTH_API_URL = { url = \"https://a:b@auth.example\" }\n",
    );
    assert_eq!(line, Some(2));
    assert!(message.contains("AUTH_API_URL"), "{message}");
}

#[test]
fn a_repo_with_a_query_or_a_fragment_is_refused_without_quoting_it() {
    for repo in [
        "https://h.example/acme/auth.git?token=SENTINEL28",
        "https://h.example/acme/auth.git#SENTINEL28",
        "github.com/acme/auth?token=SENTINEL28",
    ] {
        let (line, message) = refused(&format!("\n[deployed.auth]\nrepo = \"{repo}\"\n"));
        assert_eq!(line, Some(3), "{repo}");
        assert!(message.contains("the repo of [deployed.auth]"), "{message}");
        assert!(message.contains("query or a fragment"), "{message}");
        assert!(!message.contains("SENTINEL28"), "{message}");
        assert!(!message.contains("h.example"), "{message}");
    }
}

#[test]
fn a_repo_that_names_a_host_that_mxv_does_not_take_says_how_to_write_the_host() {
    for repo in [
        "https://gitea.b\u{fc}cher.example/acme/auth",
        "ssh://git@[fe80::1%25en0]/acme/auth",
        "git@b\u{fc}cher.example:acme/auth",
    ] {
        let (line, message) = refused(&format!("\n[deployed.auth]\nrepo = \"{repo}\"\n"));
        assert_eq!(line, Some(3), "{repo}");
        assert_eq!(
            message,
            "the `repo` key of `[deployed.auth]` names a host that mxv does not take; write the host in ASCII form, such as xn--bcher-kva.example, or use a host name in place of an IPv6 address with a zone",
            "{repo}"
        );
    }
}

#[test]
fn an_unknown_key_a_bad_consumer_or_a_bad_reference_is_refused() {
    let (_, message) = refused("[deployed.auth]\nurl = \"https://auth.example\"\nport = 443\n");
    assert!(message.contains("port"), "{message}");
    let (_, message) = refused(
        "[deployed.auth.consumers.\"agent/worker\"]\nAUTH_API_URL = { url = \"https://auth.example\", secret = \"op://a/b/c\" }\n",
    );
    assert!(message.contains("one of `url` and `secret`"), "{message}");
    let (_, message) =
        refused("[deployed.auth.consumers.\"a/b/c\"]\nKEY = { secret = \"op://a/b/c\" }\n");
    assert!(message.contains("the consumer (not quoted)"), "{message}");
    assert!(!message.contains("a/b/c"), "{message}");
    let (_, message) =
        refused("[deployed.auth.consumers.\"agent/worker\"]\nKEY = { secret = \"plain\" }\n");
    assert!(message.contains("1Password reference"), "{message}");
    for folder in ["a/b", "op://Vault/FAKEDF1", "u:FAKEDF2@host", "op:FAKEDF3"] {
        let (_, message) = refused(&format!(
            "[deployed.\"{folder}\"]\nurl = \"https://auth.example\"\n"
        ));
        assert!(message.contains("folder"), "{message}");
        for leaked in [folder, "FAKEDF"] {
            assert!(!message.contains(leaked), "{leaked} in {message}");
        }
    }
}

#[test]
fn two_tables_that_set_one_consumers_variable_are_refused() {
    let (_, message) = refused(
        "[deployed.auth.consumers.\"agent/worker\"]\nKEY = { secret = \"op://a/b/c\" }\n\n[deployed.ledger.consumers.\"agent/worker\"]\nKEY = { secret = \"op://a/b/d\" }\n",
    );
    assert!(message.contains("KEY"), "{message}");
    assert!(message.contains("auth"), "{message}");
}

#[test]
fn a_deployed_table_beside_a_checkout_of_the_same_folder_is_refused() {
    let manifest = parse(CASE_C).unwrap();
    let error =
        check_folders(&manifest, &["auth".to_owned(), "dispatcher".to_owned()]).unwrap_err();
    assert_eq!(error.line, Some(2));
    let ManifestProblem::Invalid { message } = &error.problem else {
        panic!("not invalid: {error:?}");
    };
    assert!(message.contains("checkout `auth`"), "{message}");
    assert!(check_folders(&manifest, &["dispatcher".to_owned()]).is_ok());
}

#[test]
fn a_checkouts_own_deployed_tables_are_dropped_with_a_warning() {
    let manifest = parse(CASE_C)
        .unwrap()
        .held_by(Holder::Checkout("dispatcher".to_owned()));
    assert!(manifest.deployed.is_empty());
    assert_eq!(manifest.warnings.len(), 1, "{:?}", manifest.warnings);
    assert!(
        manifest.warnings[0].contains("[deployed.auth]")
            && manifest.warnings[0].contains("workspace manifest"),
        "{:?}",
        manifest.warnings
    );
}

#[test]
fn the_host_of_a_deployed_url_leaves_out_its_port_and_path() {
    let url: crate::manifest::deployed::DeployedUrl =
        "https://auth.staging.acme.example:8443/v2".parse().unwrap();
    assert_eq!(url.host(), "auth.staging.acme.example");
}

#[test]
fn a_misspelt_deployed_table_warns_and_another_tools_deploy_table_does_not() {
    let manifest = parse("[deployd.auth]\nurl = \"https://auth.example\"\n").unwrap();
    assert!(manifest.deployed.is_empty());
    assert_eq!(manifest.warnings.len(), 1, "{:?}", manifest.warnings);
    assert!(
        manifest.warnings[0].contains("`deployed`"),
        "{:?}",
        manifest.warnings
    );
    assert!(parse("[deploy]\na = 1\n").unwrap().warnings.is_empty());
}

#[test]
fn a_consumer_key_that_names_no_unit_gets_a_warning() {
    let mut manifest = parse(&format!(
        "[processes.api]\nargv = [\"api\"]\n{CASE_C}\n[deployed.auth.consumers.api]\nKEY = {{ url = \"https://auth.example\" }}\n"
    ))
    .unwrap();
    // In a workspace of one checkout, the workspace manifest's units run
    // in the checkout, so only `dispatcher/api` names `api`.
    crate::manifest::deployed::warn_unknown_consumers(
        &mut manifest,
        &[("dispatcher".to_owned(), "/work/triage/dispatcher".into())],
    );
    let joined = manifest.warnings.join("\n");
    assert_eq!(manifest.warnings.len(), 2, "{joined}");
    assert!(joined.contains("`agent/worker`"), "{joined}");
    assert!(
        joined.contains("the consumer `api` of [deployed.auth] names no process")
            && joined.contains("write it `dispatcher/api`"),
        "{joined}"
    );
}
