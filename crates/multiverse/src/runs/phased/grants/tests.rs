//! Tests of the secret grant that many workspaces of many repositories
//! receive at one yes, and of its revoke.

use std::fs;
use std::path::{Path, PathBuf};

use phase::WorkspaceId;

use super::GrantRepository;
use crate::manifest::Manifest;
use crate::record::{Checkout, Workspace};
use crate::runs::{Runs, SecretAsk};
use crate::testing::{unmade_clone, write};

/// A unit that reads its starmap file.
const API: &str = "[processes.api]\nargv = [\"true\"]\n";

/// A starmap file with one secret, whose reference is made up.
const SECRET_SPEC: &str = "[variables.TOKEN]\npurpose = \"One.\"\ntype = \"string\"\nunset = \"required\"\nshow = \"withheld\"\nsource = \"secret\"\nbind = { one-password = \"op://library/shelf/token\" }\n";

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
    /// repository at `/nowhere/<repository>` and holds [`SECRET_SPEC`].
    fn workspace(&self, name: &str, repository: &str) -> Workspace {
        let path = self.dir.path().join(name);
        fs::create_dir_all(path.join(repository)).unwrap();
        write(path.join(repository).join("starmap.toml"), SECRET_SPEC);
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
                write(path.join(folder).join("starmap.toml"), SECRET_SPEC);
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

/// Returns the one ask of `asks`, or `None` when it is empty.
fn only<T: std::fmt::Debug>(mut asks: Vec<T>) -> Option<T> {
    assert!(asks.len() < 2, "{asks:?}");
    asks.pop()
}

/// Returns the secrets that `workspace`'s `manifest` asks for beyond its
/// repository's secret grant, or `None` when the grant covers them.
fn secrets(runs: &Runs, workspace: &Workspace, manifest: &str) -> Option<SecretAsk> {
    let manifest = Manifest::parse(manifest, Path::new("mxv.toml")).unwrap();
    let id = WorkspaceId::mint().unwrap();
    let asked = runs.secret_granting(&id, workspace, &manifest, &[]);
    only(asked.unwrap().asks)
}

/// Returns the first repository of `workspace`.
fn repository_of(workspace: &Workspace) -> GrantRepository {
    GrantRepository::of(workspace).remove(0)
}

#[test]
fn a_grant_that_stops_after_some_repositories_asks_only_for_the_rest() {
    let place = Place::new();
    let runs = place.runs();
    let web = place.workspace("shop", "web");
    let mail = place.workspace("mail", "mail");
    let first_secrets = secrets(&runs, &web, API).unwrap();
    let _second_secrets = secrets(&runs, &mail, API).unwrap();

    // The batch wrote the grant of the first repository and stopped.
    runs.grant_secrets(&first_secrets).unwrap();

    assert_eq!(secrets(&runs, &web, API), None);
    assert!(secrets(&runs, &mail, API).is_some());
}

#[test]
fn revoke_removes_the_grant_of_the_workspaces_repository_and_granting_asks_again() {
    let place = Place::new();
    let runs = place.runs();
    let web = place.workspace("shop", "web");
    runs.grant_secrets(&secrets(&runs, &web, API).unwrap())
        .unwrap();
    let repository = repository_of(&web);
    assert_eq!(repository.repository(), "web");
    assert!(runs.held(&repository).secrets);

    let revoked = runs.revoke(&repository).unwrap();

    assert!(revoked.secrets);
    assert!(!runs.held(&repository).secrets);
    assert!(secrets(&runs, &web, API).is_some());
}

#[test]
fn revoke_of_one_repository_leaves_another_repositorys_grant() {
    let place = Place::new();
    let runs = place.runs();
    let web = place.workspace("shop", "web");
    let mail = place.workspace("mail", "mail");
    runs.grant_secrets(&secrets(&runs, &web, API).unwrap())
        .unwrap();
    runs.grant_secrets(&secrets(&runs, &mail, API).unwrap())
        .unwrap();

    runs.revoke(&repository_of(&web)).unwrap();

    assert!(secrets(&runs, &web, API).is_some());
    assert_eq!(secrets(&runs, &mail, API), None);
}

#[test]
fn a_one_checkout_workspace_in_another_folder_keeps_its_grant() {
    let place = Place::new();
    let runs = place.runs();
    let first = place.workspace_of("first", &[("x", "x")]);
    let second = place.workspace_of("second", &[("x", "renamed")]);
    runs.grant_secrets(&secrets(&runs, &first, API).unwrap())
        .unwrap();

    assert_eq!(secrets(&runs, &second, API), None);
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
    let read = phase::SecretRead::new("TOKEN", "1password", "op://library/shelf/token");
    let reads = std::collections::BTreeMap::from([(
        "auth-api".parse().unwrap(),
        phase::SecretRequest::from(vec![read]),
    )]);
    phase::Phase::new(place.dir.path().join("phase"))
        .grant_secrets(&before, &reads, crate::clock::wall_now())
        .unwrap();
    let repository = repository_of(&workspace);
    assert!(runs.held(&repository).secrets);

    let revoked = runs.revoke(&repository).unwrap();

    assert!(revoked.secrets);
    assert!(!runs.held(&repository).secrets);
    assert!(
        phase::Phase::new(place.dir.path().join("phase"))
            .secrets_granted(&before)
            .unwrap()
            .is_none()
    );
}
