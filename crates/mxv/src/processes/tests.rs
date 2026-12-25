#![expect(
    clippy::disallowed_methods,
    reason = "the tests read the files and directories that they and the code under test write"
)]

use crate::question::ending::Screen;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

use crumbkit::Failure as _;
use multiverse::phase::{Grant, Grants, Growth, Permissions};
use multiverse::{Manifest, Reclaimed, Runs, Store, Workspace, WorkspaceName, WorkspaceState};

use super::Context;
use super::grant_question::ask_person;
use super::up::selection;
use crate::failures::WORKSPACE_NOT_FOUND;
use crate::grants::question;
use crate::testing::{Answers, write};

/// Returns what a new sandboxed unit `api` that writes `target`, and a new
/// unit `worker` that runs outside the sandbox, ask for.
fn growth() -> Growth {
    let mut api = Permissions::default();
    api.write.insert("target".to_owned());
    Grants::default().growth(&BTreeMap::from([
        ("api".parse().unwrap(), Grant::Sandboxed(api).into()),
        ("worker".parse().unwrap(), Grant::Unsandboxed.into()),
    ]))
}

/// Returns what a person's reply `reply` to `Grant them?` reports, and
/// what the question showed.
fn answered(reply: &str) -> (bool, String) {
    let mut person = Answers::new(reply);
    let granted = person.ask("Grant them?");
    (granted, person.shown())
}

#[test]
fn the_question_names_the_repository_and_each_unit_in_plain_words_and_holds_no_hash() {
    let text = question(
        Screen::TESTED,
        "multiverse",
        &[PathBuf::from("/src/multiverse")],
        &growth(),
    );
    let mut person = Answers::new("n\n");
    person.ask(&text);

    assert_eq!(
        person.shown(),
        "Repository \"multiverse\" (\"/src/multiverse\") asks for these permissions, which a yes grants in every workspace of the repository, later ones included:\n\
         \x20 api, a new unit:\n\
         \x20   write to \"target\" in its checkout\n\
         \x20 worker, a new unit:\n\
         \x20   run outside the sandbox, with everything your account can reach\n\
         In short:\n\
         \x20 worker, outside the sandbox\n\
         \x20 api, in the sandbox\n\
         1 of 2 units would run outside the sandbox.\n\
         Grant them? [y/N] "
    );
    assert!(
        !text
            .split_whitespace()
            .any(|word| word.len() >= 16 && word.chars().all(|c| c.is_ascii_hexdigit())),
        "{text}"
    );
}

#[test]
fn yes_in_any_case_grants_and_writes_the_question() {
    assert_eq!(answered("y\n"), (true, "Grant them? [y/N] ".to_owned()));
    assert!(answered("  YES \n").0);
}

#[test]
fn any_other_reply_or_no_reply_grants_nothing() {
    assert!(!answered("n\n").0);
    assert!(!answered("\n").0);
    assert!(!answered("").0);
    assert!(!answered("sure\n").0);
}

/// Returns a workspace that `mxv reclaim` marked as running `reclaimed`,
/// and a manifest that declares the units `store`, `api` and `web`.
fn reclaimed(reclaimed: &[&str]) -> (Workspace, Manifest) {
    let mut workspace = Workspace::new(
        "triage".parse().unwrap(),
        PathBuf::from("/nowhere/triage"),
        Vec::new(),
    );
    workspace.reclaimed = Some(Reclaimed::new(
        reclaimed.iter().map(|name| (*name).to_owned()).collect(),
    ));
    let manifest = Manifest::parse(
        "[processes.store]\nargv = [\"true\"]\n\n\
         [processes.api]\nargv = [\"true\"]\n\n\
         [processes.web]\nargv = [\"true\"]\n",
        Path::new("mxv.toml"),
    )
    .unwrap();
    (workspace, manifest)
}

#[test]
fn an_empty_selection_after_reclaim_is_the_marked_units_that_the_manifest_still_declares() {
    let (workspace, manifest) = reclaimed(&["api", "gone"]);

    assert_eq!(selection(&workspace, &manifest, &[]), ["api"]);
}

#[test]
fn named_units_are_the_selection_whatever_the_reclaim_mark_holds() {
    let (workspace, manifest) = reclaimed(&["api"]);

    assert_eq!(
        selection(&workspace, &manifest, &["web".to_owned()]),
        ["web"]
    );
}

#[test]
fn an_empty_selection_without_a_reclaim_mark_stays_empty_so_it_means_every_unit() {
    let (mut workspace, manifest) = reclaimed(&[]);
    workspace.reclaimed = None;

    assert!(selection(&workspace, &manifest, &[]).is_empty());
}

/// A manifest whose one unit runs outside the sandbox, so `up` asks a
/// person to grant it.
const UNSANDBOXED: &str = "[processes.api]\nargv = [\"true\"]\n";

/// A state directory that holds the record of the live workspace `triage`,
/// whose directory holds [`UNSANDBOXED`] as its manifest.
struct Place {
    /// The temporary directory.
    dir: tempfile::TempDir,
}

impl Place {
    fn new() -> Self {
        Self::in_dir(tempfile::tempdir().unwrap())
    }

    /// Returns the place in `dir`, whose path can hold any character.
    fn in_dir(dir: tempfile::TempDir) -> Self {
        let place = Self { dir };
        place.create();
        place
    }

    fn name() -> WorkspaceName {
        "triage".parse().unwrap()
    }

    fn store(&self) -> Store {
        Store::new(self.dir.path().join("workspaces"))
    }

    fn runs(&self) -> Runs {
        Runs::new(self.dir.path())
    }

    /// The path of the workspace's record.
    fn record(&self) -> PathBuf {
        self.store().path(&Self::name())
    }

    /// Creates the live workspace `triage`, with a new stable id, and
    /// returns that id as its record holds it.
    fn create(&self) -> String {
        let path = self.dir.path().join("triage");
        fs::create_dir_all(&path).unwrap();
        write(path.join("mxv.toml"), UNSANDBOXED);
        let mut workspace = Workspace::new(Self::name(), path, Vec::new());
        let store = self.store();
        store.create(&mut workspace).unwrap();
        store.advance(&mut workspace, WorkspaceState::Live).unwrap();
        workspace.id.unwrap().to_string()
    }

    /// Rewrites the workspace's record as an earlier mxv wrote it, without
    /// a stable id.
    fn without_id(&self) {
        let path = self.record();
        let mut record: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        record.as_object_mut().unwrap().remove("id");
        record["version"] = 2.into();
        write(&path, record.to_string());
    }

    /// Returns the context of a command that read the workspace's record
    /// now.
    fn context(&self) -> Context {
        Context {
            store: self.store(),
            runs: self.runs(),
            workspace: self.store().read(&Self::name()).unwrap().unwrap(),
            processes: Vec::new(),
            restart: false,
            approvals: multiverse::Approvals::none(),
        }
    }
}

/// Runs `ask_person` for `context` on another thread while this thread
/// holds the workspace's lock and runs `meanwhile`, and returns the code
/// of its failure, or `None`, with what it wrote to the person.
fn ask_after_wait(
    place: &Place,
    context: Context,
    meanwhile: impl FnOnce(),
) -> (Option<String>, String) {
    let held = place.runs().lock(&Place::name()).unwrap();
    let asker = thread::spawn(move || {
        let mut person = Answers::new("n\n");
        let asked = ask_person(
            &mut |text| person.ask(text),
            Screen::TESTED,
            &context,
            |_| Vec::new(),
        );
        (
            asked
                .err()
                .map(|error| error.failure().code().as_str().to_owned()),
            person.shown(),
        )
    });
    meanwhile();
    drop(held);
    asker.join().unwrap()
}

#[test]
fn a_question_whose_workspace_was_removed_while_it_waited_for_the_lock_is_not_found() {
    let place = Place::new();
    place.without_id();
    let context = place.context();

    let (code, prompt) = ask_after_wait(&place, context, || {
        fs::remove_file(place.record()).unwrap();
    });

    assert_eq!(code, Some(WORKSPACE_NOT_FOUND.as_str().to_owned()));
    assert_eq!(prompt, "");
    assert!(!place.record().exists());
}

#[test]
fn a_question_whose_workspace_stayed_while_it_waited_for_the_lock_saves_the_id_and_asks() {
    let place = Place::new();
    place.without_id();
    let context = place.context();

    let (code, prompt) = ask_after_wait(&place, context, || {});

    assert_eq!(code.as_deref(), Some("mxv::permissions::not_granted"));
    assert!(prompt.ends_with("Grant them? [y/N] "), "{prompt}");
    let saved = place.store().read(&Place::name()).unwrap().unwrap();
    assert!(saved.id.is_some());
}

#[test]
fn a_question_whose_lock_wait_runs_out_is_busy_and_saves_no_id() {
    let place = Place::new();
    place.without_id();
    let mut context = place.context();
    context.runs = place.runs().with_lock_wait(Duration::from_millis(50));
    let before = fs::read(place.record()).unwrap();
    let _held = place.runs().lock(&Place::name()).unwrap();

    let mut person = Answers::new("y\n");
    let asked = ask_person(
        &mut |text| person.ask(text),
        Screen::TESTED,
        &context,
        |_| Vec::new(),
    );

    let code = asked
        .err()
        .map(|error| error.failure().code().as_str().to_owned());
    assert_eq!(code.as_deref(), Some("mxv::workspace::busy"));
    assert!(person.shown().is_empty());
    assert_eq!(fs::read(place.record()).unwrap(), before);
}

/// Runs [`Context::lock`] for `context` on another thread while this
/// thread holds the workspace's lock and runs `meanwhile`, and returns
/// the code and the message of its failure, or the workspace it read.
fn lock_after_wait(
    place: &Place,
    mut context: Context,
    meanwhile: impl FnOnce(),
) -> Result<Workspace, (String, String)> {
    let held = place.runs().lock(&Place::name()).unwrap();
    let locker = thread::spawn(move || match context.lock() {
        Ok(_lock) => Ok(context.workspace),
        Err(failure) => Err((failure.code().as_str().to_owned(), failure.to_string())),
    });
    meanwhile();
    drop(held);
    locker.join().unwrap()
}

#[test]
fn a_command_whose_workspace_was_replaced_while_it_waited_for_the_lock_is_not_found_and_leaves_the_new_one()
 {
    let place = Place::new();
    let context = place.context();
    let mut replacement = String::new();
    let mut before = Vec::new();

    let locked = lock_after_wait(&place, context, || {
        // An `mxv archive` deletes the record, and an `mxv new` of the same
        // name creates another workspace with another stable id.
        fs::remove_file(place.record()).unwrap();
        replacement = place.create();
        before = fs::read(place.record()).unwrap();
    });

    let Err((code, message)) = locked else {
        panic!("the command took the replaced workspace: {locked:?}");
    };
    assert_eq!(code, WORKSPACE_NOT_FOUND.as_str().to_owned());
    assert!(message.contains(&replacement), "{message}");
    assert!(message.contains("run the command again"), "{message}");
    assert_eq!(fs::read(place.record()).unwrap(), before);
}

#[test]
fn a_command_whose_workspace_gained_a_stable_id_while_it_waited_for_the_lock_takes_it() {
    let place = Place::new();
    place.without_id();
    let context = place.context();
    assert_eq!(context.workspace.id, None);

    let locked = lock_after_wait(&place, context, || {
        // Another `mxv up` saves the id under the lock.
        let mut record = place.store().read(&Place::name()).unwrap().unwrap();
        place.store().update(&mut record).unwrap();
    });

    let workspace = locked.unwrap();
    let saved = place.store().read(&Place::name()).unwrap().unwrap();
    assert!(saved.id.is_some());
    assert_eq!(workspace.id, saved.id);
}

/// The starmap file of the unit `api`: one required secret from
/// 1Password.
const SECRET_SPEC: &str = "[variables.CLIENT_SECRET]\npurpose = \"The client secret.\"\ntype = \"string\"\nunset = \"required\"\nshow = \"withheld\"\nsource = \"secret\"\nbind = { one-password = \"op://acme-staging/client/credential\" }\n";

/// Returns the place, whose unit `api` reads [`SECRET_SPEC`], and the
/// context of a command that read its record.
fn with_secret() -> (Place, Context) {
    let place = Place::new();
    write(place.dir.path().join("triage/starmap.toml"), SECRET_SPEC);
    let context = place.context();
    (place, context)
}

/// Reports whether the secret of [`with_secret`] still asks for a grant.
fn secret_asks(context: &Context) -> bool {
    let id = context.workspace.id.clone().unwrap();
    let manifest = context.workspace.manifest().unwrap().unwrap();
    context
        .runs
        .secret_granting(&id, &context.workspace, &manifest, &[])
        .unwrap()
        .unwrap()
        .is_some()
}

#[test]
fn a_yes_to_the_secret_question_after_the_permission_question_grants_the_reference() {
    let (_place, context) = with_secret();
    assert!(secret_asks(&context));

    let mut person = Answers::new("y\ny\n");
    let asked = ask_person(
        &mut |text| person.ask(text),
        Screen::TESTED,
        &context,
        |_| Vec::new(),
    );

    assert!(asked.is_ok(), "{asked:?}");
    let prompt = person.shown();
    let secrets = prompt
        .split_once("asks mxv to read these secrets, which a yes allows in every workspace of the repository, later ones included:\n")
        .map(|(_, rest)| rest)
        .unwrap_or_else(|| panic!("no secret question: {prompt}"));
    assert!(
        secrets.starts_with(
            "  api reads CLIENT_SECRET from \"op://acme-staging/client/credential\" in 1password, as "
        ),
        "{prompt}"
    );
    assert!(
        secrets.ends_with("starmap.toml\" says\nIn short:\n  api, outside the sandbox, reads \"op://acme-staging/client/credential\" in 1password\nA yes lets mxv read 1 secret.\nGrant them? [y/N] "),
        "{prompt}"
    );
    assert!(!secret_asks(&context));
}

#[test]
fn the_secret_question_shows_a_bidi_override_in_a_reference_as_its_unicode_escape() {
    let place = Place::new();
    let spec = SECRET_SPEC.replace("client/credential", "client\u{202e}/credential");
    write(place.dir.path().join("triage/starmap.toml"), &spec);
    let context = place.context();

    let mut person = Answers::new("y\ny\n");
    let asked = ask_person(
        &mut |text| person.ask(text),
        Screen::TESTED,
        &context,
        |_| Vec::new(),
    );

    assert!(asked.is_ok(), "{asked:?}");
    let prompt = person.shown();
    assert!(!prompt.contains('\u{202e}'), "{prompt:?}");
    assert!(
        prompt.contains("op://acme-staging/client\\u{202e}/credential\" in 1password"),
        "{prompt:?}"
    );
}

#[test]
fn a_no_to_the_secret_question_fails_nothing_and_grants_nothing() {
    let (_place, context) = with_secret();

    let mut person = Answers::new("y\nn\n");
    let asked = ask_person(
        &mut |text| person.ask(text),
        Screen::TESTED,
        &context,
        |_| Vec::new(),
    );

    assert!(asked.is_ok(), "{asked:?}");
    assert!(person.shown().contains("these secrets"));
    assert!(secret_asks(&context));
}

/// The starmap file of the unit `api` whose secrets come from the sources
/// of [`SOURCES_MANIFEST`].
const SOURCES_SPEC: &str = "[variables.GH_TOKEN]\npurpose = \"The GitHub token.\"\ntype = \"string\"\nunset = \"required\"\nshow = \"withheld\"\nsource = \"secret\"\n\n[variables.AWS_ACCESS_KEY_ID]\npurpose = \"The AWS key.\"\ntype = \"string\"\nunset = \"required\"\nshow = \"withheld\"\nsource = \"secret\"\n\n[variables.NPM_TOKEN]\npurpose = \"The npm token.\"\ntype = \"string\"\nunset = \"required\"\nshow = \"withheld\"\nsource = \"secret\"\n";

/// [`UNSANDBOXED`] with a source for each secret of [`SOURCES_SPEC`].
const SOURCES_MANIFEST: &str = "[processes.api]\nargv = [\"true\"]\n\n[secrets.GH_TOKEN]\nsource = \"github-login\"\n\n[secrets.AWS_ACCESS_KEY_ID]\nsource = \"aws-profile\"\nprofile = \"deploy\"\n\n[secrets.NPM_TOKEN]\nsource = \"env\"\n";

#[test]
fn the_secret_question_names_each_source_by_what_it_reads_and_the_file_that_names_it() {
    let place = Place::new();
    let dir = place.dir.path().join("triage");
    write(dir.join("mxv.toml"), SOURCES_MANIFEST);
    write(dir.join("starmap.toml"), SOURCES_SPEC);
    let context = place.context();

    let mut person = Answers::new("y\ny\n");
    let asked = ask_person(
        &mut |text| person.ask(text),
        Screen::TESTED,
        &context,
        |_| Vec::new(),
    );

    assert!(asked.is_ok(), "{asked:?}");
    let prompt = person.shown();
    let file = dir.join("mxv.toml").display().to_string();
    let secrets = prompt
        .split_once("asks mxv to read these secrets, which a yes allows in every workspace of the repository, later ones included:\n")
        .map(|(_, rest)| rest)
        .unwrap_or_else(|| panic!("no secret question: {prompt}"));
    assert_eq!(
        secrets,
        format!(
            "  api reads GH_TOKEN from your GitHub login for github.com, through `gh auth token`, as \"{file}\" says\n\
             \x20 api reads AWS_ACCESS_KEY_ID from the access key id of the AWS profile deploy, through `aws configure export-credentials`, as \"{file}\" says\n\
             \x20 api reads NPM_TOKEN from the variable NPM_TOKEN of the environment mxv runs in, as \"{file}\" says\n\
             In short:\n\
             \x20 api, outside the sandbox, reads your GitHub login for github.com, through `gh auth token`\n\
             \x20 api, outside the sandbox, reads the access key id of the AWS profile deploy, through `aws configure export-credentials`\n\
             \x20 api, outside the sandbox, reads the variable NPM_TOKEN of the environment mxv runs in\n\
             A yes lets mxv read 3 secrets.\n\
             Grant them? [y/N] "
        )
    );
    assert!(!secret_asks(&context));
}

#[test]
fn the_secret_question_shows_an_escape_sequence_in_a_checkout_path_as_its_unicode_escape() {
    let place = Place::in_dir(
        tempfile::Builder::new()
            .prefix("shop\u{1b}[2J")
            .tempdir()
            .unwrap(),
    );
    let dir = place.dir.path().join("triage");
    write(dir.join("mxv.toml"), SOURCES_MANIFEST);
    write(dir.join("starmap.toml"), SOURCES_SPEC);
    let context = place.context();

    let mut person = Answers::new("y\ny\n");
    let asked = ask_person(
        &mut |text| person.ask(text),
        Screen::TESTED,
        &context,
        |_| Vec::new(),
    );

    assert!(asked.is_ok(), "{asked:?}");
    let prompt = person.shown();
    let secrets = prompt
        .split_once("Grant them? [y/N] ")
        .map(|(_, rest)| rest)
        .unwrap_or_else(|| panic!("no secret question: {prompt:?}"));
    assert!(
        secrets.contains("asks mxv to read these secrets"),
        "{secrets:?}"
    );
    assert!(!secrets.contains('\u{1b}'), "{secrets:?}");
    assert!(secrets.contains("shop\\u{1b}[2J"), "{secrets:?}");
}
