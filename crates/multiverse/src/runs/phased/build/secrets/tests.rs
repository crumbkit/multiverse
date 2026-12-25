//! Tests of the secrets that a person is asked to grant. Every reference is
//! made up, and no test reads one.

use std::path::Path;

use phase::WorkspaceId;

use super::SecretAsk;
use crate::error::Error;
use crate::manifest::Manifest;
use crate::needs::Holder;
use crate::phase_plan::Unrunnable;
use crate::record::{Checkout, Workspace};
use crate::runs::Runs;
use crate::testing::{unmade_clone, write};

/// The unit `auth-api`, whose starmap file is `secrets.toml` in the workspace.
const MANIFEST: &str = "[processes.auth-api]\nargv = [\"true\"]\nstarmap = \"secrets.toml\"\n";

/// A state directory and its workspaces of the repositories `auth` and `web`.
struct Place {
    /// The temporary directory.
    dir: tempfile::TempDir,
}

impl Place {
    fn new() -> Self {
        Self {
            dir: tempfile::tempdir().unwrap(),
        }
    }

    fn runs(&self) -> Runs {
        Runs::new(self.dir.path())
    }

    /// Returns the workspace `name` with a checkout of each repository of
    /// `repositories`, whose starmap file is `spec`.
    fn workspace(&self, name: &str, repositories: &[&str], spec: &str) -> Workspace {
        let path = self.dir.path().join(name);
        let checkouts: Vec<Checkout> = repositories
            .iter()
            .map(|repository| {
                Checkout::new(
                    (*repository).to_owned(),
                    &Path::new("/nowhere").join(repository),
                    path.join(repository),
                    name.to_owned(),
                    "origin/main".to_owned(),
                    unmade_clone(),
                )
            })
            .collect();
        for checkout in &checkouts {
            std::fs::create_dir_all(&checkout.path).unwrap();
            write(checkout.path.join("secrets.toml"), spec);
        }
        write(path.join("secrets.toml"), spec);
        Workspace::new(name.parse().unwrap(), path, checkouts)
    }
}

/// Returns a starmap file with a secret for each pair of `secrets`, a variable
/// and its reference, that stays unset as `unset` says.
fn spec(secrets: &[(&str, &str)], unset: &str) -> String {
    let secret = |(variable, reference): &(&str, &str)| {
        format!(
            "[variables.{variable}]\npurpose = \"One.\"\ntype = \"string\"\nunset = \"{unset}\"\nshow = \"withheld\"\nsource = \"secret\"\nbind = {{ one-password = \"{reference}\" }}\n\n"
        )
    };
    secrets.iter().map(secret).collect()
}

/// Returns what `Runs::secret_granting` gives for `workspace`, whose unit the
/// `mxv.toml` of the checkout `folder` declares when it names one.
fn granting(
    runs: &Runs,
    workspace: &Workspace,
    folder: Option<&str>,
) -> Result<Result<Option<SecretAsk>, Unrunnable>, Error> {
    let mut manifest = Manifest::parse(MANIFEST, Path::new("mxv.toml")).unwrap();
    if let Some(folder) = folder {
        let units = manifest.processes.keys().cloned();
        manifest.declared_by = units
            .map(|name| (name, Holder::Checkout(folder.to_owned())))
            .collect();
    }
    runs.secret_granting(&WorkspaceId::mint().unwrap(), workspace, &manifest, &[])
}

/// Returns the secrets that `workspace` asks for, as [`granting`] finds them.
fn ask(runs: &Runs, workspace: &Workspace, folder: Option<&str>) -> Option<SecretAsk> {
    granting(runs, workspace, folder).unwrap().unwrap()
}

/// Returns the variable and the reference of each secret of `ask`.
fn reads(ask: &SecretAsk) -> Vec<(&str, &str)> {
    let secrets = ask.secrets().iter();
    secrets
        .map(|secret| (secret.variable.as_str(), secret.reference.as_str()))
        .collect()
}

#[test]
fn merge_adds_each_read_that_is_not_there_yet_and_one_yes_grants_both() {
    let place = Place::new();
    let runs = place.runs();
    let shared = ("TOKEN", "op://library/shelf/token");
    let one = place.workspace("cart", &["web"], &spec(&[shared], "optional"));
    let both = [shared, ("KEY", "op://library/shelf/key")];
    let two = place.workspace("search", &["web"], &spec(&both, "required"));
    let mut merged = ask(&runs, &one, None).unwrap();
    assert!(!merged.secrets()[0].required);

    assert!(merged.merge(&ask(&runs, &two, None).unwrap()));

    let mut listed = reads(&merged);
    listed.sort_unstable();
    assert_eq!(
        listed,
        [("KEY", "op://library/shelf/key"), shared],
        "each read stands once"
    );
    assert!(
        merged.secrets().iter().all(|secret| secret.required),
        "the second workspace requires both"
    );
    runs.grant_secrets(&merged).unwrap();
    assert_eq!(ask(&runs, &one, None), None);
    assert_eq!(ask(&runs, &two, None), None);
}

#[test]
fn merge_keeps_a_changed_reference_beside_the_first_one() {
    let place = Place::new();
    let runs = place.runs();
    let old = ("TOKEN", "op://library/shelf/token");
    let new = ("TOKEN", "op://library/other/token");
    let one = place.workspace("cart", &["web"], &spec(&[old], "required"));
    let two = place.workspace("search", &["web"], &spec(&[new], "required"));
    let mut merged = ask(&runs, &one, None).unwrap();

    assert!(merged.merge(&ask(&runs, &two, None).unwrap()));

    assert_eq!(reads(&merged), [old, new]);
}

#[test]
fn merge_refuses_the_ask_of_other_repositories() {
    let place = Place::new();
    let runs = place.runs();
    let spec = spec(&[("TOKEN", "op://library/shelf/token")], "required");
    let web = place.workspace("cart", &["web"], &spec);
    let mail = place.workspace("mail", &["mail"], &spec);
    let mut first = ask(&runs, &web, None).unwrap();
    let before = first.clone();

    assert!(!first.merge(&ask(&runs, &mail, None).unwrap()));

    assert_eq!(first, before);
}

#[test]
fn merge_refuses_an_app_from_another_checkout() {
    let place = Place::new();
    let runs = place.runs();
    let spec = spec(&[("TOKEN", "op://library/shelf/token")], "required");
    let workspace = place.workspace("cart", &["auth", "web"], &spec);
    let mut from_auth = ask(&runs, &workspace, Some("auth")).unwrap();
    let from_web = ask(&runs, &workspace, Some("web")).unwrap();
    let before = from_auth.clone();

    assert!(!from_auth.merge(&from_web));

    assert_eq!(from_auth, before);
    assert!(!from_auth.secrets()[0].same_read(&from_web.secrets()[0]));
    runs.grant_secrets(&from_auth).unwrap();
    assert!(
        ask(&runs, &workspace, Some("web")).is_some(),
        "a grant of the unit of auth covers no unit of web"
    );
}

#[test]
fn an_ask_beside_another_gives_up_the_reads_that_the_other_holds_and_no_other() {
    let place = Place::new();
    let runs = place.runs();
    let token = ("TOKEN", "op://library/shelf/token");
    let key = ("KEY", "op://library/shelf/key");
    let changed = ("KEY", "op://library/other/key");
    let both = ["auth", "web"];
    let one = place.workspace("cart", &both, &spec(&[token, key], "optional"));
    let two = place.workspace("find", &both, &spec(&[token, changed], "required"));
    let mut held = ask(&runs, &one, Some("auth")).unwrap();
    let from_auth = ask(&runs, &two, Some("auth")).unwrap();
    let from_web = ask(&runs, &two, Some("web")).unwrap();

    assert_eq!(held.take_held(from_web.clone()), Some(from_web));
    let left = held.take_held(from_auth.clone()).unwrap();

    assert_eq!(reads(&left), [changed]);
    let required = |ask: &SecretAsk| -> Vec<(String, bool)> {
        let secrets = ask.secrets().iter();
        secrets
            .map(|secret| (secret.variable.clone(), secret.required))
            .collect()
    };
    let mut kept = required(&held);
    kept.sort();
    assert_eq!(
        kept,
        [("KEY".to_owned(), false), ("TOKEN".to_owned(), true)]
    );
    runs.grant_secrets(&held).unwrap();
    assert!(ask(&runs, &two, Some("auth")).is_some());
    runs.grant_secrets(&left).unwrap();
    assert_eq!(ask(&runs, &one, Some("auth")), None);
    assert_eq!(ask(&runs, &two, Some("auth")), None);
    assert_eq!(held.take_held(held.clone()), None);
}

#[test]
fn secret_granting_returns_the_error_of_an_unreadable_file() {
    let place = Place::new();
    let runs = place.runs();
    let secrets = spec(&[("TOKEN", "op://library/shelf/token")], "required");
    let web = place.workspace("cart", &["web"], &secrets);
    runs.grant_secrets(&ask(&runs, &web, None).unwrap())
        .unwrap();
    let files = crate::store::entries(&place.dir.path().join("phase/grants")).unwrap();
    let file = files
        .into_iter()
        .find(|entry| entry.name.ends_with(".secrets.json"))
        .unwrap()
        .path;
    write(&file, "{");

    let error = granting(&runs, &web, None).unwrap_err();

    assert!(matches!(error, Error::Phase { .. }), "{error:?}");
    let none = place.workspace("plain", &["web"], "");
    assert_eq!(
        ask(&runs, &none, None),
        None,
        "no unit reads a secret, so the file is not read"
    );
}

#[test]
fn secret_granting_names_the_unit_whose_secrets_cannot_be_planned() {
    let place = Place::new();
    let web = place.workspace("cart", &["web"], "[variables.TOKEN\n");

    let unrunnable = granting(&place.runs(), &web, None).unwrap().unwrap_err();

    assert_eq!(unrunnable.unit.as_deref(), Some("auth-api"));
}

#[test]
fn a_reference_changed_after_the_question_was_printed_asks_again_at_up() {
    let place = Place::new();
    let runs = place.runs();
    let old = ("TOKEN", "op://library/shelf/token");
    let new = ("TOKEN", "op://library/other/token");
    let web = place.workspace("cart", &["web"], &spec(&[old], "required"));
    let printed = ask(&runs, &web, None).unwrap();

    // The starmap file changes between the question and the yes, and the yes
    // writes what the question printed.
    let _changed = place.workspace("cart", &["web"], &spec(&[new], "required"));
    runs.grant_secrets(&printed).unwrap();

    assert_eq!(reads(&ask(&runs, &web, None).unwrap()), [new]);
}
