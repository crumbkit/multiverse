#![expect(
    clippy::disallowed_methods,
    reason = "the tests read the files and directories that they and the code under test write"
)]

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use multiverse::{Checkout, Granting, Made, Runs, Store, Workspace, WorkspaceState};

use super::{Selected, grant_with, waiting};
use crate::testing::write;

/// A unit that runs outside the sandbox.
const UNSANDBOXED: &str = "[processes.web]\nargv = [\"true\"]\n";

/// A unit that writes `target` in its checkout, inside the sandbox.
const WRITES_TARGET: &str =
    "[processes.api]\nargv = [\"true\"]\npermissions = { write = [\"target\"] }\n";

/// The unit of [`WRITES_TARGET`], which also writes `cache`.
const WRITES_TARGET_AND_CACHE: &str =
    "[processes.api]\nargv = [\"true\"]\npermissions = { write = [\"target\", \"cache\"] }\n";

/// A state directory with workspace records, each of one checkout of a
/// repository under `/nowhere`.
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

    fn store(&self) -> Store {
        Store::new(self.dir.path().join("workspaces"))
    }

    fn runs(&self) -> Runs {
        Runs::new(self.dir.path())
    }

    /// Creates the live workspace `name` of the repository `repository`,
    /// whose checkout's mxv.toml is `manifest`.
    fn workspace(&self, name: &str, repository: &str, manifest: &str) {
        let path = self.dir.path().join("mxv").join(name);
        let checkout_path = path.join(repository);
        fs::create_dir_all(&checkout_path).unwrap();
        write(checkout_path.join("mxv.toml"), manifest);
        let mut checkout = Checkout::new(
            repository.to_owned(),
            &Path::new("/nowhere").join(repository),
            checkout_path,
            name.to_owned(),
            "origin/main".to_owned(),
            Made::clone_of(PathBuf::from(format!("/nowhere/mirrors/{repository}.git"))),
        );
        checkout.commit = Some("0".repeat(40));
        let mut workspace = Workspace::new(name.parse().unwrap(), path, vec![checkout]);
        let store = self.store();
        store.create(&mut workspace).unwrap();
        store.advance(&mut workspace, WorkspaceState::Live).unwrap();
    }

    /// Rewrites the mxv.toml of the workspace `name`'s checkout
    /// `repository`.
    fn rewrite(&self, name: &str, repository: &str, manifest: &str) {
        write(
            self.dir
                .path()
                .join("mxv")
                .join(name)
                .join(repository)
                .join("mxv.toml"),
            manifest,
        );
    }

    /// Rewrites the record of `name` as an earlier mxv wrote it, without a
    /// stable id.
    fn without_id(&self, name: &str) {
        let path = self.store().path(&name.parse().unwrap());
        let mut record: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        record.as_object_mut().unwrap().remove("id");
        record["version"] = 2.into();
        write(&path, record.to_string());
    }

    /// Returns the grant files that phase holds.
    fn grant_files(&self) -> Vec<PathBuf> {
        let Ok(entries) = fs::read_dir(self.dir.path().join("phase/grants")) else {
            return Vec::new();
        };
        let mut files: Vec<PathBuf> = entries
            .map(|entry| entry.unwrap().path())
            .filter(|path| {
                path.extension()
                    .is_some_and(|extension| extension == "json")
            })
            .collect();
        files.sort();
        files
    }

    /// Reports whether `mxv up` of the workspace `name` would start
    /// without asking a person.
    fn covered(&self, name: &str) -> bool {
        let store = self.store();
        let workspace = store.read(&name.parse().unwrap()).unwrap().unwrap();
        let manifest = workspace.manifest().unwrap().unwrap();
        let id = workspace.id.clone().unwrap();
        matches!(
            self.runs()
                .granting(&id, &workspace, &manifest, &[])
                .unwrap(),
            Granting::Covered
        )
    }

    /// Runs `mxv grant --all` with `can_answer` and `reply`, and returns
    /// the code of its failure, or `None`, with what it wrote to the
    /// person.
    fn grant_all(&self, can_answer: bool, reply: &str) -> (Option<String>, String) {
        self.grant(&Selected::All, can_answer, reply, &self.runs())
    }

    fn grant(
        &self,
        selected: &Selected,
        can_answer: bool,
        reply: &str,
        runs: &Runs,
    ) -> (Option<String>, String) {
        let mut prompt = Vec::new();
        let granted = grant_with(
            &mut prompt,
            &mut reply.as_bytes(),
            can_answer,
            runs,
            &self.store(),
            selected,
        );
        (
            granted
                .err()
                .map(|error| error.failure().code().as_str().to_owned()),
            String::from_utf8(prompt).unwrap(),
        )
    }
}

#[test]
fn grant_without_a_terminal_refuses_names_the_waiting_repositories_and_writes_nothing() {
    let place = Place::new();
    place.workspace("shop", "web", UNSANDBOXED);
    place.workspace("mail", "mail", UNSANDBOXED);
    let mut prompt = Vec::new();

    let refused = grant_with(
        &mut prompt,
        &mut "y\n".as_bytes(),
        false,
        &place.runs(),
        &place.store(),
        &Selected::All,
    )
    .unwrap_err();

    let failure = refused.failure();
    assert_eq!(failure.code().as_str(), "mxv::permissions::not_granted");
    let message = failure.to_string();
    assert!(
        message.contains("only a person at a terminal can grant permissions")
            && message.contains("mail, web"),
        "{message}"
    );
    assert!(prompt.is_empty(), "{}", String::from_utf8_lossy(&prompt));
    assert!(place.grant_files().is_empty());
}

#[test]
fn one_yes_grants_every_listed_repository_and_each_up_then_asks_nothing() {
    let place = Place::new();
    place.workspace("shop", "web", UNSANDBOXED);
    place.workspace("search", "search", WRITES_TARGET);
    place.workspace("mail", "mail", UNSANDBOXED);

    let (code, prompt) = place.grant_all(true, "y\n");

    assert_eq!(code, None, "{prompt}");
    assert!(
        prompt.contains("These 3 repositories ask for these permissions:"),
        "{prompt}"
    );
    assert!(
        prompt.contains("2 units would run outside the sandbox."),
        "{prompt}"
    );
    assert!(prompt.ends_with("Grant all of them? [y/N] "), "{prompt}");
    assert_eq!(place.grant_files().len(), 3);
    for name in ["shop", "search", "mail"] {
        assert!(place.covered(name), "{name}");
    }
}

#[test]
fn a_no_answer_writes_no_grant_for_any_listed_repository() {
    let place = Place::new();
    place.workspace("shop", "web", UNSANDBOXED);
    place.workspace("mail", "mail", UNSANDBOXED);

    let (code, prompt) = place.grant_all(true, "n\n");

    assert_eq!(code.as_deref(), Some("mxv::permissions::not_granted"));
    assert!(prompt.ends_with("Granted nothing.\n"), "{prompt}");
    assert!(place.grant_files().is_empty());
}

#[test]
fn a_repository_created_after_the_yes_is_not_granted() {
    let place = Place::new();
    place.workspace("shop", "web", UNSANDBOXED);
    let (code, _) = place.grant_all(true, "y\n");
    assert_eq!(code, None);

    place.workspace("later", "later", UNSANDBOXED);

    assert!(place.covered("shop"));
    assert!(!place.covered("later"));
}

#[test]
fn two_workspaces_of_one_repository_appear_once_and_share_the_written_grant() {
    let place = Place::new();
    place.workspace("shop", "web", UNSANDBOXED);
    place.workspace("shop-2", "web", WRITES_TARGET);

    let (code, prompt) = place.grant_all(true, "y\n");

    assert_eq!(code, None, "{prompt}");
    assert!(
        prompt.contains("This repository asks for these permissions:"),
        "{prompt}"
    );
    assert_eq!(prompt.matches("web (/nowhere/web)").count(), 1, "{prompt}");
    assert!(prompt.contains("for shop and shop-2"), "{prompt}");
    assert_eq!(place.grant_files().len(), 1);
    assert!(place.covered("shop"));
    assert!(place.covered("shop-2"));
}

#[test]
fn a_unit_that_asks_for_a_superset_after_the_yes_asks_again() {
    let place = Place::new();
    place.workspace("search", "search", WRITES_TARGET);
    let (code, _) = place.grant_all(true, "y\n");
    assert_eq!(code, None);

    place.rewrite("search", "search", WRITES_TARGET_AND_CACHE);

    assert!(!place.covered("search"));
    let listed = waiting(&place.runs(), &place.store(), &Selected::All, false).unwrap();
    assert_eq!(
        listed.sentences(),
        ["api, more than it was granted, asks to write to cache in its checkout"]
    );
}

#[test]
fn a_unit_that_asks_for_the_same_set_or_less_starts_without_asking() {
    let place = Place::new();
    place.workspace("search", "search", WRITES_TARGET_AND_CACHE);
    let (code, _) = place.grant_all(true, "y\n");
    assert_eq!(code, None);

    place.rewrite("search", "search", WRITES_TARGET);

    assert!(place.covered("search"));
    let (code, prompt) = place.grant_all(true, "y\n");
    assert_eq!(code, None);
    assert_eq!(prompt, "", "nothing waits, so nothing is asked");
}

#[test]
fn naming_workspaces_lists_only_their_repositories() {
    let place = Place::new();
    place.workspace("shop", "web", UNSANDBOXED);
    place.workspace("mail", "mail", UNSANDBOXED);

    let (code, prompt) = place.grant(
        &Selected::Named(vec!["shop".parse().unwrap()]),
        true,
        "y\n",
        &place.runs(),
    );

    assert_eq!(code, None, "{prompt}");
    assert!(!prompt.contains("mail"), "{prompt}");
    assert!(place.covered("shop"));
    assert!(!place.covered("mail"));
}

#[test]
fn grant_saves_each_missing_stable_id_before_it_asks_and_writes_no_grant_on_no() {
    let place = Place::new();
    place.workspace("shop", "web", UNSANDBOXED);
    place.without_id("shop");

    let (code, prompt) = place.grant_all(true, "n\n");

    assert_eq!(code.as_deref(), Some("mxv::permissions::not_granted"));
    assert!(prompt.contains("web (/nowhere/web)"), "{prompt}");
    let saved = place
        .store()
        .read(&"shop".parse().unwrap())
        .unwrap()
        .unwrap();
    assert!(saved.id.is_some());
    assert!(place.grant_files().is_empty());
}

#[test]
fn a_listing_skips_a_workspace_without_a_stable_id_and_writes_nothing() {
    let place = Place::new();
    place.workspace("shop", "web", UNSANDBOXED);
    place.without_id("shop");
    let before = fs::read(place.store().path(&"shop".parse().unwrap())).unwrap();

    let listed = waiting(&place.runs(), &place.store(), &Selected::All, false).unwrap();

    assert!(listed.sentences().is_empty());
    assert_eq!(listed.skipped_names(), ["shop"]);
    let after = fs::read(place.store().path(&"shop".parse().unwrap())).unwrap();
    assert_eq!(before, after);
}

#[test]
fn a_workspace_whose_manifest_cannot_be_read_is_skipped_with_its_reason_and_the_others_are_granted()
{
    let place = Place::new();
    place.workspace("broken", "broken", "[processes.api\n");
    place.workspace("shop", "web", UNSANDBOXED);

    let (code, prompt) = place.grant_all(true, "y\n");

    assert_eq!(code, None, "{prompt}");
    assert!(prompt.contains("Skipped broken:"), "{prompt}");
    assert!(place.covered("shop"));
}

#[test]
fn a_busy_scope_stops_the_batch_and_names_the_scopes_left() {
    let place = Place::new();
    place.workspace("mail", "mail", UNSANDBOXED);
    place.workspace("shop", "web", UNSANDBOXED);
    // The grant of web, the second repository in name order, is held.
    let runs = place.runs();
    let shop = place
        .store()
        .read(&"shop".parse().unwrap())
        .unwrap()
        .unwrap();
    let manifest = shop.manifest().unwrap().unwrap();
    let Granting::Asks(ask) = runs
        .granting(shop.id.as_ref().unwrap(), &shop, &manifest, &[])
        .unwrap()
    else {
        panic!("web asks for nothing");
    };
    runs.grant(&ask).unwrap();
    let lock = place
        .grant_files()
        .into_iter()
        .next()
        .unwrap()
        .with_extension("lock");
    fs::remove_file(lock.with_extension("json")).unwrap();
    let held = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&lock)
        .unwrap();
    held.lock().unwrap();

    let mut prompt = Vec::new();
    let refused = grant_with(
        &mut prompt,
        &mut "y\n".as_bytes(),
        true,
        &runs.with_lock_wait(Duration::from_millis(20)),
        &place.store(),
        &Selected::All,
    )
    .unwrap_err();
    drop(held);

    let failure = refused.failure();
    assert_eq!(failure.code().as_str(), "mxv::grants::busy");
    let message = failure.to_string();
    assert!(
        message.contains("granted mail") && message.contains("not web"),
        "{message}"
    );
    assert!(place.covered("mail"));
    assert!(!place.covered("shop"));
}
