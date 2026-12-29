//! Tests of the secrets of a prepared task, with a store in memory. Every
//! reference and every value is made up.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use starmap::Secret;
use starmap_resolve::{Lookup, Resolver, SecretError};
use tempfile::TempDir;

use phase::SecretRead;

use super::ReceivedSecrets;
use crate::error::Error;
use crate::phase_plan::secrets::{SecretFailure, SecretProblem, SecretStores, TaskSecrets};
use crate::phase_plan::{Unrunnable, UnrunnableKind};
use crate::record::{Checkout, Workspace};
use crate::runs::{
    Admission, Asked, GrantRepository, Place, PreparedTask, ProcessNote, Runs, SecretAsk, TaskEnd,
    TaskServices, TaskStart, WorkspaceLock,
};
use crate::store::{Created, Store};
use crate::testing::{unmade_clone, write};

/// The value that the store gives.
const VALUE: &str = "made-up-value";

/// The task `report`, which writes whether it received the secret.
const MANIFEST: &str = "[tasks.report]\nargv = [\"/bin/sh\", \"-c\", \"[ \\\"$TOKEN\\\" = made-up-value ] && exit 7\"]\nsecrets = [\"TOKEN\"]\n";

/// A store that notes each lookup and gives [`VALUE`].
struct Notes(Arc<Mutex<Vec<String>>>);

impl Resolver for Notes {
    fn resolve(&self, lookup: Lookup<'_>, _: Instant) -> Result<Secret, SecretError> {
        self.0.lock().unwrap().push(format!("{lookup:?}"));
        Ok(Secret::new(VALUE.to_owned()))
    }
}

/// An admission that gives a place at once.
struct Open;

impl Admission for Open {
    fn admit(&mut self, asked: &Asked<'_>) -> Box<dyn Place> {
        assert!(!asked.command.contains(VALUE) || asked.command.contains("= made-up-value"));
        Box::new(Free)
    }

    fn output(&self) -> Box<dyn Write + Send> {
        Box::new(std::io::sink())
    }
}

/// An admission during whose wait a person revokes every approval of a
/// repository, and which notes how each place ended.
struct Revoking<'a> {
    /// The runs that hold the grant.
    runs: &'a Runs,
    /// The repository.
    repository: GrantRepository,
    /// The code that each place ended with.
    ended: Arc<Mutex<Vec<Option<i32>>>>,
}

impl Admission for Revoking<'_> {
    fn admit(&mut self, _: &Asked<'_>) -> Box<dyn Place> {
        assert!(self.runs.revoke(&self.repository).unwrap().secrets);
        Box::new(Noted(Arc::clone(&self.ended)))
    }

    fn output(&self) -> Box<dyn Write + Send> {
        Box::new(std::io::sink())
    }
}

/// A place that notes the code that it ended with.
struct Noted(Arc<Mutex<Vec<Option<i32>>>>);

impl Place for Noted {
    fn variables(&self) -> Vec<(phase::VariableName, String)> {
        Vec::new()
    }

    fn end(self: Box<Self>, code: Option<i32>) {
        self.0.lock().unwrap().push(code);
    }
}

/// A place that counts nothing.
struct Free;

impl Place for Free {
    fn variables(&self) -> Vec<(phase::VariableName, String)> {
        Vec::new()
    }

    fn end(self: Box<Self>, _: Option<i32>) {}
}

/// Returns the declaration of the variable `name` with the source `source`.
fn variable(name: &str, source: &str) -> String {
    format!(
        "[variables.{name}]\npurpose = \"One.\"\ntype = \"string\"\nunset = \"required\"\nshow = \"withheld\"\n{source}\n\n"
    )
}

/// Returns the declaration of the secret `name`, which 1Password holds.
fn secret(name: &str) -> String {
    let source =
        format!("source = \"secret\"\nbind = {{ one-password = \"op://acme/shop/{name}\" }}");
    variable(name, &source)
}

/// A state directory with the workspace `cart` of the repository `app`.
struct Setup {
    /// The temporary directory.
    dir: TempDir,
    /// The runs, whose store is [`Notes`].
    runs: Runs,
    /// The workspace.
    workspace: Workspace,
    /// What the store was asked for.
    asked: Arc<Mutex<Vec<String>>>,
}

impl Setup {
    /// Returns the workspace whose checkout holds `manifest` and `spec`.
    fn new(manifest: &str, spec: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cart");
        let checkout = path.join("app");
        std::fs::create_dir_all(&checkout).unwrap();
        write(checkout.join("mxv.toml"), manifest);
        write(checkout.join("starmap.toml"), spec);
        let clone = Checkout::new(
            "app".to_owned(),
            Path::new("/nowhere/app"),
            checkout,
            "cart".to_owned(),
            "origin/main".to_owned(),
            unmade_clone(),
        );
        let mut workspace = Workspace::new("cart".parse().unwrap(), path, vec![clone]);
        let mut runs = Runs::new(dir.path());
        let store = Store::new(dir.path().join("workspaces"));
        assert_eq!(store.create(&mut workspace).unwrap(), Created::Written);
        let asked = Arc::new(Mutex::new(Vec::new()));
        let notes = Arc::clone(&asked);
        runs.stores = SecretStores::of(move || vec![Box::new(Notes(Arc::clone(&notes)))]);
        let lock = runs.lock(&workspace.name).unwrap();
        let id = runs.stable_id(&lock, &store, &workspace.name).unwrap();
        drop(lock);
        workspace.id = Some(id);
        Self {
            dir,
            runs,
            workspace,
            asked,
        }
    }

    /// Returns the one task of the manifest that lists secrets.
    fn task(&self) -> TaskSecrets {
        let homes = self.workspace.task_homes().unwrap();
        let mut tasks = TaskSecrets::declared(&self.workspace, &homes).unwrap();
        assert_eq!(tasks.len(), 1);
        tasks.remove(0)
    }

    /// Returns what no person approved for the task, or why its secrets cannot
    /// be planned.
    fn asks(&self) -> Result<Vec<SecretAsk>, Unrunnable> {
        let manifest = self.workspace.manifest().unwrap().unwrap();
        let id = self.workspace.id.as_ref().unwrap();
        let tasks = [self.task()];
        let runs = &self.runs;
        let (found, mut refused) =
            runs.task_secret_granting(id, &self.workspace, &manifest, &tasks);
        assert!(found.unread.is_empty(), "{found:?}");
        let asks = found.asks;
        match refused.pop() {
            Some((task, unrunnable)) => {
                assert_eq!(task.to_string(), "the task report");
                assert!(asks.is_empty(), "{asks:?}");
                Err(unrunnable)
            }
            None => Ok(asks),
        }
    }

    /// Approves the secrets of the task.
    fn approve(&self) {
        for ask in self.asks().unwrap() {
            self.runs.grant_secrets(&ask).unwrap();
        }
        assert!(self.asks().unwrap().is_empty());
    }

    /// Prepares the task under the workspace's lock.
    fn prepared(&mut self) -> (WorkspaceLock, PreparedTask<'_>) {
        let secrets = self.task();
        let homes = self.workspace.task_homes().unwrap();
        let task = homes[0].tasks.values().next().unwrap();
        let start = TaskStart::new(
            homes[0].root.clone(),
            task.dir.clone(),
            task.argv.words().to_vec(),
            TaskServices::Needs(Vec::new()),
        )
        .with_secrets(Some(secrets));
        let manifest = self.workspace.manifest().unwrap().unwrap();
        let lock = self.runs.lock(&self.workspace.name).unwrap();
        let store = Store::new(self.dir.path().join("workspaces"));
        let prepared = self
            .runs
            .prepare_task(&lock, &store, &mut self.workspace, &manifest, start)
            .unwrap()
            .unwrap();
        (lock, prepared)
    }
}

/// Reads the secrets of `task` in the workspace of `setup`, which holds `lock`.
fn read(
    runs: &Runs,
    workspace: &Workspace,
    lock: &WorkspaceLock,
    task: &mut PreparedTask<'_>,
) -> Result<Vec<ProcessNote>, Box<SecretFailure>> {
    let manifest = workspace.manifest().unwrap().unwrap();
    runs.read_task_secrets(lock, workspace, &manifest, task, &mut |_| {})
        .unwrap()
}

#[test]
fn a_task_whose_secrets_were_not_read_does_not_start() {
    let mut setup = Setup::new(MANIFEST, &secret("TOKEN"));
    setup.approve();
    let (_lock, prepared) = setup.prepared();

    let ended = prepared.run(&mut Open, false, None).unwrap();

    let TaskEnd::Unstartable { reason } = ended else {
        panic!("the task ran: {ended:?}");
    };
    assert_eq!(reason, "its secrets were not read");
}

#[test]
fn the_debug_text_of_a_task_holds_no_value_and_the_task_receives_it() {
    let mut setup = Setup::new(MANIFEST, &secret("TOKEN"));
    setup.approve();
    let (runs, workspace) = (setup.runs.clone(), setup.workspace.clone());
    let (lock, mut prepared) = setup.prepared();

    assert_eq!(
        read(&runs, &workspace, &lock, &mut prepared),
        Ok(Vec::new())
    );

    let values = prepared.secrets.values().unwrap();
    assert!(!format!("{values:?}").contains(VALUE), "{values:?}");
    let shown = format!("{prepared:?}");
    // The command compares with the made-up value, which is no secret of it.
    let command = "= made-up-value ]";
    assert!(!shown.replace(command, "").contains(VALUE), "{shown}");
    let ended = prepared.run(&mut Open, false, None).unwrap();
    assert!(
        matches!(&ended, TaskEnd::Exited(end) if end.status == phase::ChildStatus::Code(7)),
        "{ended:?}"
    );
}

#[test]
fn only_a_listed_variable_reaches_a_store() {
    let spec = [
        secret("TOKEN"),
        secret("OTHER"),
        variable("SAVED", "source = \"secret\""),
        variable("MADE", "source = \"generated\""),
    ]
    .concat();
    let mut setup = Setup::new(MANIFEST, &spec);
    setup.approve();
    let (runs, workspace) = (setup.runs.clone(), setup.workspace.clone());
    let asked = Arc::clone(&setup.asked);
    let (lock, mut prepared) = setup.prepared();

    read(&runs, &workspace, &lock, &mut prepared).unwrap();

    let asked = asked.lock().unwrap();
    assert_eq!(asked.len(), 1, "{asked:?}");
    assert!(asked[0].contains("TOKEN"), "{asked:?}");
}

#[test]
fn an_approval_that_is_gone_at_the_read_reads_nothing() {
    let mut setup = Setup::new(MANIFEST, &secret("TOKEN"));
    let (runs, workspace) = (setup.runs.clone(), setup.workspace.clone());
    let asked = Arc::clone(&setup.asked);
    let (lock, mut prepared) = setup.prepared();

    let failure = read(&runs, &workspace, &lock, &mut prepared).unwrap_err();

    assert_eq!(failure.problem, SecretProblem::NotGranted);
    assert_eq!(failure.consumer.to_string(), "the task report");
    assert!(asked.lock().unwrap().is_empty());
}

#[test]
fn an_approval_revoked_while_the_task_waits_for_its_place_starts_nothing() {
    for unset in ["required", "optional"] {
        let ran = "ran";
        let manifest = MANIFEST.replace(
            "[ \\\"$TOKEN\\\"",
            &format!("touch {ran}; [ \\\"$TOKEN\\\""),
        );
        let spec = secret("TOKEN").replace("\"required\"", &format!("\"{unset}\""));
        let mut setup = Setup::new(&manifest, &spec);
        setup.approve();
        let (runs, workspace) = (setup.runs.clone(), setup.workspace.clone());
        let (lock, mut prepared) = setup.prepared();
        read(&runs, &workspace, &lock, &mut prepared).unwrap();
        let ended = Arc::new(Mutex::new(Vec::new()));
        let mut revoking = Revoking {
            runs: &runs,
            repository: GrantRepository::of(&workspace).remove(0),
            ended: Arc::clone(&ended),
        };

        let end = prepared.run(&mut revoking, false, None).unwrap();

        let TaskEnd::Withheld(failure) = end else {
            panic!("{unset}: the task ran: {end:?}");
        };
        assert_eq!(failure.problem, SecretProblem::NotGranted, "{unset}");
        assert_eq!(failure.variable, "TOKEN");
        assert_eq!(failure.missing.len(), 1);
        assert_eq!(*ended.lock().unwrap(), [None], "the place ends once");
        assert!(!workspace.path.join("app").join(ran).exists(), "{unset}");
    }
}

#[test]
fn a_withdrawn_read_that_the_task_does_not_declare_is_a_failure_too() {
    let mut setup = Setup::new(MANIFEST, &secret("TOKEN"));
    setup.approve();
    let (runs, workspace) = (setup.runs.clone(), setup.workspace.clone());
    let (lock, mut prepared) = setup.prepared();
    read(&runs, &workspace, &lock, &mut prepared).unwrap();
    let ReceivedSecrets::Read {
        read: Some(read), ..
    } = &mut prepared.secrets
    else {
        panic!("the values were read");
    };
    read.reads = vec![SecretRead::new(
        "OTHER",
        "1password",
        "op://acme/shop/OTHER",
    )];

    let ended = prepared.run(&mut Open, false, None).unwrap();

    let TaskEnd::Withheld(failure) = ended else {
        panic!("the task ran: {ended:?}");
    };
    assert_eq!(failure.problem, SecretProblem::NotGranted);
    assert_eq!(failure.variable, "OTHER");
}

/// Returns the path of the secret grant file of `setup`.
#[expect(
    clippy::disallowed_methods,
    reason = "the test finds the grant file, which phase names"
)]
fn secret_grant(setup: &Setup) -> PathBuf {
    let grants = std::fs::read_dir(setup.dir.path().join("phase/grants")).unwrap();
    let mut paths = grants.map(|entry| entry.unwrap().path());
    let found = paths.find(|path| path.to_string_lossy().ends_with(".secrets.json"));
    found.unwrap()
}

#[test]
fn a_grant_file_that_cannot_be_read_once_the_task_has_its_place_starts_nothing() {
    let mut setup = Setup::new(MANIFEST, &secret("TOKEN"));
    setup.approve();
    let (runs, workspace) = (setup.runs.clone(), setup.workspace.clone());
    let grant = secret_grant(&setup);
    let (lock, mut prepared) = setup.prepared();
    read(&runs, &workspace, &lock, &mut prepared).unwrap();
    write(grant, "{");

    let ended = prepared.run(&mut Open, false, None).unwrap();

    let TaskEnd::Withheld(failure) = ended else {
        panic!("the task ran: {ended:?}");
    };
    assert!(
        matches!(&failure.problem, SecretProblem::Unavailable { reason } if reason.contains("cannot be read")),
        "{failure:?}"
    );
}

#[test]
fn a_starmap_file_with_a_mode_or_a_group_of_other_variables_gives_a_task_its_secret() {
    let setting = |name: &str| {
        variable(name, "source = \"setting\"")
            .replace("withheld", "shown")
            .replace("\"required\"", "\"optional\"")
    };
    let mode = "[mode]\nvariable = \"APP_ENV\"\nproduction = [\"production\"]\n\n";
    let group = "[groups.shop]\nvariables = [\"TOKEN\", \"SHOP_USER\"]\n\n";
    let others = [secret("TOKEN"), setting("APP_ENV"), setting("SHOP_USER")].concat();
    for tables in [mode.to_owned(), group.to_owned(), [mode, group].concat()] {
        let mut setup = Setup::new(MANIFEST, &[tables.as_str(), &others].concat());
        setup.approve();
        let (runs, workspace) = (setup.runs.clone(), setup.workspace.clone());
        let (lock, mut prepared) = setup.prepared();

        assert_eq!(
            read(&runs, &workspace, &lock, &mut prepared),
            Ok(Vec::new()),
            "{tables}"
        );
        let ended = prepared.run(&mut Open, false, None).unwrap();
        assert!(
            matches!(&ended, TaskEnd::Exited(end) if end.status == phase::ChildStatus::Code(7)),
            "{tables}: {ended:?}"
        );
    }
}

#[test]
fn the_lock_of_another_workspace_reads_nothing() {
    let mut setup = Setup::new(MANIFEST, &secret("TOKEN"));
    setup.approve();
    let (runs, workspace) = (setup.runs.clone(), setup.workspace.clone());
    let (_lock, mut prepared) = setup.prepared();
    let other = runs.lock(&"other".parse().unwrap()).unwrap();
    let manifest = workspace.manifest().unwrap().unwrap();

    let read = runs.read_task_secrets(&other, &workspace, &manifest, &mut prepared, &mut |_| {});

    assert!(matches!(read, Err(Error::WrongLock { .. })), "{read:?}");
}

/// Returns why the secrets of the task cannot be planned from `spec`.
fn refused(spec: &str) -> Unrunnable {
    let setup = Setup::new(MANIFEST, spec);
    setup.asks().unwrap_err()
}

#[test]
fn a_task_secret_that_the_starmap_file_does_not_declare_is_refused() {
    let unrunnable = refused(&secret("OTHER"));
    assert_eq!(
        unrunnable.message,
        "the task `report` lists `TOKEN` in `secrets`, and the starmap file `starmap.toml` does not declare it"
    );
    assert_eq!(
        unrunnable.kind,
        UnrunnableKind::TaskSecret {
            variable: "TOKEN".to_owned(),
            file: Some("starmap.toml".into()),
        }
    );
    let setup = Setup::new(MANIFEST, "");
    std::fs::remove_file(setup.workspace.path.join("app/starmap.toml")).unwrap();
    let missing = setup.asks().unwrap_err().message;
    assert!(
        missing.ends_with("`starmap.toml` does not exist"),
        "{missing}"
    );
}

#[test]
fn a_generated_variable_in_a_task_s_secrets_is_refused() {
    for (source, why) in [
        (
            "source = \"generated\"",
            "does not declare it with source = \"secret\"",
        ),
        ("source = \"secret\"", "declares it without a reference"),
    ] {
        let message = refused(&variable("TOKEN", source)).message;
        assert!(message.ends_with(why), "{message}");
    }
}

#[test]
fn a_starmap_file_that_does_not_parse_names_the_task_and_quotes_no_reference() {
    let unrunnable = refused(&secret("TOKEN").replace("op://acme", "op:/acme"));
    assert!(
        matches!(unrunnable.kind, UnrunnableKind::StarmapInvalid { .. }),
        "{unrunnable:?}"
    );
    assert_eq!(unrunnable.unit, None);
    let message = unrunnable.message;
    assert!(
        message.starts_with("the secrets of the task `report`: "),
        "{message}"
    );
    assert!(!message.contains("acme"), "{message}");
}

#[test]
fn the_starmap_key_names_a_file_whatever_the_dir_is() {
    let manifest = format!("{MANIFEST}dir = \"sub\"\nstarmap = \"./own.toml\"\n");
    let setup = Setup::new("", "");
    let app = setup.workspace.path.join("app");
    write(app.join("own.toml"), secret("TOKEN"));
    write(app.join("mxv.toml"), manifest.as_str());

    let asks = setup.asks().unwrap();

    assert_eq!(asks[0].secrets()[0].file, app.join("own.toml"));

    write(
        app.join("mxv.toml"),
        manifest.replace("starmap = \"./own.toml\"\n", ""),
    );
    std::fs::create_dir_all(app.join("sub")).unwrap();
    write(app.join("sub/starmap.toml"), secret("TOKEN"));
    let asks = setup.asks().unwrap();
    assert_eq!(asks[0].secrets()[0].file, app.join("sub/starmap.toml"));
}
