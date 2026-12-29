//! Tests of the secrets that a person is asked to grant. Every reference is
//! made up, and no test reads one.

use std::path::Path;

use phase::WorkspaceId;

use super::{SecretAsk, SecretAsks};
use crate::error::Error;
use crate::manifest::Manifest;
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

/// Returns what `Runs::secret_granting` gives for `workspace`.
fn granting(runs: &Runs, workspace: &Workspace) -> Result<SecretAsks, Unrunnable> {
    let manifest = Manifest::parse(MANIFEST, Path::new("mxv.toml")).unwrap();
    runs.secret_granting(&WorkspaceId::mint().unwrap(), workspace, &manifest, &[])
}

/// Returns the secrets that `workspace`, whose one checkout is of one repository,
/// asks for, as [`granting`] finds them.
fn ask(runs: &Runs, workspace: &Workspace) -> Option<SecretAsk> {
    let SecretAsks { mut asks, unread } = granting(runs, workspace).unwrap();
    assert!(asks.len() < 2 && unread.is_empty(), "{asks:?} {unread:?}");
    asks.pop()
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
    let mut merged = ask(&runs, &one).unwrap();
    assert!(!merged.secrets()[0].required);

    assert!(merged.merge(&ask(&runs, &two).unwrap()));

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
    assert_eq!(ask(&runs, &one), None);
    assert_eq!(ask(&runs, &two), None);
}

#[test]
fn merge_keeps_a_changed_reference_beside_the_first_one() {
    let place = Place::new();
    let runs = place.runs();
    let old = ("TOKEN", "op://library/shelf/token");
    let new = ("TOKEN", "op://library/other/token");
    let one = place.workspace("cart", &["web"], &spec(&[old], "required"));
    let two = place.workspace("search", &["web"], &spec(&[new], "required"));
    let mut merged = ask(&runs, &one).unwrap();

    assert!(merged.merge(&ask(&runs, &two).unwrap()));

    assert_eq!(reads(&merged), [old, new]);
}

#[test]
fn merge_refuses_the_ask_of_other_repositories() {
    let place = Place::new();
    let runs = place.runs();
    let spec = spec(&[("TOKEN", "op://library/shelf/token")], "required");
    let web = place.workspace("cart", &["web"], &spec);
    let mail = place.workspace("mail", &["mail"], &spec);
    let mut first = ask(&runs, &web).unwrap();
    let before = first.clone();

    assert!(!first.merge(&ask(&runs, &mail).unwrap()));

    assert_eq!(first, before);
}

#[test]
fn secret_granting_names_the_repository_whose_file_cannot_be_read_and_asks_nothing_of_it() {
    let place = Place::new();
    let runs = place.runs();
    let secrets = spec(&[("TOKEN", "op://library/shelf/token")], "required");
    let web = place.workspace("cart", &["web"], &secrets);
    runs.grant_secrets(&ask(&runs, &web).unwrap()).unwrap();
    let files = crate::store::entries(&place.dir.path().join("phase/grants")).unwrap();
    let file = files
        .into_iter()
        .find(|entry| entry.name.ends_with(".secrets.json"))
        .unwrap()
        .path;
    write(&file, "{");

    let found = granting(&runs, &web).unwrap();

    assert!(found.asks.is_empty(), "{found:?}");
    let [(repository, error)] = &found.unread[..] else {
        panic!("{found:?}")
    };
    assert_eq!(repository.repository(), "web");
    assert!(matches!(error, Error::Phase { .. }), "{error:?}");
    let none = place.workspace("plain", &["web"], "");
    assert_eq!(
        ask(&runs, &none),
        None,
        "no unit reads a secret, so the file is not read"
    );
}

#[test]
fn secret_granting_names_the_unit_whose_secrets_cannot_be_planned() {
    let place = Place::new();
    let web = place.workspace("cart", &["web"], "[variables.TOKEN\n");

    let unrunnable = granting(&place.runs(), &web).unwrap_err();

    assert_eq!(unrunnable.unit.as_deref(), Some("auth-api"));
}

#[test]
fn a_reference_changed_after_the_question_was_printed_asks_again_at_up() {
    let place = Place::new();
    let runs = place.runs();
    let old = ("TOKEN", "op://library/shelf/token");
    let new = ("TOKEN", "op://library/other/token");
    let web = place.workspace("cart", &["web"], &spec(&[old], "required"));
    let printed = ask(&runs, &web).unwrap();

    // The starmap file changes between the question and the yes, and the yes
    // writes what the question printed.
    let _changed = place.workspace("cart", &["web"], &spec(&[new], "required"));
    runs.grant_secrets(&printed).unwrap();

    assert_eq!(reads(&ask(&runs, &web).unwrap()), [new]);
}
