#![expect(
    clippy::disallowed_methods,
    reason = "the tests read the files and directories that they and the code under test write"
)]

use crate::question::Question;
use crate::question::ending::Screen;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use multiverse::{Checkout, Granting, Made, Runs, Store, Workspace, WorkspaceName, WorkspaceState};

use super::revoke::revoke_with;
use super::skipped::Skipped;
use super::{GrantList, Selected, batch_question, grant_with, question, waiting};
use crate::testing::{Answers, write};

/// A unit that runs outside the sandbox.
pub(super) const UNSANDBOXED: &str = "[processes.web]\nargv = [\"true\"]\n";

/// A unit that writes `target` in its checkout, inside the sandbox.
const WRITES_TARGET: &str =
    "[processes.api]\nargv = [\"true\"]\npermissions = { write = [\"target\"] }\n";

/// The unit of [`WRITES_TARGET`], which also writes `cache`.
const WRITES_TARGET_AND_CACHE: &str =
    "[processes.api]\nargv = [\"true\"]\npermissions = { write = [\"target\", \"cache\"] }\n";

/// A state directory with workspace records, each of one checkout of a
/// repository under `/nowhere`.
pub(super) struct Place {
    /// The temporary directory.
    pub(super) dir: tempfile::TempDir,
}

impl Place {
    pub(super) fn new() -> Self {
        Self {
            dir: tempfile::tempdir().unwrap(),
        }
    }

    pub(super) fn store(&self) -> Store {
        Store::new(self.dir.path().join("workspaces"))
    }

    pub(super) fn runs(&self) -> Runs {
        Runs::new(self.dir.path())
    }

    /// Creates the live workspace `name` of the repository `repository`,
    /// whose checkout's mxv.toml is `manifest`.
    pub(super) fn workspace(&self, name: &str, repository: &str, manifest: &str) {
        self.workspace_at(name, repository, repository, manifest);
    }

    /// Creates the live workspace `name` whose checkout `repository` has
    /// the source directory `/nowhere/<folder>`, which names the
    /// repository that its grant belongs to.
    fn workspace_at(&self, name: &str, repository: &str, folder: &str, manifest: &str) {
        self.workspace_of(name, &[(repository, folder, manifest)]);
    }

    /// Creates the live workspace `name` with a checkout for each of
    /// `checkouts`: its folder, the folder below `/nowhere` that is its source
    /// directory, and its mxv.toml.
    pub(super) fn workspace_of(&self, name: &str, checkouts: &[(&str, &str, &str)]) {
        let path = self.dir.path().join("mxv").join(name);
        let checkouts = checkouts
            .iter()
            .map(|(repository, folder, manifest)| {
                let checkout_path = path.join(repository);
                fs::create_dir_all(&checkout_path).unwrap();
                write(checkout_path.join("mxv.toml"), manifest);
                let mut checkout = Checkout::new(
                    (*repository).to_owned(),
                    &Path::new("/nowhere").join(folder),
                    checkout_path,
                    name.to_owned(),
                    "origin/main".to_owned(),
                    Made::clone_of(PathBuf::from(format!("/nowhere/mirrors/{repository}.git"))),
                );
                checkout.commit = Some("0".repeat(40));
                checkout
            })
            .collect();
        let mut workspace = Workspace::new(name.parse().unwrap(), path, checkouts);
        let store = self.store();
        store.create(&mut workspace).unwrap();
        store.advance(&mut workspace, WorkspaceState::Live).unwrap();
    }

    /// Rewrites the mxv.toml of the workspace `name`'s checkout
    /// `repository`.
    pub(super) fn rewrite(&self, name: &str, repository: &str, manifest: &str) {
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
    pub(super) fn without_id(&self, name: &str) {
        let path = self.store().path(&name.parse().unwrap());
        let mut record: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        record.as_object_mut().unwrap().remove("id");
        record["version"] = 2.into();
        write(&path, record.to_string());
    }

    /// Returns the grant files that phase holds.
    pub(super) fn grant_files(&self) -> Vec<PathBuf> {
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
    pub(super) fn covered(&self, name: &str) -> bool {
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
    pub(super) fn grant_all(&self, can_answer: bool, reply: &str) -> (Option<String>, String) {
        self.grant(&Selected::All, can_answer, reply, &self.runs())
    }

    /// Revokes the grants of the workspaces `names`, answering yes, and
    /// returns how many times it asked, with the code of its failure, or
    /// `None`.
    fn revoke(&self, names: &[&str], runs: &Runs) -> (usize, Option<String>) {
        let mut asked = 0;
        let names: Vec<WorkspaceName> = names.iter().map(|name| name.parse().unwrap()).collect();
        let revoked = revoke_with(
            &mut |_| {
                asked += 1;
                Ok(())
            },
            runs,
            &self.store(),
            &names,
        );
        (
            asked,
            revoked
                .err()
                .map(|error| error.failure().code().as_str().to_owned()),
        )
    }

    /// Holds the lock of the permission grant file whose name starts with
    /// `repository`, which a grant wrote, and returns the open file.
    fn hold(&self, repository: &str) -> fs::File {
        let lock = self
            .grant_files()
            .into_iter()
            .find(|path| {
                path.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with(&format!("{repository}-"))
            })
            .unwrap()
            .with_extension("lock");
        let held = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&lock)
            .unwrap();
        held.lock().unwrap();
        held
    }

    pub(super) fn grant(
        &self,
        selected: &Selected,
        can_answer: bool,
        reply: &str,
        runs: &Runs,
    ) -> (Option<String>, String) {
        let mut person = Answers::new(reply);
        let mut prompt = Vec::new();
        let granted = grant_with(
            &mut |text| person.ask(text),
            Screen::TESTED,
            &mut prompt,
            can_answer,
            runs,
            &self.store(),
            selected,
        );
        (
            granted
                .err()
                .map(|error| error.failure().code().as_str().to_owned()),
            person.shown() + &String::from_utf8(prompt).unwrap(),
        )
    }
}

/// Returns what a person who types `d` at `question` reads.
fn detailed(question: Question) -> String {
    question.detailed.unwrap()
}

#[test]
fn grant_without_a_terminal_refuses_names_the_waiting_repositories_and_writes_nothing() {
    let place = Place::new();
    place.workspace("shop", "web", UNSANDBOXED);
    place.workspace("mail", "mail", UNSANDBOXED);
    let mut prompt = Vec::new();

    let refused = grant_with(
        &mut |text| Answers::new("y\n").ask(text),
        Screen::TESTED,
        &mut prompt,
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
            && message.contains("\"mail\", \"web\""),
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
        prompt.starts_with("3 repositories ask for access that leaves their workspaces:\n\n  \"mail\", for mail\n    web would run outside the sandbox, with everything your account can reach\n  \"search\", for search\n    api writes \"target\", which git could not check\n  \"web\", for shop\n"),
        "{prompt}"
    );
    assert!(prompt.ends_with("\n\nA yes covers every workspace that contains one of these repositories, later\nones too.\nType d for details.\nGrant all of this? [y/N] "), "{prompt}");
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
        prompt.starts_with("\"web\" asks for access that leaves its workspace:\n\n  web would run outside the sandbox, with everything your account can reach\n  api writes \"target\", which git could not check\n\nA yes covers every workspace that contains \"web\", later ones too.\nType d for details.\nGrant this? [y/N] "),
        "{prompt}"
    );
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
        ["api, more than it was granted, asks to write to \"cache\" in its checkout"]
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
    assert!(prompt.starts_with("\"web\" asks for "), "{prompt}");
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
    let Granting::Asks(asks) = runs
        .granting(shop.id.as_ref().unwrap(), &shop, &manifest, &[])
        .unwrap()
    else {
        panic!("web asks for nothing");
    };
    runs.grant(&asks[0]).unwrap();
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
        &mut |text| Answers::new("y\n").ask(text),
        Screen::TESTED,
        &mut prompt,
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
        message.contains("granted \"mail\"") && message.contains("not \"web\""),
        "{message}"
    );
    assert!(place.covered("mail"));
    assert!(!place.covered("shop"));
}

#[test]
fn grant_with_nothing_waiting_reports_that_it_granted_nothing() {
    let place = Place::new();
    place.workspace("shop", "web", UNSANDBOXED);
    place.without_id("shop");

    let listed = grant_with(
        &mut |text| Answers::new("").ask(text),
        Screen::TESTED,
        &mut Vec::new(),
        false,
        &place.runs(),
        &place.store(),
        &Selected::All,
    )
    .unwrap();

    assert!(!listed.value().granted);
    assert!(listed.value().repositories.is_empty());
}

#[test]
fn grant_that_writes_every_listed_repository_reports_that_it_granted_them() {
    let place = Place::new();
    place.workspace("shop", "web", UNSANDBOXED);

    let listed = grant_with(
        &mut |text| Answers::new("y\n").ask(text),
        Screen::TESTED,
        &mut Vec::new(),
        true,
        &place.runs(),
        &place.store(),
        &Selected::All,
    )
    .unwrap();

    assert!(listed.value().granted);
    assert_eq!(listed.value().repositories.len(), 1);
}

#[test]
fn the_listing_names_the_workspaces_of_each_repository_beside_its_name() {
    let place = Place::new();
    place.workspace("search", "search", WRITES_TARGET);
    place.workspace("shop", "web", UNSANDBOXED);
    place.workspace("shop-2", "web", UNSANDBOXED);
    let listed = waiting(&place.runs(), &place.store(), &Selected::All, false).unwrap();

    let text = GrantList::new(listed, false, &Selected::All).to_string();

    assert!(
        text.contains(
            "  \"search\", workspace search\n    api writes \"target\", which git could not check\n"
        ),
        "{text}"
    );
    assert!(
        text.contains("  \"web\", workspaces shop, shop-2\n    web would run outside the sandbox, with everything your account can reach\n"),
        "{text}"
    );
}

#[test]
fn the_questions_print_an_escape_sequence_in_a_repository_folder_and_a_skip_reason_escaped() {
    let place = Place::new();
    place.workspace_at("shop", "web", "web\u{1b}[8m", UNSANDBOXED);
    let mut listed = waiting(&place.runs(), &place.store(), &Selected::All, true).unwrap();
    listed.skipped.push(Skipped::whole(
        "mail".to_owned(),
        "its manifest says \u{1b}[2J".to_owned(),
    ));

    let one = detailed(question(Screen::TESTED, &listed.repositories));
    let batch = detailed(batch_question(Screen::TESTED, &listed));

    for text in [&one, &batch] {
        assert!(!text.contains('\u{1b}'), "{text:?}");
        assert!(
            text.contains("\"web\\u{1b}[8m\" (\"/nowhere/web\\u{1b}[8m\")"),
            "{text}"
        );
    }
    assert!(batch.contains("its manifest says \\u{1b}[2J"), "{batch}");
}

#[test]
fn the_questions_print_a_zero_width_space_in_a_repository_folder_as_its_code() {
    let place = Place::new();
    place.workspace_at("shop", "copy", "co\u{200b}py", UNSANDBOXED);
    let listed = waiting(&place.runs(), &place.store(), &Selected::All, true).unwrap();
    let one = detailed(question(Screen::TESTED, &listed.repositories));
    let batch = detailed(batch_question(Screen::TESTED, &listed));

    for text in [&one, &batch] {
        assert!(
            text.starts_with(
                "Repository \"co\\u{200b}py\" (\"/nowhere/co\\u{200b}py\"), workspace shop\n"
            ),
            "{text:?}"
        );
        assert!(
            text.contains("\n\"co\\u{200b}py\" asks for access that leaves its workspace:\n"),
            "{text:?}"
        );
    }
}

#[test]
fn the_questions_and_the_list_print_a_hostile_write_path_escaped_and_json_keeps_it() {
    let place = Place::new();
    place.workspace(
        "shop",
        "app",
        "[processes.api]\nargv = [\"true\"]\npermissions = { write = [\"co\\u200Bpy\", \"re\\u202Everse\"] }\n",
    );
    let listed = waiting(&place.runs(), &place.store(), &Selected::All, true).unwrap();
    let one = detailed(question(Screen::TESTED, &listed.repositories));
    let batch = detailed(batch_question(Screen::TESTED, &listed));
    let list = GrantList::new(listed, false, &Selected::All);

    for text in [&one, &batch, &list.to_string()] {
        for path in ["co\\u{200b}py", "re\\u{202e}verse"] {
            let line = format!("api writes \"{path}\", which is not a build folder\n");
            assert!(text.contains(&line), "{text:?}");
        }
    }
    for text in [one, batch] {
        assert!(text.contains("write to \"co\\u{200b}py\" in"), "{text:?}");
    }
    let json = serde_json::to_value(&list).unwrap();
    let asks = json["repositories"][0]["asks"][0].as_str().unwrap();
    assert!(asks.contains("write to \"co\\u{200b}py\" in"), "{asks:?}");
}

#[test]
fn the_questions_print_a_plain_repository_folder_and_skip_reason_unchanged() {
    let place = Place::new();
    place.workspace("shop", "web", UNSANDBOXED);
    let mut listed = waiting(&place.runs(), &place.store(), &Selected::All, true).unwrap();
    listed.skipped.push(Skipped::whole(
        "mail".to_owned(),
        "its manifest says \"no\"".to_owned(),
    ));

    let one = question(Screen::TESTED, &listed.repositories).text;
    let batch = batch_question(Screen::TESTED, &listed).text;

    assert!(one.starts_with("\"web\" asks for "), "{one}");
    assert!(batch.contains("\n\"web\" asks for "), "{batch}");
    assert!(batch.contains("its manifest says \"no\""), "{batch}");
}

#[test]
fn revoking_repositories_that_hold_no_grant_asks_nothing_and_revokes_nothing() {
    let place = Place::new();
    place.workspace("shop", "web", UNSANDBOXED);
    place.workspace("mail", "mail", UNSANDBOXED);

    let (asked, code) = place.revoke(&["shop", "mail"], &place.runs());

    assert_eq!((asked, code), (0, None));
    assert!(place.grant_files().is_empty());
}

#[test]
fn revoking_where_one_named_repository_holds_a_grant_asks_once_and_removes_it() {
    let place = Place::new();
    place.workspace("shop", "web", UNSANDBOXED);
    place.workspace("mail", "mail", UNSANDBOXED);
    let (code, _) = place.grant(
        &Selected::Named(vec!["shop".parse().unwrap()]),
        true,
        "y\n",
        &place.runs(),
    );
    assert_eq!(code, None);

    let (asked, code) = place.revoke(&["shop", "mail"], &place.runs());

    assert_eq!((asked, code), (1, None));
    assert!(place.grant_files().is_empty());
}

#[test]
fn a_revoke_whose_second_repository_is_busy_names_the_repositories_revoked_and_left() {
    let place = Place::new();
    place.workspace("mail", "mail", UNSANDBOXED);
    place.workspace("shop", "web", UNSANDBOXED);
    let (code, _) = place.grant_all(true, "y\n");
    assert_eq!(code, None);
    let held = place.hold("web");
    let names: Vec<WorkspaceName> = vec!["mail".parse().unwrap(), "shop".parse().unwrap()];

    let refused = revoke_with(
        &mut |_| Ok(()),
        &place.runs().with_lock_wait(Duration::from_millis(20)),
        &place.store(),
        &names,
    )
    .unwrap_err();
    drop(held);

    let failure = refused.failure();
    assert_eq!(failure.code().as_str(), "mxv::grants::busy");
    let message = failure.to_string();
    assert!(
        message.contains("revoked \"mail\"") && message.contains("not \"web\""),
        "{message}"
    );
    assert!(!place.covered("mail"));
    assert!(place.covered("shop"));
}

#[test]
fn a_revoke_of_two_repositories_whose_locks_are_free_removes_both() {
    let place = Place::new();
    place.workspace("mail", "mail", UNSANDBOXED);
    place.workspace("shop", "web", UNSANDBOXED);
    let (code, _) = place.grant_all(true, "y\n");
    assert_eq!(code, None);

    let (asked, code) = place.revoke(&["mail", "shop"], &place.runs());

    assert_eq!((asked, code), (1, None));
    assert!(!place.covered("mail"));
    assert!(!place.covered("shop"));
}
