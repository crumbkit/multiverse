//! Tests of the grant that many workspaces of many repositories receive at
//! one yes, and of its revoke.

use std::fs;
use std::path::{Path, PathBuf};

use phase::WorkspaceId;

use super::{GrantRepository, Granting, PermissionAsk};
use crate::manifest::Manifest;
use crate::needs::Holder;
use crate::record::{Checkout, Workspace};
use crate::runs::{Runs, SecretAsk};
use crate::testing::unmade_clone;

/// A unit that runs outside the sandbox.
const UNSANDBOXED: &str = "[processes.api]\nargv = [\"true\"]\n";

/// A unit that writes `out` in its checkout, inside the sandbox.
const WRITES_OUT: &str =
    "[processes.worker]\nargv = [\"true\"]\npermissions = { write = [\"out\"] }\n";

/// The unit of [`WRITES_OUT`], which also writes `cache`.
const WRITES_OUT_AND_CACHE: &str =
    "[processes.worker]\nargv = [\"true\"]\npermissions = { write = [\"out\", \"cache\"] }\n";

/// The unit of [`WRITES_OUT`] with no write path.
const WRITES_NOTHING: &str = "[processes.worker]\nargv = [\"true\"]\npermissions = {}\n";

/// The units of a merged manifest of a workspace with the checkouts `auth`
/// and `web`, whose unit `api` runs outside the sandbox. [`ask_from`] names
/// the checkout folder whose file declares it.
const AUTH_API_UNSANDBOXED: &str = "[processes.auth-api]\nargv = [\"true\"]\n";

/// A state directory and the workspaces whose grants the tests compare.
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

    /// Returns the workspace `name`, whose one checkout comes from the
    /// repository at `/nowhere/<repository>`.
    fn workspace(&self, name: &str, repository: &str) -> Workspace {
        let path = self.dir.path().join(name);
        fs::create_dir_all(path.join(repository)).unwrap();
        let checkout = Checkout::new(
            repository.to_owned(),
            &Path::new("/nowhere").join(repository),
            path.join(repository),
            name.to_owned(),
            "origin/main".to_owned(),
            unmade_clone(),
        );
        Workspace::new(name.parse().unwrap(), path, vec![checkout])
    }

    /// Returns the workspace `name`, with a checkout of the repository at
    /// `/nowhere/<repository>` in the folder `folder` for each pair of
    /// `checkouts`, in order.
    fn workspace_of(&self, name: &str, checkouts: &[(&str, &str)]) -> Workspace {
        let path = self.dir.path().join(name);
        let checkouts = checkouts
            .iter()
            .map(|(repository, folder)| {
                fs::create_dir_all(path.join(folder)).unwrap();
                Checkout::new(
                    (*folder).to_owned(),
                    &Path::new("/nowhere").join(repository),
                    path.join(folder),
                    name.to_owned(),
                    "origin/main".to_owned(),
                    unmade_clone(),
                )
            })
            .collect();
        Workspace::new(name.parse().unwrap(), path, checkouts)
    }
}

/// Returns what `workspace`'s `manifest` asks for beyond its repository's
/// grant, or `None` when the grant covers it.
fn ask(runs: &Runs, workspace: &Workspace, manifest: &str) -> Option<PermissionAsk> {
    let manifest = Manifest::parse(manifest, Path::new("mxv.toml")).unwrap();
    let id = WorkspaceId::mint().unwrap();
    match runs.granting(&id, workspace, &manifest, &[]).unwrap() {
        Granting::Covered => None,
        Granting::Asks(ask) => Some(ask),
        other @ (Granting::UnknownProcess(_) | Granting::Unrunnable(_)) => panic!("{other:?}"),
    }
}

/// A starmap file with one secret, whose reference is made up.
const SECRET_SPEC: &str = "[variables.TOKEN]\npurpose = \"One.\"\ntype = \"string\"\nunset = \"required\"\nshow = \"withheld\"\nsource = \"secret\"\nbind = { one-password = \"op://library/shelf/token\" }\n";

/// Returns the secrets that `workspace`'s `manifest` asks for beyond its
/// repository's secret grant, or `None` when the grant covers them.
fn secrets(runs: &Runs, workspace: &Workspace, manifest: &str) -> Option<SecretAsk> {
    let manifest = Manifest::parse(manifest, Path::new("mxv.toml")).unwrap();
    let id = WorkspaceId::mint().unwrap();
    let asked = runs.secret_granting(&id, workspace, &manifest, &[]);
    asked.unwrap().unwrap()
}

/// Returns what the units of `manifest` ask of `workspace`, as [`ask`]
/// does, with each unit declared by the `mxv.toml` of the checkout in
/// `folder`.
fn ask_from(
    runs: &Runs,
    workspace: &Workspace,
    manifest: &str,
    folder: &str,
) -> Option<PermissionAsk> {
    let mut manifest = Manifest::parse(manifest, Path::new("mxv.toml")).unwrap();
    manifest.declared_by = manifest
        .processes
        .keys()
        .map(|name| (name.clone(), Holder::Checkout(folder.to_owned())))
        .collect();
    let id = WorkspaceId::mint().unwrap();
    match runs.granting(&id, workspace, &manifest, &[]).unwrap() {
        Granting::Covered => None,
        Granting::Asks(ask) => Some(ask),
        other @ (Granting::UnknownProcess(_) | Granting::Unrunnable(_)) => panic!("{other:?}"),
    }
}

#[test]
fn two_workspaces_of_one_repository_share_one_scope_and_merge_their_asks() {
    let place = Place::new();
    let runs = place.runs();
    let shop = place.workspace("shop", "web");
    let shop_2 = place.workspace("shop-2", "web");
    let mut first = ask(&runs, &shop, UNSANDBOXED).unwrap();
    let second = ask(&runs, &shop_2, WRITES_OUT).unwrap();
    assert_eq!(first.paths(), second.paths());

    assert!(first.merge(&second));

    let apps: Vec<String> = first
        .growth()
        .apps()
        .map(|(app, _)| app.to_string())
        .collect();
    assert_eq!(apps, ["api", "worker"]);
    runs.grant(&first).unwrap();
    assert_eq!(ask(&runs, &shop, UNSANDBOXED), None);
    assert_eq!(ask(&runs, &shop_2, WRITES_OUT), None);
}

#[test]
fn the_ask_of_another_repository_is_not_merged() {
    let place = Place::new();
    let runs = place.runs();
    let mut web = ask(&runs, &place.workspace("shop", "web"), UNSANDBOXED).unwrap();
    let mail = ask(&runs, &place.workspace("mail", "mail"), WRITES_OUT).unwrap();
    let before = web.clone();

    assert!(!web.merge(&mail));

    assert_eq!(web, before);
}

#[test]
fn a_unit_that_asks_for_a_superset_after_the_yes_asks_again() {
    let place = Place::new();
    let runs = place.runs();
    let search = place.workspace("search", "search");
    runs.grant(&ask(&runs, &search, WRITES_OUT).unwrap())
        .unwrap();

    let again = ask(&runs, &search, WRITES_OUT_AND_CACHE).unwrap();

    assert_eq!(
        again.growth().sentences(),
        ["worker, more than it was granted, asks to write to \"cache\" in its checkout"]
    );
}

#[test]
fn a_unit_that_asks_for_the_same_set_or_less_starts_without_asking() {
    let place = Place::new();
    let runs = place.runs();
    let search = place.workspace("search", "search");
    runs.grant(&ask(&runs, &search, WRITES_OUT).unwrap())
        .unwrap();

    assert_eq!(ask(&runs, &search, WRITES_OUT), None);
    assert_eq!(ask(&runs, &search, WRITES_NOTHING), None);
}

#[test]
fn a_unit_widened_after_the_question_was_printed_asks_again_at_up() {
    let place = Place::new();
    let runs = place.runs();
    let search = place.workspace("search", "search");
    let printed = ask(&runs, &search, WRITES_OUT).unwrap();

    // The manifest widens between the question and the yes, and the yes
    // writes what the question printed.
    runs.grant(&printed).unwrap();

    let at_up = ask(&runs, &search, WRITES_OUT_AND_CACHE).unwrap();
    assert_eq!(
        at_up.growth().sentences(),
        ["worker, more than it was granted, asks to write to \"cache\" in its checkout"]
    );
}

#[test]
fn a_grant_that_stops_after_some_repositories_asks_only_for_the_rest() {
    let place = Place::new();
    let runs = place.runs();
    let web = place.workspace("shop", "web");
    let mail = place.workspace("mail", "mail");
    for workspace in [&web, &mail] {
        let file = workspace.checkouts[0].path.join("starmap.toml");
        crate::testing::write(file, SECRET_SPEC);
    }
    let first = ask(&runs, &web, UNSANDBOXED).unwrap();
    let first_secrets = secrets(&runs, &web, UNSANDBOXED).unwrap();
    let _second = ask(&runs, &mail, UNSANDBOXED).unwrap();
    let _second_secrets = secrets(&runs, &mail, UNSANDBOXED).unwrap();

    // The batch wrote both grants of the first repository and stopped.
    runs.grant(&first).unwrap();
    runs.grant_secrets(&first_secrets).unwrap();

    assert_eq!(ask(&runs, &web, UNSANDBOXED), None);
    assert_eq!(secrets(&runs, &web, UNSANDBOXED), None);
    assert!(ask(&runs, &mail, UNSANDBOXED).is_some());
    assert!(secrets(&runs, &mail, UNSANDBOXED).is_some());
}

#[test]
fn revoke_removes_the_grant_of_the_workspaces_repository_and_granting_asks_again() {
    let place = Place::new();
    let runs = place.runs();
    let web = place.workspace("shop", "web");
    runs.grant(&ask(&runs, &web, UNSANDBOXED).unwrap()).unwrap();
    let repository = GrantRepository::of(&web).unwrap();
    assert_eq!(repository.repository(), "web");

    let revoked = runs.revoke(&repository).unwrap();

    assert!(revoked.permissions);
    assert!(ask(&runs, &web, UNSANDBOXED).is_some());
}

#[test]
fn revoke_of_one_repository_leaves_another_repositorys_grant() {
    let place = Place::new();
    let runs = place.runs();
    let web = place.workspace("shop", "web");
    let mail = place.workspace("mail", "mail");
    runs.grant(&ask(&runs, &web, UNSANDBOXED).unwrap()).unwrap();
    runs.grant(&ask(&runs, &mail, UNSANDBOXED).unwrap())
        .unwrap();

    runs.revoke(&GrantRepository::of(&web).unwrap()).unwrap();

    assert!(ask(&runs, &web, UNSANDBOXED).is_some());
    assert_eq!(ask(&runs, &mail, UNSANDBOXED), None);
}

#[test]
fn a_workspace_whose_checkouts_sit_in_other_folders_asks_again() {
    let place = Place::new();
    let runs = place.runs();
    let first = place.workspace_of("first", &[("x", "auth"), ("y", "web")]);
    let second = place.workspace_of("second", &[("x", "web"), ("y", "auth")]);
    runs.grant(&ask_from(&runs, &first, AUTH_API_UNSANDBOXED, "auth").unwrap())
        .unwrap();
    assert_eq!(ask_from(&runs, &first, AUTH_API_UNSANDBOXED, "auth"), None);

    let again = ask_from(&runs, &second, AUTH_API_UNSANDBOXED, "auth");

    assert!(
        again.is_some(),
        "the second workspace found the first's grant"
    );
}

#[test]
fn two_workspaces_of_the_same_repositories_in_the_same_folders_share_one_grant() {
    let place = Place::new();
    let runs = place.runs();
    let first = place.workspace_of("first", &[("x", "auth"), ("y", "web")]);
    let second = place.workspace_of("second", &[("y", "web"), ("x", "auth")]);
    runs.grant(&ask_from(&runs, &first, AUTH_API_UNSANDBOXED, "auth").unwrap())
        .unwrap();

    assert_eq!(ask_from(&runs, &second, AUTH_API_UNSANDBOXED, "auth"), None);
}

#[test]
fn a_grant_entry_covers_a_unit_only_from_the_checkout_it_names() {
    let place = Place::new();
    let runs = place.runs();
    let workspace = place.workspace_of("first", &[("x", "auth"), ("y", "web")]);
    runs.grant(&ask_from(&runs, &workspace, AUTH_API_UNSANDBOXED, "auth").unwrap())
        .unwrap();

    let from_web = ask_from(&runs, &workspace, AUTH_API_UNSANDBOXED, "web");
    let from_nowhere = ask(&runs, &workspace, AUTH_API_UNSANDBOXED);

    assert!(from_web.is_some());
    assert!(from_nowhere.is_some());
    assert_eq!(
        ask_from(&runs, &workspace, AUTH_API_UNSANDBOXED, "auth"),
        None
    );
}

#[test]
fn a_one_checkout_workspace_in_another_folder_keeps_its_grant() {
    let place = Place::new();
    let runs = place.runs();
    let first = place.workspace_of("first", &[("x", "x")]);
    let second = place.workspace_of("second", &[("x", "renamed")]);
    runs.grant(&ask(&runs, &first, UNSANDBOXED).unwrap())
        .unwrap();

    assert_eq!(ask(&runs, &second, UNSANDBOXED), None);
}

#[test]
fn revoke_of_a_workspace_of_several_checkouts_removes_the_grant_written_before_folders_were_recorded()
 {
    let place = Place::new();
    let runs = place.runs();
    let workspace = place.workspace_of("first", &[("x", "auth"), ("y", "web")]);
    let before = phase::GrantScope::new(
        "x-y",
        [PathBuf::from("/nowhere/x"), PathBuf::from("/nowhere/y")],
    );
    let growth = phase::Grants::default().growth(&std::collections::BTreeMap::from([(
        "auth-api".parse().unwrap(),
        phase::GrantRequest::from(phase::Grant::Unsandboxed),
    )]));
    phase::Phase::new(place.dir.path().join("phase"))
        .grant(&before, &growth)
        .unwrap();
    let repository = GrantRepository::of(&workspace).unwrap();
    assert!(runs.holds(&repository));

    let revoked = runs.revoke(&repository).unwrap();

    assert!(revoked.permissions);
    assert!(!runs.holds(&repository));
    assert!(
        phase::Phase::new(place.dir.path().join("phase"))
            .granted(&before)
            .unwrap()
            .is_none()
    );
}
