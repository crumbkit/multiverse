#![expect(clippy::disallowed_methods, reason = "the tests read the real clock")]

use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use phase::{AppName, EnvironmentSource as _, ProcessName, SecretRead, WorkspaceId};
use starmap::Secret;
use starmap_resolve::{Lookup, ResolveProblem, Resolver, SecretError};
use tempfile::TempDir;

use super::problem::{keychain_refused, sign_in_table};
use super::stores::keychain_app;
use super::{
    Allowed, KeychainItem, Resolved, SECRET_WAIT, SecretProblem, SecretSource, SecretValues,
    UnitSecrets, Unlock, WithSecrets, keychain_service, of_unit,
};
use crate::manifest::Manifest;
use crate::name::WorkspaceName;
use crate::phase_plan::{Built, CallerEnvironment, Inputs, MAIN, ProxyUrls, build, permissions};
use crate::runs::ProcessNote;
use crate::testing::write;

/// The manifest of one checkout: `dispatcher` reads its `starmap.toml`,
/// runs in the sandbox and depends on nothing.
const MANIFEST: &str = r#"
[processes.dispatcher]
argv = ["dispatcher"]
permissions = { write = ["$STATE"] }

[processes.web]
argv = ["web"]
env = { NOTE = "set by the manifest" }

[secrets.client_secret]
check = ["op", "read", "op://acme-staging/auth-client-dispatcher/credential"]
sign_in = "op signin --account acme.1password.com"
"#;

/// The reference of the dispatcher's client secret.
const REFERENCE: &str = "op://acme-staging/auth-client-dispatcher/credential";

/// Returns a variable of a starmap file whose source is `source`, required
/// unless `unset` says otherwise.
fn variable(name: &str, source: &str, unset: &str) -> String {
    format!(
        "[variables.{name}]\npurpose = \"A value the app keeps secret.\"\ntype = \"string\"\nunset = {unset}\nshow = \"withheld\"\n{source}\n\n"
    )
}

/// The dispatcher's starmap file: a client secret from 1Password, a
/// signing key that the host generates, and a partner token from 1Password
/// that may stay unset on a developer's machine.
fn dispatcher_spec() -> String {
    let mut spec = variable(
        "CLIENT_SECRET",
        &format!("source = \"secret\"\nbind = {{ one-password = \"{REFERENCE}\" }}"),
        "\"required\"",
    );
    spec.push_str(&variable(
        "SIGNING_KEY",
        "source = \"generated\"",
        "\"required\"",
    ));
    spec.push_str(&variable(
        "PARTNER_TOKEN",
        "source = \"secret\"\nbind = { one-password = \"op://acme-staging/partner/token\" }",
        "{ local = \"optional\", production = \"required\" }",
    ));
    spec
}

/// A checkout whose `starmap.toml` holds `spec`.
fn checkout_with(spec: &str) -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path().join("starmap.toml"), spec);
    dir
}

fn manifest() -> Manifest {
    Manifest::parse(MANIFEST, Path::new("/repo/mxv.toml")).unwrap()
}

fn id() -> WorkspaceId {
    WorkspaceId::try_from("0a1b2c3d4e5f60718293a4b5c6d7e8f9".to_owned()).unwrap()
}

/// Returns the inputs of the plan of `manifest` in `checkout`.
fn inputs<'a>(
    manifest: &'a Manifest,
    checkout: &'a Path,
    workspace: &'a WorkspaceName,
    id: &'a WorkspaceId,
    ports: &'a BTreeMap<String, u16>,
    caller: &'a CallerEnvironment,
) -> Inputs<'a> {
    Inputs {
        manifest,
        workspace,
        id,
        checkout,
        roots: vec![checkout.to_path_buf()],
        ports,
        workspace_dir: None,
        grace: Duration::from_secs(5),
        caller,
        own_command: None,
        urls: ProxyUrls::default(),
        read_starmaps: true,
        origins: Vec::new(),
        native: Default::default(),
    }
}

/// Runs `check` with the inputs of [`MANIFEST`] in a checkout whose
/// `starmap.toml` holds `spec`.
fn with_inputs<T>(spec: &str, check: impl FnOnce(&Inputs<'_>) -> T) -> T {
    let dir = checkout_with(spec);
    let manifest = manifest();
    let workspace = WorkspaceName::try_from("triage".to_owned()).unwrap();
    let id = id();
    let ports = BTreeMap::new();
    let caller = CallerEnvironment::default();
    check(&inputs(
        &manifest,
        dir.path(),
        &workspace,
        &id,
        &ports,
        &caller,
    ))
}

/// Returns the secrets of the dispatcher in a checkout whose
/// `starmap.toml` holds `spec`.
fn dispatcher(spec: &str) -> (UnitSecrets, TempDir) {
    let dir = checkout_with(spec);
    let manifest = manifest();
    let workspace = WorkspaceName::try_from("triage".to_owned()).unwrap();
    let id = id();
    let ports = BTreeMap::new();
    let caller = CallerEnvironment::default();
    let inputs = inputs(&manifest, dir.path(), &workspace, &id, &ports, &caller);
    let process = manifest.processes.get("dispatcher").unwrap();
    (
        of_unit(&inputs, "dispatcher", process).unwrap().unwrap(),
        dir,
    )
}

/// A store that records each lookup it is asked for, without a value, and
/// answers a reference from `values`, a generated value with a value
/// named after its workspace, and a saved value with nothing.
#[derive(Default)]
struct Fake {
    /// The value of each reference it holds.
    values: BTreeMap<String, String>,
    /// The references, and the workspaces of the generated values, that
    /// it was asked for, in order.
    asked: Mutex<Vec<String>>,
    /// The failure it gives every reference, if any.
    failing: bool,
}

impl Fake {
    fn holding(values: &[(&str, &str)]) -> Self {
        Self {
            values: values
                .iter()
                .map(|(reference, value)| ((*reference).to_owned(), (*value).to_owned()))
                .collect(),
            ..Self::default()
        }
    }

    fn asked(&self) -> Vec<String> {
        self.asked.lock().unwrap().clone()
    }
}

impl Resolver for Fake {
    fn prepare(&self, lookups: &[Lookup<'_>], _deadline: Instant) {
        for lookup in lookups {
            if let Lookup::Reference { reference, .. } = lookup {
                self.asked
                    .lock()
                    .unwrap()
                    .push(format!("prepare {}", super::reference_text(reference)));
            }
        }
    }

    fn resolve(&self, lookup: Lookup<'_>, _deadline: Instant) -> Result<Secret, SecretError> {
        match lookup {
            Lookup::Reference { reference, .. } => {
                let text = super::reference_text(reference);
                self.asked.lock().unwrap().push(format!("read {text}"));
                if self.failing {
                    return Err(SecretError::Locked);
                }
                self.values
                    .get(&text)
                    .map(|value| Secret::new(value.clone()))
                    .ok_or(SecretError::NotFound)
            }
            Lookup::Generated { slot, .. } => {
                let workspace = slot.workspace.as_str().to_owned();
                self.asked
                    .lock()
                    .unwrap()
                    .push(format!("generate {workspace}/{}", slot.app.as_str()));
                Ok(Secret::new(format!("generated for {workspace}")))
            }
            Lookup::Saved { .. } | _ => Err(SecretError::NotFound),
        }
    }
}

fn granted() -> Vec<SecretRead> {
    vec![
        SecretRead::new("CLIENT_SECRET", "1password", REFERENCE),
        SecretRead::new(
            "PARTNER_TOKEN",
            "1password",
            "op://acme-staging/partner/token",
        ),
    ]
}

fn resolve_with(unit: &UnitSecrets, fake: &Fake, granted: &[SecretRead]) -> Resolved {
    let caller = CallerEnvironment::default();
    unit.resolve(
        &id(),
        &[fake],
        &super::HostReader::new(&caller),
        &Allowed {
            granted: granted.to_vec(),
            ..Allowed::default()
        },
        &Unlock::new(SECRET_WAIT),
        &manifest(),
    )
}

/// Returns the variables that `environment` sets on a command for `app`.
fn applied(environment: &WithSecrets<'_>, app: &str) -> BTreeMap<String, String> {
    let applied = environment
        .resolve(
            &AppName::try_from(app.to_owned()).unwrap(),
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
    applied.apply(&mut command);
    command
        .get_envs()
        .filter_map(|(name, value)| Some((name.to_str()?.to_owned(), value?.to_str()?.to_owned())))
        .collect()
}

fn plan(spec: &str) -> Built {
    with_inputs(spec, |inputs| build(inputs).unwrap())
}

#[test]
fn the_plan_names_each_secret_and_generated_variable_as_optional_and_gives_it_no_value() {
    let built = plan(&dispatcher_spec());

    let app = built
        .plan
        .apps()
        .iter()
        .find(|app| app.name.as_str() == "dispatcher")
        .unwrap();
    let main = app.processes.first().unwrap();
    for name in ["CLIENT_SECRET", "SIGNING_KEY", "PARTNER_TOKEN"] {
        assert!(main.env.contains(name), "{name} is named");
        assert!(main.optional_env.contains(name), "{name} is optional");
    }
    let manifest_values = applied(
        &WithSecrets {
            manifest: &built.environment,
            secrets: &SecretValues::default(),
            unread: &BTreeMap::new(),
        },
        "dispatcher",
    );
    assert!(!manifest_values.contains_key("CLIENT_SECRET"));
    assert!(!manifest_values.contains_key("SIGNING_KEY"));
}

#[test]
fn a_sandboxed_process_names_each_secret_variable_in_its_permissions() {
    let built = plan(&dispatcher_spec());

    let app = built
        .plan
        .apps()
        .iter()
        .find(|app| app.name.as_str() == "dispatcher")
        .unwrap();
    let secrets = &app.permissions.as_ref().unwrap().secrets;
    assert!(secrets.contains("CLIENT_SECRET"));
    assert!(secrets.contains("SIGNING_KEY"));
    let requested = with_inputs(&dispatcher_spec(), |inputs| {
        permissions(inputs, &["dispatcher".parse().unwrap()]).unwrap()
    });
    let grant = requested
        .get(&AppName::try_from("dispatcher".to_owned()).unwrap())
        .unwrap();
    let phase::Grant::Sandboxed(granted) = grant else {
        panic!("the dispatcher runs in the sandbox");
    };
    assert!(granted.secrets.contains("CLIENT_SECRET"));
}

#[test]
fn a_variable_that_the_manifest_sets_is_no_secret_of_the_unit() {
    let spec = variable(
        "NOTE",
        "source = \"secret\"\nbind = { one-password = \"op://acme/note/credential\" }",
        "\"required\"",
    );
    let dir = checkout_with(&spec);
    let manifest = manifest();
    let workspace = WorkspaceName::try_from("triage".to_owned()).unwrap();
    let id = id();
    let ports = BTreeMap::new();
    let caller = CallerEnvironment::default();
    let inputs = inputs(&manifest, dir.path(), &workspace, &id, &ports, &caller);

    let secrets = of_unit(&inputs, "web", manifest.processes.get("web").unwrap()).unwrap();

    assert!(secrets.is_none());
}

#[test]
fn a_granted_reference_is_read_and_reaches_the_process_through_the_source() {
    let (unit, _dir) = dispatcher(&dispatcher_spec());
    let fake = Fake::holding(&[
        (REFERENCE, "fake-client-secret"),
        ("op://acme-staging/partner/token", "fake-partner-token"),
    ]);

    let Resolved::Ready { values, notes } = resolve_with(&unit, &fake, &granted()) else {
        panic!("every secret resolves");
    };

    assert!(notes.is_empty());
    let built = plan(&dispatcher_spec());
    let mut secrets = SecretValues::default();
    secrets.insert(AppName::try_from("dispatcher".to_owned()).unwrap(), values);
    let environment = WithSecrets {
        manifest: &built.environment,
        secrets: &secrets,
        unread: &BTreeMap::new(),
    };
    let applied = applied(&environment, "dispatcher");
    assert_eq!(
        applied.get("CLIENT_SECRET").map(String::as_str),
        Some("fake-client-secret")
    );
    assert_eq!(
        applied.get("PARTNER_TOKEN").map(String::as_str),
        Some("fake-partner-token")
    );
}

#[test]
fn an_ungranted_reference_never_reaches_a_store_and_fails_the_unit_as_not_granted() {
    let (unit, _dir) = dispatcher(&dispatcher_spec());
    let fake = Fake::holding(&[(REFERENCE, "fake-client-secret")]);

    let Resolved::Failed(failure) = resolve_with(&unit, &fake, &[]) else {
        panic!("the client secret has no grant");
    };

    assert!(failure.consumer.is_unit("dispatcher"));
    assert_eq!(failure.variable, "CLIENT_SECRET");
    assert_eq!(failure.problem, SecretProblem::NotGranted);
    assert_eq!(
        failure.source,
        SecretSource::Reference {
            store: "1password".to_owned(),
            reference: REFERENCE.to_owned(),
        }
    );
    assert!(
        fake.asked().iter().all(|asked| !asked.contains("op://")),
        "no reference reached the store: {:?}",
        fake.asked()
    );
}

#[test]
fn an_optional_secret_without_a_grant_stays_unset_with_a_warning_that_names_it() {
    let (unit, _dir) = dispatcher(&dispatcher_spec());
    let fake = Fake::holding(&[(REFERENCE, "fake-client-secret")]);
    let client_only = vec![SecretRead::new("CLIENT_SECRET", "1password", REFERENCE)];

    let Resolved::Ready { values, notes } = resolve_with(&unit, &fake, &client_only) else {
        panic!("the partner token may stay unset");
    };

    assert!(values.iter().all(|(name, _)| name != "PARTNER_TOKEN"));
    let [ProcessNote::SecretDefaulted { variable, message }] = notes.as_slice() else {
        panic!("one warning: {notes:?}");
    };
    assert_eq!(variable, "PARTNER_TOKEN");
    assert_eq!(
        message,
        "could not read the secret PARTNER_TOKEN from op://acme-staging/partner/token, because no person granted it, so mxv left it unset"
    );
    assert!(
        fake.asked()
            .iter()
            .all(|asked| !asked.contains("op://acme-staging/partner/token")),
        "{:?}",
        fake.asked()
    );
}

#[test]
fn an_optional_secret_that_shares_the_reference_of_a_granted_one_stays_unset_until_it_is_granted() {
    let bind = format!("source = \"secret\"\nbind = {{ one-password = \"{REFERENCE}\" }}");
    let spec = variable("CLIENT_SECRET", &bind, "\"required\"")
        + &variable("SECOND_SECRET", &bind, "\"optional\"");
    let (unit, _dir) = dispatcher(&spec);
    let fake = Fake::holding(&[(REFERENCE, "fake-client-secret")]);
    let first = SecretRead::new("CLIENT_SECRET", "1password", REFERENCE);
    let second = SecretRead::new("SECOND_SECRET", "1password", REFERENCE);
    let received = |granted: &[SecretRead]| {
        let Resolved::Ready { values, notes } = resolve_with(&unit, &fake, granted) else {
            panic!("the required secret is granted");
        };
        let names: Vec<String> = values.into_iter().map(|(name, _)| name).collect();
        (names, notes)
    };

    let (names, notes) = received(std::slice::from_ref(&first));

    assert_eq!(names, ["CLIENT_SECRET"]);
    let [ProcessNote::SecretDefaulted { variable, message }] = notes.as_slice() else {
        panic!("one warning: {notes:?}");
    };
    assert_eq!(variable, "SECOND_SECRET");
    assert!(
        message.ends_with("because no person granted it, so mxv left it unset"),
        "{message}"
    );
    let (names, notes) = received(&[first, second]);
    assert_eq!(names, ["CLIENT_SECRET", "SECOND_SECRET"]);
    assert!(notes.is_empty(), "{notes:?}");
}

#[test]
fn only_the_table_named_after_the_variable_gives_its_sign_in() {
    let other = Manifest::parse(
        r#"
[secrets.acme]
check = ["op", "read", "op://acme-staging/auth-client-dispatcher/credential"]
sign_in = "op read op://acme-other/acme-item/SENTINEL4"
"#,
        Path::new("/repo/mxv.toml"),
    )
    .unwrap();

    assert_eq!(sign_in_table(&other, "CLIENT_SECRET"), None);
    assert_eq!(
        sign_in_table(&manifest(), "CLIENT_SECRET").as_deref(),
        Some("client_secret")
    );
}

#[test]
fn an_unreadable_secret_fails_as_unavailable_with_the_sign_in_of_the_matching_table() {
    let (unit, _dir) = dispatcher(&dispatcher_spec());
    let fake = Fake {
        failing: true,
        ..Fake::default()
    };

    let Resolved::Failed(failure) = resolve_with(&unit, &fake, &granted()) else {
        panic!("the store is locked");
    };

    assert_eq!(failure.variable, "CLIENT_SECRET");
    assert_eq!(
        failure.problem,
        SecretProblem::Unavailable {
            reason: "the secret store is locked".to_owned()
        }
    );
    assert_eq!(failure.sign_in_table.as_deref(), Some("client_secret"));
}

#[test]
fn a_generated_value_is_kept_under_the_workspace_stable_id() {
    let (unit, _dir) = dispatcher(&dispatcher_spec());
    let fake = Fake::holding(&[
        (REFERENCE, "fake-client-secret"),
        ("op://acme-staging/partner/token", "fake-partner-token"),
    ]);

    let Resolved::Ready { values, .. } = resolve_with(&unit, &fake, &granted()) else {
        panic!("every secret resolves");
    };

    let workspace = format!("mxv-{}", id().as_str());
    assert!(
        fake.asked()
            .contains(&format!("generate {workspace}/dispatcher")),
        "{:?}",
        fake.asked()
    );
    let key = values
        .iter()
        .find(|(name, _)| name == "SIGNING_KEY")
        .map(|(_, secret)| secret.expose().to_owned());
    assert_eq!(key, Some(format!("generated for {workspace}")));
    assert_eq!(keychain_service(&id()), format!("starmap.{workspace}"));
}

#[test]
fn two_workspaces_of_one_repository_keep_separate_generated_values() {
    let other = WorkspaceId::try_from("ffeeddccbbaa99887766554433221100".to_owned()).unwrap();

    assert_ne!(keychain_service(&id()), keychain_service(&other));
}

#[test]
fn the_digest_of_a_process_changes_with_a_secret_value() {
    let built = plan(&dispatcher_spec());
    let app = AppName::try_from("dispatcher".to_owned()).unwrap();
    let process = ProcessName::try_from(MAIN.to_owned()).unwrap();
    let digest = |value: &str| {
        let mut secrets = SecretValues::default();
        secrets.insert(
            app.clone(),
            vec![("CLIENT_SECRET".to_owned(), Secret::new(value.to_owned()))],
        );
        WithSecrets {
            manifest: &built.environment,
            secrets: &secrets,
            unread: &BTreeMap::new(),
        }
        .resolve(&app, &process, Instant::now())
        .unwrap()
        .digest(&[7; 32])
    };

    assert_ne!(digest("fake-one"), digest("fake-two"));
    assert_eq!(digest("fake-one"), digest("fake-one"));
}

#[test]
fn a_saved_secret_that_the_keychain_lacks_names_the_item_and_the_command_that_saves_it() {
    let spec = variable("API_TOKEN", "source = \"secret\"", "\"required\"");
    let (unit, _dir) = dispatcher(&spec);

    let Resolved::Failed(failure) = resolve_with(&unit, &Fake::default(), &[]) else {
        panic!("the Keychain holds no saved value");
    };

    assert_eq!(failure.source, SecretSource::Saved);
    let service = keychain_service(&id());
    let item = KeychainItem {
        service: service.clone(),
        account: "dispatcher/API_TOKEN".to_owned(),
    };
    assert_eq!(failure.keychain.as_ref(), Some(&item));
    assert_eq!(
        item.save_command(),
        format!("security add-generic-password -U -s {service} -a dispatcher/API_TOKEN -w")
    );
}

#[test]
fn a_secret_from_a_reference_names_no_keychain_item() {
    let (unit, _dir) = dispatcher(&dispatcher_spec());
    let fake = Fake {
        failing: true,
        ..Fake::default()
    };

    let Resolved::Failed(failure) = resolve_with(&unit, &fake, &granted()) else {
        panic!("the store is locked");
    };

    assert_eq!(failure.keychain, None);
}

#[test]
fn units_whose_names_starmap_writes_alike_keep_separate_keychain_accounts() {
    assert_eq!(keychain_app("web-api").as_str(), "web-api");
    assert_ne!(keychain_app("web_api"), keychain_app("web-api"));
    assert_ne!(keychain_app("Web"), keychain_app("web"));
    assert!(keychain_app("web_api").as_str().starts_with("web-api-"));
    assert!(keychain_app("2fa").as_str().starts_with("app-2fa-"));
}

#[test]
fn an_app_whose_secrets_mxv_did_not_read_is_refused_an_environment() {
    let built = plan(&dispatcher_spec());
    let app = AppName::try_from("dispatcher".to_owned()).unwrap();
    let process = ProcessName::try_from(MAIN.to_owned()).unwrap();
    let unread = BTreeMap::from([(app.clone(), "CLIENT_SECRET".to_owned())]);
    let environment = WithSecrets {
        manifest: &built.environment,
        secrets: &SecretValues::default(),
        unread: &unread,
    };

    let refused = environment.resolve(&app, &process, Instant::now());

    let Err(error) = refused else {
        panic!("phase would start the app without its secrets");
    };
    assert_eq!(error.resolver(), "mxv");
    assert_eq!(error.variable(), "CLIENT_SECRET");
    let why = std::error::Error::source(&error).unwrap().to_string();
    assert!(why.contains("run `mxv up` again"), "{why}");
}

#[test]
fn a_chosen_reference_keeps_every_other_key_of_the_starmap_files_bind() {
    let spec = starmap::Spec::parse(
        r#"[variables.CLIENT_SECRET]
purpose = "The client secret that the dispatcher signs in with."
type = "string"
unset = "required"
show = "withheld"
source = "secret"
bind = { one-password = "op://acme-staging/old/credential", cache = false }
"#,
    )
    .unwrap();
    let chosen = [super::Chosen {
        variable: "CLIENT_SECRET".parse().unwrap(),
        reference: "op://acme-staging/new/credential".parse().unwrap(),
        file: "/work/triage/mxv.toml".into(),
        bound: true,
    }];
    let rewritten = super::with_chosen("dispatcher", spec, &chosen).unwrap();
    let variable = rewritten
        .variable(&"CLIENT_SECRET".parse().unwrap())
        .unwrap();
    let starmap::Source::Secret { bind: Some(bind) } = variable.source() else {
        panic!("no secret bind: {:?}", variable.source());
    };
    assert_eq!(bind.cache(), starmap::Cache::Never);
    let starmap::SecretRef::OnePassword(reference) = bind.reference() else {
        panic!("not a 1Password reference");
    };
    assert_eq!(reference.as_str(), "op://acme-staging/new/credential");
}

/// The starmap file of the unit `web`: one secret, `API_TOKEN`, bound to a
/// made-up 1Password reference.
const API_TOKEN_SPEC: &str = r#"[variables.API_TOKEN]
purpose = "The token that web calls its partner with."
type = "string"
unset = "required"
show = "withheld"
source = "secret"
bind = { one-password = "op://acme-staging/web/token" }
"#;

/// Returns `API_TOKEN_SPEC` with the reference of `API_TOKEN` replaced by
/// `reference`, as the workspace manifest at `file` chooses it.
fn with_chosen_api_token(
    reference: &str,
    file: &str,
) -> Result<starmap::Spec, crate::phase_plan::Unrunnable> {
    let spec = starmap::Spec::parse(API_TOKEN_SPEC).unwrap();
    let chosen = [super::Chosen {
        variable: "API_TOKEN".parse().unwrap(),
        reference: reference.parse().unwrap(),
        file: file.into(),
        bound: true,
    }];
    super::with_chosen("web", spec, &chosen)
}

#[test]
fn a_chosen_reference_that_ends_in_a_guess_mark_is_never_printed_in_the_plan_failure() {
    let failure = with_chosen_api_token(
        "op://acme-vault/harness-client/password?",
        "/work/triage/mxv.toml",
    )
    .unwrap_err();

    for part in ["acme-vault", "harness-client", "op://"] {
        assert!(
            !failure.message.contains(part),
            "the failure quotes the reference: {}",
            failure.message
        );
    }
    assert_eq!(
        failure.message,
        "the secret references that /work/triage/mxv.toml chooses for `web` cannot be applied to its starmap file: starmap rejected a reference (starmap::spec::guess); check the manifest's secret references"
    );
    assert_eq!(failure.unit.as_deref(), Some("web"));
}

#[test]
fn a_well_formed_chosen_reference_reaches_the_spec_unchanged() {
    let spec = with_chosen_api_token(
        "op://acme-vault/harness-client/password",
        "/work/triage/mxv.toml",
    )
    .unwrap();

    let variable = spec.variable(&"API_TOKEN".parse().unwrap()).unwrap();
    let starmap::Source::Secret { bind: Some(bind) } = variable.source() else {
        panic!("no secret bind: {:?}", variable.source());
    };
    let starmap::SecretRef::OnePassword(reference) = bind.reference() else {
        panic!("not a 1Password reference");
    };
    assert_eq!(
        reference.as_str(),
        "op://acme-vault/harness-client/password"
    );
}

/// The reason that [`super::describe`] gives when `error` left the
/// variable `name` of the starmap file `spec` without a value.
fn described(spec: &str, name: &str, error: SecretError) -> String {
    let (unit, _dir) = dispatcher(spec);
    let declared = unit
        .declared
        .iter()
        .find(|declared| declared.name.as_str() == name)
        .unwrap();
    super::describe(
        &ResolveProblem::Secret(error),
        declared,
        &Unlock::new(SECRET_WAIT),
    )
}

/// The reason mxv gives when the 1Password CLI fails for a reason it does
/// not recognise.
const ONE_PASSWORD_FAILED: &str = "the 1Password CLI failed for this reference or another one read with it; check that the vault and item each reference names exist and that you can open them, with commands that print no field of an item in their default output, such as `op vault list` and `op item list --vault <vault>`";

#[test]
fn a_failing_1password_cli_is_named_in_words_that_lead_to_no_command_that_prints_a_value() {
    let error = SecretError::Program(std::io::Error::other(
        "op inject exited with 1: [ERROR] could not resolve \"op://acme-staging/harness-sibling/credential\"",
    ));

    let reason = described(&dispatcher_spec(), "CLIENT_SECRET", error);

    assert_eq!(reason, ONE_PASSWORD_FAILED);
    for leaked in [
        "op read",
        "op item get",
        "--reveal",
        "op://",
        "harness-sibling",
        "[ERROR]",
        "op inject",
    ] {
        assert!(!reason.contains(leaked), "{leaked} in {reason}");
    }
}

#[test]
fn a_keychain_failure_is_named_in_words_of_mxv_own() {
    let saved = variable("API_TOKEN", "source = \"secret\"", "\"required\"");
    for (spec, name) in [
        (saved.as_str(), "API_TOKEN"),
        (dispatcher_spec().as_str(), "SIGNING_KEY"),
    ] {
        let error = SecretError::Program(std::io::Error::other(
            "the Keychain item does not hold UTF-8 text",
        ));

        let reason = described(spec, name, error);

        assert_eq!(reason, "the login Keychain could not return it", "{name}");
    }
}

#[test]
fn each_known_store_problem_is_named_in_words_of_mxv_own() {
    for (error, words) in [
        (SecretError::Locked, "the secret store is locked"),
        (
            SecretError::NotFound,
            "the secret store has no such item or field",
        ),
        (
            SecretError::Denied,
            "access to the secret store was refused",
        ),
        (SecretError::Unsupported, "no resolver handles this secret"),
        (
            SecretError::Deadline,
            "the secret store did not answer in time",
        ),
    ] {
        assert_eq!(described(&dispatcher_spec(), "CLIENT_SECRET", error), words);
    }
}

/// The text that no reason may hold: what a fake `op` or Keychain printed,
/// a reference, and a command that prints a value.
const NEVER_IN_A_REASON: &[&str] = &[
    "op read",
    "op item get",
    "op inject",
    "op://",
    "acme-staging",
    "harness-sibling",
    "[ERROR]",
    "fake-secret-0042",
];

#[test]
fn each_kind_of_1password_cli_failure_has_its_own_words_that_quote_nothing_it_printed() {
    let io = std::io::Error::new;
    let invalid = std::io::ErrorKind::InvalidData;
    for (error, words) in [
        (
            io(
                std::io::ErrorKind::NotFound,
                "No such file or directory (os error 2) op://acme-staging/harness-sibling/credential",
            ),
            "mxv found no 1Password CLI, `op`, on PATH",
        ),
        (
            io(
                std::io::ErrorKind::PermissionDenied,
                "Permission denied (os error 13) fake-secret-0042",
            ),
            "mxv could not start the 1Password CLI, `op`; check that the `op` on PATH is a program you can run",
        ),
        (
            io(invalid, "op inject printed text that is not UTF-8"),
            "the 1Password CLI printed a value that is not UTF-8 text for this reference or another one read with it; check that each reference names a text field",
        ),
        (
            io(invalid, "op read printed text that is not UTF-8"),
            "the 1Password CLI printed a value that is not UTF-8 text for this reference or another one read with it; check that each reference names a text field",
        ),
        (
            io(invalid, "op read printed more than 64 KiB"),
            "the 1Password CLI printed more than mxv reads for one secret, 64 KiB, for this reference or another one read with it",
        ),
        (
            io(
                invalid,
                "op inject printed more than 64 KiB for each reference",
            ),
            "the 1Password CLI printed more than mxv reads for one secret, 64 KiB, for this reference or another one read with it",
        ),
        (
            io(
                invalid,
                "op inject printed output that does not hold each of its markers once and in order",
            ),
            "the 1Password CLI printed output that mxv could not split into one value for each reference; update the 1Password CLI",
        ),
        (
            io(
                invalid,
                "op inject exited with exit status: 1: [ERROR] op://acme-staging/harness-sibling/credential printed more than 64 KiB",
            ),
            ONE_PASSWORD_FAILED,
        ),
        (
            std::io::Error::other("op read exited with exit status: 1: [ERROR] fake-secret-0042"),
            ONE_PASSWORD_FAILED,
        ),
    ] {
        let shown = error.to_string();

        let reason = described(
            &dispatcher_spec(),
            "CLIENT_SECRET",
            SecretError::Program(error),
        );

        assert_eq!(reason, words, "{shown}");
        for leaked in NEVER_IN_A_REASON {
            assert!(!reason.contains(leaked), "{leaked} in {reason}");
        }
    }
}

#[test]
fn a_keychain_refusal_to_forget_holds_only_words_of_mxv_own() {
    for (error, words) in [
        (SecretError::Locked, "the secret store is locked"),
        (
            SecretError::Denied,
            "access to the secret store was refused",
        ),
        (
            SecretError::Deadline,
            "the secret store did not answer in time",
        ),
        (
            SecretError::Program(std::io::Error::other(
                "SecKeychainItemDelete: fake-secret-0042 op://acme-staging/harness-sibling/credential",
            )),
            "the login Keychain could not delete them",
        ),
        (
            SecretError::NotFound,
            "the login Keychain could not delete them",
        ),
    ] {
        let refused = keychain_refused(&id(), &error);

        let crate::Error::KeychainRefused { service, reason } = &refused else {
            panic!("{refused:?}");
        };
        assert_eq!(service, &keychain_service(&id()));
        assert_eq!(reason, words);
        let text = refused.to_string();
        for leaked in NEVER_IN_A_REASON {
            assert!(!text.contains(leaked), "{leaked} in {text}");
        }
    }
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

/// Returns the plan of [`MANIFEST`] whose dispatcher runs without a sandbox
/// and sets `NOTE`, when its starmap file holds `spec`.
fn unsandboxed(spec: &str) -> Built {
    let dir = checkout_with(spec);
    let text = MANIFEST.replace(
        "permissions = { write = [\"$STATE\"] }",
        "env = { NOTE = \"set by the manifest\" }",
    );
    let manifest = Manifest::parse(&text, Path::new("/repo/mxv.toml")).unwrap();
    let workspace = WorkspaceName::try_from("triage".to_owned()).unwrap();
    let id = id();
    let ports = BTreeMap::new();
    let caller = CallerEnvironment::default();
    let built = build(&inputs(
        &manifest,
        dir.path(),
        &workspace,
        &id,
        &ports,
        &caller,
    ))
    .unwrap();
    let app = AppName::try_from("dispatcher".to_owned()).unwrap();
    // phase cannot tell which of its variables are secrets.
    assert!(built.plan.app(&app).unwrap().permissions.is_none());
    built
}

#[test]
fn a_secret_of_an_unsandboxed_host_unit_never_enters_compared() {
    let built = unsandboxed(&dispatcher_spec());

    let compared = compared(&built, "dispatcher");

    assert!(compared.keys().eq(["NOTE"]), "{compared:?}");
}

#[test]
fn a_generated_variable_of_an_unsandboxed_host_unit_never_enters_compared() {
    let built = unsandboxed(&variable(
        "SIGNING_KEY",
        "source = \"generated\"",
        "\"required\"",
    ));

    let compared = compared(&built, "dispatcher");

    assert!(compared.keys().eq(["NOTE"]), "{compared:?}");
}

#[test]
fn a_secret_that_a_needed_service_sets_too_never_enters_compared() {
    let dir = checkout_with(&variable(
        "PGPASSWORD",
        &format!("source = \"secret\"\nbind = {{ one-password = \"{REFERENCE}\" }}"),
        "\"required\"",
    ));
    let text = r#"
[service.db]
kind = "postgres"

[processes.dispatcher]
argv = ["dispatcher"]
needs = ["db"]
"#;
    let manifest = Manifest::parse(text, Path::new("/repo/mxv.toml")).unwrap();
    let workspace = WorkspaceName::try_from("triage".to_owned()).unwrap();
    let id = id();
    let ports = BTreeMap::from([("mxv-postgres".to_owned(), 41_002)]);
    let caller = CallerEnvironment::default();
    let built = build(&Inputs {
        own_command: Some(vec!["/bin/mxv".to_owned(), "phase".to_owned()]),
        ..inputs(&manifest, dir.path(), &workspace, &id, &ports, &caller)
    })
    .unwrap();

    let compared = compared(&built, "dispatcher");

    // The service sets both variables, and only one is a secret's name.
    assert_eq!(compared["PGPORT"], "41002");
    assert!(!compared.contains_key("PGPASSWORD"), "{compared:?}");
}

#[test]
fn the_compared_values_of_up_hold_no_secret_and_need_none_to_be_read() {
    let built = unsandboxed(&dispatcher_spec());
    let app = AppName::try_from("dispatcher".to_owned()).unwrap();
    let process = ProcessName::try_from(MAIN.to_owned()).unwrap();
    let mut read = SecretValues::default();
    read.insert(
        app.clone(),
        vec![(
            "CLIENT_SECRET".to_owned(),
            Secret::new("fake-0042".to_owned()),
        )],
    );
    let nothing = SecretValues::default();
    let unread = BTreeMap::from([(app.clone(), "CLIENT_SECRET".to_owned())]);
    let none = BTreeMap::new();

    for (secrets, unread) in [(&read, &none), (&nothing, &unread)] {
        let environment = WithSecrets {
            manifest: &built.environment,
            secrets,
            unread,
        };
        let compared = environment
            .resolve_compared(&app, &process, Instant::now())
            .unwrap();
        assert!(
            compared.names().iter().eq(["NOTE"]),
            "{:?}",
            compared.names()
        );
    }
}
