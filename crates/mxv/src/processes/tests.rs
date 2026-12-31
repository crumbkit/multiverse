#![expect(
    clippy::disallowed_methods,
    reason = "the tests read the files and directories that they and the code under test write"
)]

use crate::question::Question;
use crate::question::ending::Screen;
use std::fs;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

use crumbkit::Failure as _;
use multiverse::{
    Granting, Manifest, Reclaimed, Runs, Store, Workspace, WorkspaceName, WorkspaceState,
};

use super::Context;
use super::grant_question::ask_person;
use super::up::selection;
use crate::failures::WORKSPACE_NOT_FOUND;
use crate::grants::Waits;
use crate::run_failures::RunFailure;
use crate::testing::{Answers, write};

/// Returns what a person's reply `reply` to `Grant this?` reports, and
/// what the question showed.
fn answered(reply: &str) -> (bool, String) {
    let mut person = Answers::new(reply);
    let granted = person.ask("Grant this?");
    (granted, person.shown())
}

#[test]
fn yes_in_any_case_grants_and_writes_the_question() {
    assert_eq!(answered("y\n"), (true, "Grant this? [y/N] ".to_owned()));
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
            now: false,
            text: false,
            failed: None,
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
    assert!(prompt.ends_with("Grant this? [y/N] "), "{prompt}");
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
    !context
        .runs
        .secret_granting(&id, &context.workspace, &manifest, &[])
        .unwrap()
        .asks
        .is_empty()
}

/// Asks the person who types `replies`, and returns the code of the failure,
/// or `None`, with what the questions showed.
fn asked(context: &Context, replies: &str) -> (Option<String>, String) {
    let mut person = Answers::new(replies);
    let asked = ask_person(
        &mut |text| person.ask(text),
        Screen::TESTED,
        context,
        |_| Vec::new(),
    );
    assert!(!person.unread(), "a reply was left: {}", person.shown());
    let code = asked.err();
    (
        code.map(|error| error.failure().code().as_str().to_owned()),
        person.shown(),
    )
}

/// Reports whether the unit of `context` still asks for its permissions.
fn permissions_ask(context: &Context) -> bool {
    let id = context.workspace.id.clone().unwrap();
    let manifest = context.workspace.manifest().unwrap().unwrap();
    let granting = context
        .runs
        .granting(&id, &context.workspace, &manifest, &[]);
    matches!(granting.unwrap(), Granting::Asks(_))
}

/// Grants the permissions of the unit of `context`, as an earlier yes did.
fn grant_permissions(context: &Context) {
    let id = context.workspace.id.clone().unwrap();
    let manifest = context.workspace.manifest().unwrap().unwrap();
    let granting = context
        .runs
        .granting(&id, &context.workspace, &manifest, &[]);
    let Granting::Asks(asks) = granting.unwrap() else {
        panic!("the unit asks for no permission");
    };
    context.runs.grant(&asks[0]).unwrap();
}

#[test]
fn up_asks_one_question_for_both_kinds() {
    let (_place, context) = with_secret();

    let (code, prompt) = asked(&context, "y\n");

    assert_eq!(code, None, "{prompt}");
    let (_, rest) = prompt
        .split_once("asks for access that leaves it:\n\n")
        .unwrap_or_else(|| panic!("no question: {prompt}"));
    assert_eq!(
        rest,
        "  api would run outside the sandbox, with everything your account can reach\n\
         \x20 api, outside the sandbox, reads CLIENT_SECRET from \"op://acme-staging/client/credential\" in 1password\n\n\
         A yes covers this workspace only. Type d for details.\n\
         Grant this? [y/N] "
    );
    assert!(!permissions_ask(&context));
    assert!(!secret_asks(&context));
}

#[test]
fn a_question_about_secrets_alone_names_them_and_the_unit_outside_the_sandbox() {
    let (_place, context) = with_secret();
    grant_permissions(&context);

    let (code, prompt) = asked(&context, "y\n");

    assert_eq!(code, None, "{prompt}");
    assert!(
        prompt.contains(" asks for access that leaves it:\n\n  api, outside the sandbox, reads CLIENT_SECRET from "),
        "{prompt}"
    );
    assert!(!prompt.contains("would run"), "{prompt}");
    assert!(!secret_asks(&context));
}

#[test]
fn a_no_to_secrets_alone_fails_nothing_here() {
    let (_place, context) = with_secret();
    grant_permissions(&context);

    let (code, prompt) = asked(&context, "n\n");

    assert_eq!(code, None, "{prompt}");
    assert!(prompt.contains("reads CLIENT_SECRET from "), "{prompt}");
    assert!(secret_asks(&context));
}

#[test]
fn a_no_to_both_kinds_grants_nothing_and_is_permissions_not_granted() {
    let (_place, context) = with_secret();

    let (code, prompt) = asked(&context, "n\n");

    assert_eq!(code.as_deref(), Some("mxv::permissions::not_granted"));
    assert!(prompt.contains("api would run outside"), "{prompt}");
    assert!(prompt.contains("reads CLIENT_SECRET from "), "{prompt}");
    assert!(permissions_ask(&context));
    assert!(secret_asks(&context));
}

#[test]
fn a_secret_grant_file_that_cannot_be_read_leaves_the_question_about_permissions() {
    let (place, context) = with_secret();
    let (code, _) = asked(&context, "y\n");
    assert_eq!(code, None);
    for entry in fs::read_dir(place.dir.path().join("phase/grants")).unwrap() {
        let path = entry.unwrap().path();
        if path.to_string_lossy().ends_with(".secrets.json") {
            write(&path, "{");
        } else {
            fs::remove_file(&path).unwrap();
        }
    }

    let (code, prompt) = asked(&context, "y\n");

    assert_eq!(code, None, "{prompt}");
    assert!(prompt.contains("api would run outside"), "{prompt}");
    assert!(!prompt.contains(" reads "), "{prompt}");
    assert!(!permissions_ask(&context));
}

#[test]
fn the_question_shows_a_bidi_override_in_a_reference_as_its_unicode_escape() {
    let place = Place::new();
    let spec = SECRET_SPEC.replace("client/credential", "client\u{202e}/credential");
    write(place.dir.path().join("triage/starmap.toml"), &spec);

    let (code, prompt) = asked(&place.context(), "y\n");

    assert_eq!(code, None, "{prompt}");
    assert!(!prompt.contains('\u{202e}'), "{prompt:?}");
    assert!(
        prompt.contains("op://acme-staging/client\\u{202e}/credential\" in 1password"),
        "{prompt:?}"
    );
}

/// The starmap file of the unit `api` whose secrets come from the sources
/// of [`SOURCES_MANIFEST`].
const SOURCES_SPEC: &str = "[variables.GH_TOKEN]\npurpose = \"The GitHub token.\"\ntype = \"string\"\nunset = \"required\"\nshow = \"withheld\"\nsource = \"secret\"\n\n[variables.AWS_ACCESS_KEY_ID]\npurpose = \"The AWS key.\"\ntype = \"string\"\nunset = \"required\"\nshow = \"withheld\"\nsource = \"secret\"\n\n[variables.NPM_TOKEN]\npurpose = \"The npm token.\"\ntype = \"string\"\nunset = \"required\"\nshow = \"withheld\"\nsource = \"secret\"\n";

/// [`UNSANDBOXED`] with a source for each secret of [`SOURCES_SPEC`].
const SOURCES_MANIFEST: &str = "[processes.api]\nargv = [\"true\"]\n\n[secrets.GH_TOKEN]\nsource = \"github-login\"\n\n[secrets.AWS_ACCESS_KEY_ID]\nsource = \"aws-profile\"\nprofile = \"deploy\"\n\n[secrets.NPM_TOKEN]\nsource = \"env\"\n";

#[test]
fn the_question_names_each_source_by_what_it_reads_and_the_file_that_names_it() {
    let place = Place::new();
    let dir = place.dir.path().join("triage");
    write(dir.join("mxv.toml"), SOURCES_MANIFEST);
    write(dir.join("starmap.toml"), SOURCES_SPEC);
    let context = place.context();
    grant_permissions(&context);

    let (code, prompt) = asked(&context, "d\ny\n");

    assert_eq!(code, None, "{prompt}");
    let file = dir.join("mxv.toml").display().to_string();
    let sources = [
        (
            "GH_TOKEN",
            "your GitHub login for github.com, through `gh auth token`",
        ),
        (
            "AWS_ACCESS_KEY_ID",
            "the access key id of the AWS profile deploy, through `aws configure export-credentials`",
        ),
        (
            "NPM_TOKEN",
            "the variable NPM_TOKEN of the environment mxv runs in",
        ),
    ];
    for (variable, source) in sources {
        let short = format!("\n  api, outside the sandbox, reads {variable} from {source}\n");
        let whole = format!("\n    read {variable} from {source}, as\n      \"{file}\" says\n");
        assert_eq!(prompt.matches(&short).count(), 2, "{short}: {prompt}");
        assert_eq!(prompt.matches(&whole).count(), 1, "{whole}: {prompt}");
    }
    assert!(!secret_asks(&context));
}

#[test]
fn the_question_shows_an_escape_sequence_in_a_checkout_path_as_its_unicode_escape() {
    let place = Place::in_dir(
        tempfile::Builder::new()
            .prefix("shop\u{1b}[2J")
            .tempdir()
            .unwrap(),
    );
    let dir = place.dir.path().join("triage");
    write(dir.join("mxv.toml"), SOURCES_MANIFEST);
    write(dir.join("starmap.toml"), SOURCES_SPEC);

    let (code, prompt) = asked(&place.context(), "d\ny\n");

    assert_eq!(code, None, "{prompt}");
    assert!(prompt.contains("GH_TOKEN"), "{prompt:?}");
    assert!(!prompt.contains('\u{1b}'), "{prompt:?}");
    assert!(prompt.contains("shop\\u{1b}[2J"), "{prompt:?}");
}

/// Asks the person who answers yes, and returns the code and the message of
/// the failure.
fn failed_after_yes(context: &Context) -> (String, String) {
    let asked = ask_person(&mut |_| true, Screen::TESTED, context, |_| Vec::new());
    let error = asked.unwrap_err();
    let failure = error.failure();
    (failure.code().as_str().to_owned(), failure.to_string())
}

/// Returns the lock of the secret grant of the workspace of `place`, after a
/// yes that wrote both grants, whose files are gone again.
fn secret_lock(place: &Place, context: &Context) -> PathBuf {
    let (code, _) = asked(context, "y\n");
    assert_eq!(code, None);
    let mut lock = None;
    for entry in fs::read_dir(place.dir.path().join("phase/grants")).unwrap() {
        let path = entry.unwrap().path();
        if path.to_string_lossy().ends_with(".secrets.json.lock") {
            lock = Some(path);
        } else {
            fs::remove_file(path).unwrap();
        }
    }
    lock.unwrap()
}

#[test]
fn up_names_what_it_granted_when_the_secret_grant_cannot_be_written() {
    let (place, context) = with_secret();
    let lock = secret_lock(&place, &context);
    fs::remove_file(&lock).unwrap();
    fs::create_dir(&lock).unwrap();

    let (_, message) = failed_after_yes(&context);

    assert!(
        message.ends_with("; mxv granted the permissions of \"triage\" and did not finish granting the secrets of \"triage\""),
        "{message}"
    );
    assert!(!permissions_ask(&context));
}

#[test]
fn up_names_the_secrets_alone_when_the_question_held_no_permission() {
    let (place, context) = with_secret();
    let lock = secret_lock(&place, &context);
    grant_permissions(&context);
    fs::remove_file(&lock).unwrap();
    fs::create_dir(&lock).unwrap();

    let (_, message) = failed_after_yes(&context);

    assert!(
        message
            .ends_with("; mxv granted none and did not finish granting the secrets of \"triage\""),
        "{message}"
    );
}

#[test]
fn up_names_what_it_granted_when_another_grant_holds_the_lock_of_the_secrets() {
    let (place, mut context) = with_secret();
    let lock = secret_lock(&place, &context);
    let held = fs::OpenOptions::new().append(true).open(&lock).unwrap();
    held.lock().unwrap();
    context.runs = place.runs().with_lock_wait(Duration::from_millis(20));

    let (code, message) = failed_after_yes(&context);
    drop(held);

    assert_eq!(code, "mxv::grants::busy");
    assert!(
        message.ends_with("; mxv granted the permissions of \"triage\" and did not finish granting the secrets of \"triage\""),
        "{message}"
    );
}

/// Returns the question that `mxv up` asks about `workspace`, whose person
/// answers no.
pub(crate) fn question_of_up(runs: Runs, store: Store, workspace: Workspace) -> String {
    up_answers(runs, store, workspace, false).0
}

/// Returns the context of `mxv up` in `workspace`.
fn context_of_up(runs: Runs, store: Store, workspace: Workspace) -> Context {
    Context {
        store,
        runs,
        workspace,
        processes: Vec::new(),
        restart: false,
        now: false,
        text: false,
        failed: None,
        approvals: multiverse::Approvals::none(),
    }
}

/// Returns the question that `mxv up` asks about `workspace`, whose person
/// answers yes or no, and its failure.
pub(crate) fn up_answers(
    runs: Runs,
    store: Store,
    workspace: Workspace,
    yes: bool,
) -> (String, Option<crumbkit::Error>) {
    let context = context_of_up(runs, store, workspace);
    let mut asked = Vec::new();
    let answer = &mut |question: &Question| {
        asked.push(question.text.clone());
        yes
    };
    let failure = ask_person(answer, Screen::TESTED, &context, |_| Vec::new()).err();
    assert_eq!(asked.len(), 1, "{asked:?}");
    (asked.remove(0), failure)
}

/// Returns the failure of `mxv up` in `workspace` without a person, for every
/// unit.
pub(crate) fn up_refused(runs: Runs, store: Store, workspace: Workspace) -> RunFailure {
    let context = context_of_up(runs, store, workspace);
    let id = context.workspace.id.clone().unwrap();
    let manifest = context.workspace.manifest().unwrap().unwrap();
    let (runs, workspace) = (&context.runs, &context.workspace);
    let granting = runs.granting(&id, workspace, &manifest, &[]).unwrap();
    let Granting::Asks(permissions) = granting else {
        panic!("no unit asks for a permission");
    };
    let secrets = runs.secret_granting(&id, workspace, &manifest, &[]);
    let secrets = secrets.unwrap().asks;
    let waits = Waits::refused(runs, workspace, &manifest, permissions, secrets);
    RunFailure::not_granted(workspace.name.as_str(), &waits, false, context.starting())
}
