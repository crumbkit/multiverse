#![expect(
    clippy::disallowed_methods,
    reason = "the tests read the files and directories that they and the code under test write"
)]

use std::cell::RefCell;
use std::io;
use std::path::PathBuf;
use std::time::Duration;

use tempfile::TempDir;

use super::*;
use crate::archive::RestoreOutcome;
use crate::archive::RestorePlan;
use crate::archive::{
    Archive, ArchiveOptions, ArchiveOutcome, ArchivePlan, ArchivePlanned, ArchiveState,
};
use crate::archive::{Archives, RestoreOptions, RestorePlanned};
use crate::git::Git;
use crate::name::WorkspaceName;
use crate::record::Workspace;
use crate::store::Store;
use crate::testing::{Fixture, fixture, git, write};
use crate::workspaces::{Allow, Mode, NewOutcome};

mod as_planned;
mod changed_since_merged;
mod expiry;

type Hook = Box<dyn FnMut(&str) -> Result<(), Error>>;

thread_local! {
    static HOOK: RefCell<Option<Hook>> = const { RefCell::new(None) };
}

/// Runs the hook of this test's thread at `step`.
fn at_checkpoint(step: &str) -> Result<(), Error> {
    HOOK.with(|hook| match hook.borrow_mut().as_mut() {
        Some(run) => run(step),
        None => Ok(()),
    })
}

fn set_hook(run: impl FnMut(&str) -> Result<(), Error> + 'static) {
    HOOK.with(|hook| *hook.borrow_mut() = Some(Box::new(run)));
}

/// Makes the run fail at `wanted`, as a run that stopped there would.
fn stop_at(wanted: &'static str) {
    set_hook(move |step| {
        if step == wanted {
            Err(Error::Unwritable {
                path: PathBuf::from(step),
                source: io::Error::other("stopped by the test"),
            })
        } else {
            Ok(())
        }
    });
}

struct Setup {
    fixture: Fixture,
    base: PathBuf,
    _dir: TempDir,
    workspaces: Workspaces<Git>,
    archives: Archives,
    runs: Runs,
}

fn fresh() -> Setup {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().canonicalize().unwrap();
    let mut workspaces = Workspaces::new(Store::new(base.join("state")), Git, base.join("mirrors"));
    workspaces.checkpoint = at_checkpoint;
    HOOK.with(|hook| *hook.borrow_mut() = None);
    Setup {
        fixture: fixture(),
        runs: Runs::new(&base.join("runs"))
            .with_lock_wait(Duration::from_millis(100))
            .with_services(base.join("data/mxv/services")),
        archives: Archives::new(base.join("archives"), base.join("data/archives")),
        base,
        _dir: dir,
        workspaces,
    }
}

fn name() -> WorkspaceName {
    "triage".parse().unwrap()
}

impl Setup {
    fn create(&self) -> Workspace {
        let outcome = self
            .workspaces
            .create(
                &self.base.join("mxv"),
                &name(),
                &self.fixture.clone,
                Mode::Change,
            )
            .unwrap();
        let NewOutcome::Created(workspace) = outcome else {
            panic!("{outcome:?}");
        };
        workspace
    }

    fn removal(&self) -> Removal {
        let plan = self
            .workspaces
            .plan_removal(&name(), Allow::default())
            .unwrap();
        let RemovalPlan::Ready(removal) = plan else {
            panic!("{plan:?}");
        };
        removal
    }

    fn lifecycle(&self) -> Lifecycle<'_, Git> {
        Lifecycle::new(&self.workspaces, &self.archives, &self.runs)
    }

    /// Writes a file in the run directory of the workspace, as a run that
    /// started a process would.
    fn leave_run_file(&self) -> PathBuf {
        let file = self.runs.workspace_dir(&name()).join("web.log");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        write(&file, "ready\n");
        file
    }

    /// Archives the workspace and finishes the archive.
    fn archive(&self) -> Archive {
        let planned = self
            .workspaces
            .plan_archive(
                &self.archives,
                &name(),
                ArchiveOptions::default(),
                Mode::Change,
            )
            .unwrap();
        let ArchivePlanned::Ready(plan) = planned else {
            panic!("{planned:?}");
        };
        let plan = *plan;
        match self.workspaces.archive(&self.archives, plan).unwrap() {
            ArchiveOutcome::Retired { archive, .. } => *archive,
            ArchiveOutcome::Refused(refusal) => panic!("{refusal:?}"),
        }
    }

    /// Restores the archive, which rebuilds the workspace and deletes the
    /// archive.
    fn restore(&self) {
        let planned = self
            .workspaces
            .plan_restore(&self.archives, &name(), RestoreOptions::default())
            .unwrap();
        let RestorePlanned::Ready(plan) = planned else {
            panic!("{planned:?}");
        };
        let plan = *plan;
        match self
            .workspaces
            .restore(&self.archives, plan, &self.runs)
            .unwrap()
        {
            RestoreOutcome::Restored(_) => {}
            RestoreOutcome::Refused(refusal) => panic!("{refusal:?}"),
        }
    }

    fn archive_record(&self) -> Option<Archive> {
        self.archives.read(&name()).unwrap()
    }

    /// Returns the pin references that the repository holds for `archive`.
    fn pins_of(&self, archive: &Archive) -> String {
        let pin = &archive.checkouts[0].pin;
        let dir = pin.strip_suffix("head").unwrap();
        git(
            archive.checkouts[0].pin_repository(),
            &["for-each-ref", "--format=%(refname)", dir],
        )
    }

    /// Writes the service data of `workspace` as its first `up` of a
    /// postgres and a redis service would: the secret, a cluster and the
    /// unwritable working directory of `mxv-redis`.
    fn plant_service_data(&self, workspace: &Workspace) -> PathBuf {
        let id = workspace
            .id
            .as_ref()
            .expect("a new workspace has a stable id");
        let data = self.runs.service_data(id).unwrap();
        data.ensure_secret().unwrap();
        data.ensure_redis().unwrap();
        std::fs::create_dir_all(data.postgres()).unwrap();
        write(data.postgres().join("PG_VERSION"), "18\n");
        data.dir().to_path_buf()
    }

    fn record_exists(&self) -> bool {
        self.workspaces.store.read(&name()).unwrap().is_some()
    }
}

#[test]
fn remove_fails_busy_while_another_command_holds_the_lock_and_deletes_nothing() {
    let setup = fresh();
    let workspace = setup.create();
    let removal = setup.removal();
    let held = setup.runs.lock(&name()).unwrap();

    let outcome = setup.lifecycle().remove(removal, &RemoveAsked::default());

    assert!(matches!(outcome, Err(Error::Busy { .. })), "{outcome:?}");
    assert!(workspace.checkouts[0].path.is_dir());
    assert!(setup.record_exists());
    drop(held);
}

thread_local! {
    /// What the record held when the test's forget ran: the id it was
    /// given, and whether the workspace's record still existed.
    static FORGOTTEN: RefCell<Vec<(phase::WorkspaceId, bool)>> = const { RefCell::new(Vec::new()) };
    /// The store that the test's forget reads the record from.
    static FORGET_STORE: RefCell<Option<Store>> = const { RefCell::new(None) };
}

/// Notes the id it is given and whether the record still exists.
fn note_forget(_: &KeychainPlace, id: &phase::WorkspaceId) -> Result<usize, Error> {
    let exists = FORGET_STORE.with(|store| {
        store
            .borrow()
            .as_ref()
            .is_some_and(|store| store.read(&name()).unwrap().is_some())
    });
    FORGOTTEN.with(|seen| seen.borrow_mut().push((id.clone(), exists)));
    Ok(1)
}

/// Refuses as a locked Keychain would.
fn refuse_forget(_: &KeychainPlace, _: &phase::WorkspaceId) -> Result<usize, Error> {
    Err(Error::KeychainRefused {
        service: "starmap.mxv-test".to_owned(),
        reason: "the keychain is locked".to_owned(),
    })
}

#[test]
fn remove_deletes_the_workspaces_secrets_by_its_stable_id_before_its_record() {
    let setup = fresh();
    let workspace = setup.create();
    let id = workspace
        .id
        .clone()
        .expect("a new workspace has a stable id");
    FORGET_STORE.with(|store| *store.borrow_mut() = Some(Store::new(setup.base.join("state"))));
    FORGOTTEN.with(|seen| seen.borrow_mut().clear());

    let outcome = setup
        .lifecycle()
        .with_forget(note_forget)
        .remove(setup.removal(), &RemoveAsked::default())
        .unwrap();

    assert!(
        matches!(&outcome, Removed::Done(done) if done.secrets == 1),
        "{outcome:?}"
    );
    assert_eq!(FORGOTTEN.with(|seen| seen.borrow().clone()), [(id, true)]);
    assert!(!setup.record_exists());
}

#[test]
fn a_keychain_that_refuses_keeps_the_record_and_the_checkouts_so_remove_can_run_again() {
    let setup = fresh();
    let workspace = setup.create();

    let outcome = setup
        .lifecycle()
        .with_forget(refuse_forget)
        .remove(setup.removal(), &RemoveAsked::default());

    assert!(
        matches!(outcome, Err(Error::KeychainRefused { .. })),
        "{outcome:?}"
    );
    assert!(setup.record_exists());
    assert!(workspace.checkouts[0].path.is_dir());
    let again = setup
        .lifecycle()
        .remove(setup.removal(), &RemoveAsked::default())
        .unwrap();
    assert!(matches!(again, Removed::Done(_)), "{again:?}");
}

#[test]
fn remove_holds_the_lock_at_every_step() {
    let setup = fresh();
    setup.create();
    setup.leave_run_file();
    let removal = setup.removal();
    let probe = Runs::new(&setup.base.join("runs")).with_lock_wait(Duration::ZERO);
    let seen = std::rc::Rc::new(RefCell::new(Vec::new()));
    let log = std::rc::Rc::clone(&seen);
    set_hook(move |step| {
        log.borrow_mut()
            .push((step.to_owned(), probe.lock(&name()).is_err()));
        Ok(())
    });

    let outcome = setup
        .lifecycle()
        .remove(removal, &RemoveAsked::default())
        .unwrap();

    assert!(matches!(outcome, Removed::Done(_)), "{outcome:?}");
    let steps = seen.borrow().clone();
    assert_eq!(
        steps,
        ["stopped", "delete", "removed", "forgotten", "services"]
            .map(|step| (step.to_owned(), true))
    );
    assert!(
        setup.runs.lock(&name()).is_ok(),
        "the lock is free afterwards"
    );
}

#[test]
fn a_removal_stopped_after_each_step_is_finished_by_remove_or_by_repair_orphans() {
    // A stop after `stopped` leaves the whole workspace, and a second
    // removal finishes it.
    let setup = fresh();
    setup.create();
    let run_file = setup.leave_run_file();
    stop_at("stopped");
    let first = setup
        .lifecycle()
        .remove(setup.removal(), &RemoveAsked::default());
    assert!(matches!(first, Err(Error::Unwritable { .. })), "{first:?}");
    assert!(setup.record_exists());
    assert!(run_file.exists());
    HOOK.with(|hook| *hook.borrow_mut() = None);
    let second = setup
        .lifecycle()
        .remove(setup.removal(), &RemoveAsked::default())
        .unwrap();
    assert!(matches!(second, Removed::Done(_)), "{second:?}");
    assert!(!setup.record_exists());
    assert!(!run_file.exists());

    // A stop after `removed` or `forgotten` leaves no record. A second
    // removal reports that nothing is left to remove, and the run files
    // stay for `mxv repair --orphans`, which deletes the files of a name
    // that no record holds.
    for step in ["removed", "forgotten"] {
        let each = fresh();
        each.create();
        let run_file = each.leave_run_file();
        let removal = each.removal();
        stop_at(step);
        let first = each
            .lifecycle()
            .remove(removal.clone(), &RemoveAsked::default());
        assert!(
            matches!(first, Ok(Removed::Unfinished(_))),
            "{step}: {first:?}"
        );
        assert!(!each.record_exists(), "{step}");
        HOOK.with(|hook| *hook.borrow_mut() = None);
        let second = each
            .lifecycle()
            .remove(removal, &RemoveAsked::default())
            .unwrap();
        assert!(matches!(second, Removed::Unchanged), "{step}: {second:?}");
        assert_eq!(run_file.exists(), step == "removed", "{step}");
    }
}

#[test]
fn a_removal_that_fails_after_the_record_is_deleted_is_unfinished_and_names_what_remains() {
    for (stop, step) in [
        ("removed", RemovalStep::RunFiles),
        ("forgotten", RemovalStep::ServiceData),
    ] {
        let setup = fresh();
        let workspace = setup.create();
        let run_file = setup.leave_run_file();
        let services = setup.plant_service_data(&workspace);
        stop_at(stop);

        let outcome = setup
            .lifecycle()
            .remove(setup.removal(), &RemoveAsked::default())
            .unwrap();

        let Removed::Unfinished(unfinished) = outcome else {
            panic!("{stop}: {outcome:?}");
        };
        assert_eq!(unfinished.step, step, "{stop}");
        assert_eq!(unfinished.removal.workspace, workspace, "{stop}");
        assert!(
            matches!(unfinished.error, Error::Unwritable { .. }),
            "{stop}: {:?}",
            unfinished.error
        );
        let run_files = (step == RemovalStep::RunFiles).then(|| setup.runs.workspace_dir(&name()));
        assert_eq!(
            unfinished.left,
            Leftovers {
                run_files,
                phase: Vec::new(),
                services: Some(services.clone()),
            },
            "{stop}"
        );
        assert!(!setup.record_exists(), "{stop}");
        assert_eq!(run_file.exists(), step == RemovalStep::RunFiles, "{stop}");
        assert!(services.join("secret").is_file(), "{stop}");
        assert!(
            setup.runs.lock(&name()).is_ok(),
            "{stop}: the lock is free afterwards"
        );
    }
}

#[test]
fn an_unfinished_removal_of_a_workspace_without_service_data_names_none() {
    let setup = fresh();
    setup.create();
    setup.leave_run_file();
    stop_at("removed");

    let outcome = setup
        .lifecycle()
        .remove(setup.removal(), &RemoveAsked::default())
        .unwrap();

    let Removed::Unfinished(unfinished) = outcome else {
        panic!("{outcome:?}");
    };
    assert_eq!(unfinished.left.services, None);
}

#[test]
fn a_removal_that_fails_before_the_record_is_deleted_returns_its_error_and_keeps_the_record() {
    let setup = fresh();
    let workspace = setup.create();
    let services = setup.plant_service_data(&workspace);
    stop_at("stopped");

    let outcome = setup
        .lifecycle()
        .remove(setup.removal(), &RemoveAsked::default());

    assert!(
        matches!(outcome, Err(Error::Unwritable { .. })),
        "{outcome:?}"
    );
    assert!(setup.record_exists());
    assert!(workspace.checkouts[0].path.is_dir());
    assert!(services.join("secret").is_file());
}

#[test]
fn remove_deletes_the_workspaces_service_data_and_names_its_directory() {
    let setup = fresh();
    let workspace = setup.create();
    let services = setup.plant_service_data(&workspace);

    let outcome = setup
        .lifecycle()
        .remove(setup.removal(), &RemoveAsked::default())
        .unwrap();

    let Removed::Done(done) = outcome else {
        panic!("{outcome:?}");
    };
    assert_eq!(done.services.as_deref(), Some(services.as_path()));
    assert!(!services.exists(), "{}", services.display());
    assert!(!setup.record_exists());
}

#[test]
fn a_workspace_without_service_data_is_removed_and_names_no_service_directory() {
    let setup = fresh();
    setup.create();

    let outcome = setup
        .lifecycle()
        .remove(setup.removal(), &RemoveAsked::default())
        .unwrap();

    let Removed::Done(done) = outcome else {
        panic!("{outcome:?}");
    };
    assert_eq!(done.services, None);
}

#[test]
fn a_removal_that_refuses_keeps_the_service_data() {
    let setup = fresh();
    let workspace = setup.create();
    let services = setup.plant_service_data(&workspace);
    let lifecycle = setup
        .lifecycle()
        .with_in_use(|_| Ok(Some("a shell works in it".to_owned())));

    let outcome = lifecycle
        .remove(setup.removal(), &RemoveAsked::default())
        .unwrap();

    assert!(matches!(outcome, Removed::InUse(_)), "{outcome:?}");
    assert!(services.join("secret").is_file());
    assert!(services.join("postgres/PG_VERSION").is_file());
}

#[test]
fn a_removal_stopped_before_its_service_data_leaves_it_for_repair_orphans() {
    let setup = fresh();
    let workspace = setup.create();
    let services = setup.plant_service_data(&workspace);
    stop_at("forgotten");

    let first = setup
        .lifecycle()
        .remove(setup.removal(), &RemoveAsked::default());

    assert!(matches!(first, Ok(Removed::Unfinished(_))), "{first:?}");
    assert!(!setup.record_exists());
    assert!(services.join("secret").is_file());
    HOOK.with(|hook| *hook.borrow_mut() = None);
    let found = setup
        .workspaces
        .orphans(&setup.archives, &setup.runs)
        .unwrap();
    let orphan = found
        .iter()
        .find(|orphan| orphan.path == services)
        .unwrap_or_else(|| panic!("{found:?}"));
    let swept = setup
        .workspaces
        .sweep_orphan(&setup.archives, &setup.runs, orphan)
        .unwrap();
    assert!(matches!(swept, crate::health::Swept::Deleted), "{swept:?}");
    assert!(!services.exists());
}

#[test]
fn archive_keeps_the_service_data_and_restore_reuses_it_by_the_stable_id() {
    let setup = fresh();
    let workspace = setup.create();
    let services = setup.plant_service_data(&workspace);
    let secret = std::fs::read_to_string(services.join("secret")).unwrap();

    let archive = setup.archive();
    assert_eq!(archive.workspace_id, workspace.id);
    assert_eq!(
        std::fs::read_to_string(services.join("secret")).unwrap(),
        secret
    );
    assert!(services.join("postgres/PG_VERSION").is_file());

    setup.restore();
    let restored = setup.workspaces.store.read(&name()).unwrap().unwrap();
    let data = setup
        .runs
        .service_data(restored.id.as_ref().unwrap())
        .unwrap();
    assert_eq!(data.dir(), services.as_path());
    assert_eq!(
        std::fs::read_to_string(services.join("secret")).unwrap(),
        secret
    );
}

#[test]
fn deleting_an_archive_deletes_its_service_data_and_names_its_directory() {
    let setup = fresh();
    let workspace = setup.create();
    let services = setup.plant_service_data(&workspace);
    let archive = setup.archive();

    let outcome = setup
        .lifecycle()
        .delete_archive(&archive, &VolumesAsked::default())
        .unwrap();

    let ArchiveDeleted::Done(removed) = outcome else {
        panic!("{outcome:?}");
    };
    assert_eq!(removed.services.as_deref(), Some(services.as_path()));
    assert!(!services.exists());
}

#[test]
fn a_removal_whose_in_use_check_names_a_process_deletes_nothing() {
    let setup = fresh();
    let workspace = setup.create();
    let lifecycle = setup
        .lifecycle()
        .with_in_use(|_| Ok(Some("a shell works in it".to_owned())));

    let outcome = lifecycle
        .remove(setup.removal(), &RemoveAsked::default())
        .unwrap();

    let Removed::InUse(reason) = outcome else {
        panic!("{outcome:?}");
    };
    assert_eq!(reason, "a shell works in it");
    assert!(workspace.checkouts[0].path.is_dir());
    assert!(setup.record_exists());
}

#[test]
fn a_forced_removal_does_not_ask_the_in_use_check() {
    let setup = fresh();
    let workspace = setup.create();
    let lifecycle = setup
        .lifecycle()
        .with_in_use(|_| Ok(Some("a shell works in it".to_owned())));

    let outcome = lifecycle
        .remove(setup.removal(), &RemoveAsked::new(true))
        .unwrap();

    assert!(matches!(outcome, Removed::Done(_)), "{outcome:?}");
    assert!(!workspace.checkouts[0].path.exists());
    assert!(!setup.record_exists());
}

#[test]
fn remove_of_a_workspace_recreated_under_its_name_stops_nothing_and_refuses() {
    let setup = fresh();
    setup.create();
    let removal = setup.removal();
    // Another command removed the workspace and made a new one under the
    // name, which stores a different record.
    let mut recreated = removal.workspace.clone();
    recreated.ports.insert("api".to_owned(), 31_000);
    setup.workspaces.store.update(&mut recreated).unwrap();
    let steps = std::rc::Rc::new(RefCell::new(0_u32));
    let count = std::rc::Rc::clone(&steps);
    set_hook(move |_| {
        *count.borrow_mut() += 1;
        Ok(())
    });

    let outcome = setup
        .lifecycle()
        .remove(removal, &RemoveAsked::default())
        .unwrap();

    assert!(matches!(outcome, Removed::Changed), "{outcome:?}");
    assert_eq!(*steps.borrow(), 0, "nothing stopped or deleted");
    assert!(setup.record_exists());
}

/// Archives the workspace, which holds an ignored file, restores it, and
/// archives it again, so the name holds a second archive with its own id,
/// pins and tar of ignored files.
fn archived_twice(setup: &Setup) -> (Archive, Archive) {
    let workspace = setup.create();
    let checkout = &workspace.checkouts[0].path;
    write(checkout.join(".gitignore"), ".env\n");
    git(checkout, &["add", ".gitignore"]);
    git(checkout, &["commit", "--quiet", "-m", "Ignore"]);
    write(checkout.join(".env"), "SECRET=1\n");
    let first = setup.archive();
    setup.restore();
    let second = setup.archive();
    assert_ne!(first.id, second.id);
    (first, second)
}

#[test]
fn deleting_an_archive_that_was_restored_and_archived_again_keeps_the_new_archive_and_its_pins() {
    let setup = fresh();
    let (first, second) = archived_twice(&setup);
    assert!(!setup.pins_of(&second).is_empty());

    let outcome = setup
        .lifecycle()
        .delete_archive(&first, &VolumesAsked::default())
        .unwrap();

    assert!(matches!(outcome, ArchiveDeleted::Changed), "{outcome:?}");
    assert_eq!(setup.archive_record().as_ref(), Some(&second));
    assert!(
        !setup.pins_of(&second).is_empty(),
        "the new archive's pins are gone"
    );
}

#[test]
fn deleting_an_archive_that_another_command_deleted_has_nothing_to_do() {
    let setup = fresh();
    setup.create();
    let archive = setup.archive();
    let first = setup
        .lifecycle()
        .delete_archive(&archive, &VolumesAsked::default())
        .unwrap();
    assert!(matches!(first, ArchiveDeleted::Done(_)), "{first:?}");
    assert_eq!(setup.archive_record(), None);

    let second = setup
        .lifecycle()
        .delete_archive(&archive, &VolumesAsked::default())
        .unwrap();

    assert!(matches!(second, ArchiveDeleted::Unchanged), "{second:?}");
}

#[test]
fn deleting_an_archive_fails_busy_while_another_command_holds_the_lock_and_deletes_nothing() {
    let setup = fresh();
    setup.create();
    let archive = setup.archive();
    let held = setup.runs.lock(&name()).unwrap();

    let outcome = setup
        .lifecycle()
        .delete_archive(&archive, &VolumesAsked::default());

    assert!(matches!(outcome, Err(Error::Busy { .. })), "{outcome:?}");
    assert_eq!(setup.archive_record().as_ref(), Some(&archive));
    assert!(!setup.pins_of(&archive).is_empty());
    drop(held);
}

#[test]
fn an_archive_deletion_stopped_after_each_step_finishes_when_it_runs_again() {
    let setup = fresh();
    setup.create();
    let archive = setup.archive();
    stop_at("services");
    let first = setup
        .lifecycle()
        .delete_archive(&archive, &VolumesAsked::default());
    assert!(matches!(first, Err(Error::Unwritable { .. })), "{first:?}");
    assert_eq!(setup.archive_record().as_ref(), Some(&archive));
    HOOK.with(|hook| *hook.borrow_mut() = None);

    let second = setup
        .lifecycle()
        .delete_archive(&archive, &VolumesAsked::default())
        .unwrap();

    assert!(matches!(second, ArchiveDeleted::Done(_)), "{second:?}");
    assert_eq!(setup.archive_record(), None);
    assert_eq!(setup.pins_of(&archive), "");
}

#[test]
fn deleting_an_archive_holds_the_lock_at_every_step() {
    let setup = fresh();
    setup.create();
    let archive = setup.archive();
    let probe = Runs::new(&setup.base.join("runs")).with_lock_wait(Duration::ZERO);
    let seen = std::rc::Rc::new(RefCell::new(Vec::new()));
    let log = std::rc::Rc::clone(&seen);
    set_hook(move |step| {
        log.borrow_mut()
            .push((step.to_owned(), probe.lock(&name()).is_err()));
        Ok(())
    });

    let outcome = setup
        .lifecycle()
        .delete_archive(&archive, &VolumesAsked::default())
        .unwrap();

    assert!(matches!(outcome, ArchiveDeleted::Done(_)), "{outcome:?}");
    assert_eq!(
        *seen.borrow(),
        [("services".to_owned(), true), ("unpinned".to_owned(), true)]
    );
    assert!(setup.runs.lock(&name()).is_ok());
}

#[test]
fn deleting_a_legacy_retired_archive_deletes_it_cleanly() {
    let setup = fresh();
    setup.create();
    let archive = setup.archive();
    let record = setup.archives.dir_of(&name()).join("archive.json");
    let text = std::fs::read_to_string(&record).unwrap();
    assert!(text.contains("\"state\": \"archived\""), "{text}");
    #[expect(
        clippy::disallowed_methods,
        reason = "the test sets the state of a record, as an older mxv could leave it"
    )]
    std::fs::write(
        &record,
        text.replace("\"state\": \"archived\"", "\"state\": \"retired\""),
    )
    .unwrap();
    let retired = setup.archive_record().unwrap();
    assert_eq!(retired.state, ArchiveState::Retired);

    let outcome = setup
        .lifecycle()
        .delete_archive(&retired, &VolumesAsked::default())
        .unwrap();

    assert!(matches!(outcome, ArchiveDeleted::Done(_)), "{outcome:?}");
    assert_eq!(setup.archive_record(), None);
    assert_eq!(setup.pins_of(&archive), "");
}

thread_local! {
    /// The ids that the test's archive forget was given, each with whether
    /// the archive's record still existed when it ran.
    static ARCHIVE_FORGOTTEN: RefCell<Vec<(phase::WorkspaceId, bool)>> = const { RefCell::new(Vec::new()) };
    /// The archives that the test's archive forget reads the record from.
    static FORGET_ARCHIVES: RefCell<Option<Archives>> = const { RefCell::new(None) };
}

/// Notes the id it is given and whether the archive's record still exists.
fn note_archive_forget(_: &KeychainPlace, id: &phase::WorkspaceId) -> Result<usize, Error> {
    let exists = FORGET_ARCHIVES.with(|archives| {
        archives
            .borrow()
            .as_ref()
            .is_some_and(|archives| archives.read(&name()).unwrap().is_some())
    });
    ARCHIVE_FORGOTTEN.with(|seen| seen.borrow_mut().push((id.clone(), exists)));
    Ok(1)
}

impl Setup {
    /// Makes the test's archive forget read this setup's archives.
    fn watch_archive_forget(&self) {
        FORGET_ARCHIVES.with(|archives| {
            *archives.borrow_mut() = Some(Archives::new(
                self.base.join("archives"),
                self.base.join("data/archives"),
            ));
        });
        ARCHIVE_FORGOTTEN.with(|seen| seen.borrow_mut().clear());
    }
}

#[test]
fn deleting_an_archive_deletes_the_workspaces_secrets_by_its_stable_id_before_its_record() {
    let setup = fresh();
    let workspace = setup.create();
    let id = workspace
        .id
        .clone()
        .expect("a new workspace has a stable id");
    let archive = setup.archive();
    setup.watch_archive_forget();

    let outcome = setup
        .lifecycle()
        .with_forget(note_archive_forget)
        .delete_archive(&archive, &VolumesAsked::default())
        .unwrap();

    assert!(
        matches!(&outcome, ArchiveDeleted::Done(removed) if removed.secrets == 1),
        "{outcome:?}"
    );
    assert_eq!(
        ARCHIVE_FORGOTTEN.with(|seen| seen.borrow().clone()),
        [(id, true)]
    );
    assert_eq!(setup.archive_record(), None);
}

#[test]
fn deleting_the_archive_that_a_finished_restore_left_keeps_the_restored_workspaces_secrets() {
    let setup = fresh();
    setup.create();
    let archive = setup.archive();
    // A restore that stops after it writes the workspace's record leaves
    // the archive's record, which `mxv restore` then deletes as stale.
    let planned = setup
        .workspaces
        .plan_restore(&setup.archives, &name(), RestoreOptions::default())
        .unwrap();
    let RestorePlanned::Ready(plan) = planned else {
        panic!("{planned:?}");
    };
    stop_at("record");
    let stopped = setup
        .workspaces
        .restore(&setup.archives, *plan, &setup.runs);
    assert!(stopped.is_err(), "{stopped:?}");
    HOOK.with(|hook| *hook.borrow_mut() = None);
    assert!(setup.workspaces.store.read(&name()).unwrap().is_some());
    let stale = setup.archive_record().expect("the stale archive stays");
    assert_eq!(stale.id, archive.id);
    setup.watch_archive_forget();
    let lock = setup.runs.lock(&name()).unwrap();

    let outcome = setup
        .lifecycle()
        .with_forget(note_archive_forget)
        .delete_archive_held(&lock, &stale, &VolumesAsked::default())
        .unwrap();

    assert!(
        matches!(&outcome, ArchiveDeleted::Done(removed) if removed.secrets == 0),
        "{outcome:?}"
    );
    assert_eq!(ARCHIVE_FORGOTTEN.with(|seen| seen.borrow().clone()), []);
    drop(lock);
}

#[test]
fn a_keychain_that_refuses_keeps_the_archive_so_its_deletion_can_run_again() {
    let setup = fresh();
    setup.create();
    let archive = setup.archive();

    let outcome = setup
        .lifecycle()
        .with_forget(refuse_forget)
        .delete_archive(&archive, &VolumesAsked::default());

    assert!(
        matches!(outcome, Err(Error::KeychainRefused { .. })),
        "{outcome:?}"
    );
    assert_eq!(setup.archive_record().as_ref(), Some(&archive));
    assert!(!setup.pins_of(&archive).is_empty());
}

#[test]
fn a_held_deletion_runs_under_the_lock_of_its_caller_without_taking_it_again() {
    let setup = fresh();
    setup.create();
    let archive = setup.archive();
    let lock = setup.runs.lock(&name()).unwrap();

    let outcome = setup
        .lifecycle()
        .delete_archive_held(&lock, &archive, &VolumesAsked::default())
        .unwrap();

    assert!(matches!(outcome, ArchiveDeleted::Done(_)), "{outcome:?}");
    assert_eq!(setup.archive_record(), None);
    drop(lock);
}

impl Setup {
    /// Returns the plan of an archive of the workspace, as the person
    /// confirms it.
    fn archive_plan(&self) -> ArchivePlan {
        let planned = self
            .lifecycle()
            .plan_archive(&name(), ArchiveOptions::default())
            .unwrap();
        let ArchivePlanned::Ready(plan) = planned else {
            panic!("{planned:?}");
        };
        *plan
    }

    /// Returns a probe that asks for the lock with no wait.
    fn probe(&self) -> Runs {
        Runs::new(&self.base.join("runs")).with_lock_wait(Duration::ZERO)
    }
}

#[test]
fn an_archive_plan_releases_the_lock_before_the_question() {
    let setup = fresh();
    setup.create();

    let planned = setup
        .lifecycle()
        .plan_archive(&name(), ArchiveOptions::default())
        .unwrap();

    assert!(matches!(planned, ArchivePlanned::Ready(_)), "{planned:?}");
    assert!(setup.probe().lock(&name()).is_ok());
}

#[test]
fn an_archive_plan_fails_busy_while_another_command_holds_the_lock() {
    let setup = fresh();
    let workspace = setup.create();
    let held = setup.runs.lock(&name()).unwrap();

    let planned = setup
        .lifecycle()
        .plan_archive(&name(), ArchiveOptions::default());

    assert!(matches!(planned, Err(Error::Busy { .. })), "{planned:?}");
    assert!(workspace.checkouts[0].path.is_dir());
    drop(held);
}

#[test]
fn a_second_archive_that_plans_during_the_first_archives_retire_fails_busy_and_moves_no_checkout() {
    let setup = fresh();
    let workspace = setup.create();
    let plan = setup.archive_plan();
    let checkout = workspace.checkouts[0].path.clone();
    let seen = std::rc::Rc::new(RefCell::new(Vec::new()));
    let log = std::rc::Rc::clone(&seen);
    let base = setup.base.clone();
    set_hook(move |step| {
        if step == "pins" {
            // A second archive plans while the first holds the lock during
            // pinning, with its own handles on the same records.
            let workspaces =
                Workspaces::new(Store::new(base.join("state")), Git, base.join("mirrors"));
            let archives = Archives::new(base.join("archives"), base.join("data/archives"));
            let runs = Runs::new(&base.join("runs")).with_lock_wait(Duration::ZERO);
            let second = Lifecycle::new(&workspaces, &archives, &runs)
                .plan_archive(&name(), ArchiveOptions::default());
            log.borrow_mut()
                .push((matches!(second, Err(Error::Busy { .. })), checkout.exists()));
        }
        Ok(())
    });

    let outcome = setup
        .lifecycle()
        .archive(plan, &VolumesAsked::default())
        .unwrap();

    assert!(matches!(outcome, Archived::Done(_)), "{outcome:?}");
    assert_eq!(*seen.borrow(), [(true, true)]);
}

#[test]
fn a_second_archive_after_the_first_finished_has_nothing_to_do() {
    let setup = fresh();
    setup.create();
    let plan = setup.archive_plan();
    let archived = setup.archive();

    let outcome = setup
        .lifecycle()
        .archive(plan, &VolumesAsked::default())
        .unwrap();

    let Archived::Unchanged(found) = outcome else {
        panic!("{outcome:?}");
    };
    assert_eq!(found.id, archived.id);
    assert_eq!(setup.archive_record().as_ref(), Some(&archived));
}

#[test]
fn an_archive_holds_the_lock_from_its_second_plan_to_its_last_write() {
    let setup = fresh();
    setup.create();
    let plan = setup.archive_plan();
    let probe = setup.probe();
    let seen = std::rc::Rc::new(RefCell::new(Vec::new()));
    let log = std::rc::Rc::clone(&seen);
    set_hook(move |step| {
        log.borrow_mut()
            .push((step.to_owned(), probe.lock(&name()).is_err()));
        Ok(())
    });

    let outcome = setup
        .lifecycle()
        .archive(plan, &VolumesAsked::default())
        .unwrap();

    assert!(matches!(outcome, Archived::Done(_)), "{outcome:?}");
    let steps = seen.borrow();
    assert!(
        steps.iter().any(|(step, _)| step == "forgotten"),
        "{steps:?}"
    );
    assert!(steps.iter().all(|(_, held)| *held), "{steps:?}");
    assert!(setup.probe().lock(&name()).is_ok());
}

#[test]
fn an_archive_whose_in_use_check_names_a_process_stops_before_it_retires() {
    let setup = fresh();
    let workspace = setup.create();
    let plan = setup.archive_plan();
    let lifecycle = setup
        .lifecycle()
        .with_in_use(|_| Ok(Some("a shell works in it".to_owned())));

    let outcome = lifecycle.archive(plan, &VolumesAsked::default()).unwrap();

    let Archived::InUse(reason) = outcome else {
        panic!("{outcome:?}");
    };
    assert_eq!(reason, "a shell works in it");
    assert!(workspace.checkouts[0].path.is_dir());
    assert!(setup.record_exists());
    assert_eq!(setup.archive_record(), None);
}

#[test]
fn an_archive_of_a_workspace_that_was_removed_and_made_again_during_the_question_changes_nothing() {
    let setup = fresh();
    let first = setup.create();
    let plan = setup.archive_plan();
    let removed = setup.workspaces.remove(setup.removal()).unwrap();
    assert!(matches!(removed, RemovalOutcome::Done(_)), "{removed:?}");
    let second = setup.create();
    assert_ne!(first.id, second.id);

    let outcome = setup
        .lifecycle()
        .archive(plan, &VolumesAsked::default())
        .unwrap();

    assert!(matches!(outcome, Archived::Changed), "{outcome:?}");
    assert!(setup.workspaces.store.read(&name()).unwrap().is_some());
    assert!(second.path.exists());
}

impl Setup {
    /// Returns the plan of a restore of the archive, as the person confirms
    /// it.
    fn restore_plan(&self) -> RestorePlan {
        let planned = self
            .workspaces
            .plan_restore(&self.archives, &name(), RestoreOptions::default())
            .unwrap();
        let RestorePlanned::Ready(plan) = planned else {
            panic!("{planned:?}");
        };
        *plan
    }
}

#[test]
fn a_restore_fails_busy_while_another_command_holds_the_lock_and_restores_nothing() {
    let setup = fresh();
    setup.create();
    let archive = setup.archive();
    let plan = setup.restore_plan();
    let held = setup.runs.lock(&name()).unwrap();

    let outcome = setup.lifecycle().restore(&plan);

    assert!(matches!(outcome, Err(Error::Busy { .. })), "{outcome:?}");
    drop(held);
    assert!(!setup.record_exists());
    assert_eq!(setup.archive_record().as_ref(), Some(&archive));
}

#[test]
fn a_restore_holds_the_lock_at_every_step() {
    let setup = fresh();
    setup.create();
    setup.archive();
    let plan = setup.restore_plan();
    let probe = setup.probe();
    let seen = std::rc::Rc::new(RefCell::new(Vec::new()));
    let log = std::rc::Rc::clone(&seen);
    set_hook(move |step| {
        log.borrow_mut()
            .push((step.to_owned(), probe.lock(&name()).is_err()));
        Ok(())
    });

    let outcome = setup.lifecycle().restore(&plan).unwrap();

    assert!(matches!(outcome, Restoration::Done(_)), "{outcome:?}");
    let seen = seen.borrow();
    assert!(!seen.is_empty());
    assert!(seen.iter().all(|(_, busy)| *busy), "{seen:?}");
    assert!(setup.runs.lock(&name()).is_ok());
}

#[test]
fn a_second_restore_after_the_first_restored_reports_unchanged_and_changes_nothing() {
    let setup = fresh();
    let workspace = setup.create();
    setup.archive();
    let plan = setup.restore_plan();
    let first = setup.lifecycle().restore(&plan).unwrap();
    assert!(matches!(first, Restoration::Done(_)), "{first:?}");
    let record = setup.workspaces.store.read(&name()).unwrap();

    let second = setup.lifecycle().restore(&plan).unwrap();

    assert!(matches!(second, Restoration::Unchanged), "{second:?}");
    assert_eq!(setup.workspaces.store.read(&name()).unwrap(), record);
    assert!(workspace.checkouts[0].path.is_dir());
}

#[test]
fn a_restore_of_another_archive_than_the_one_confirmed_changes_nothing() {
    let setup = fresh();
    let (first, second) = archived_twice(&setup);
    // The plan names the second archive. A restore and a new archive of
    // the name then replace it with a third while the question is open.
    let plan = setup.restore_plan();
    assert_eq!(plan.archive, second);
    setup.restore();
    let third = setup.archive();
    assert_ne!(third.id, second.id);

    let outcome = setup.lifecycle().restore(&plan).unwrap();

    assert!(matches!(outcome, Restoration::Changed), "{outcome:?}");
    assert!(!setup.record_exists());
    assert_eq!(setup.archive_record().as_ref(), Some(&third));
    assert_ne!(first.id, third.id);
}

#[test]
fn a_restore_stopped_after_its_record_leaves_an_archive_that_a_second_restore_reports_unchanged() {
    let setup = fresh();
    setup.create();
    let archive = setup.archive();
    let plan = setup.restore_plan();
    stop_at("record");
    let first = setup.lifecycle().restore(&plan);
    assert!(matches!(first, Err(Error::Unwritable { .. })), "{first:?}");
    HOOK.with(|hook| *hook.borrow_mut() = None);
    assert_eq!(setup.archive_record().as_ref(), Some(&archive));

    let second = setup.lifecycle().restore(&plan).unwrap();

    assert!(matches!(second, Restoration::Unchanged), "{second:?}");
    assert_eq!(setup.archive_record().as_ref(), Some(&archive));
    assert!(setup.record_exists());
}

#[test]
fn a_held_deletion_refuses_the_lock_of_another_name_and_deletes_nothing() {
    let setup = fresh();
    setup.create();
    let archive = setup.archive();
    let other: WorkspaceName = "other".parse().unwrap();
    let lock = setup.runs.lock(&other).unwrap();

    let refused = setup
        .lifecycle()
        .delete_archive_held(&lock, &archive, &VolumesAsked::default());

    assert!(
        matches!(&refused, Err(Error::WrongLock { locked, acted_on }) if *locked == other && *acted_on == name()),
        "{refused:?}"
    );
    assert_eq!(
        setup.archive_record().as_ref().map(|a| &a.name),
        Some(&name())
    );
}

#[test]
fn remove_yes_locks_once_and_removes_or_refuses_without_replanning() {
    let setup = fresh();
    let workspace = setup.create();
    let checkout = &workspace.checkouts[0].path;

    // Dirty checkout is refused without deleting anything.
    std::fs::write(checkout.join("dirty.txt"), "wip").unwrap();
    let refused = setup
        .lifecycle()
        .remove_yes(&name(), Allow::default(), &RemoveAsked::default())
        .unwrap();
    assert!(
        matches!(refused, Removed::Refused(RemovalPlan::Dirty { .. })),
        "{refused:?}"
    );
    assert!(setup.record_exists());

    // Forced removal deletes under one lock and releases the lock.
    let allow = Allow {
        discard_changes: true,
        delete_unmerged: false,
    };
    let done = setup
        .lifecycle()
        .remove_yes(&name(), allow, &RemoveAsked::new(true))
        .unwrap();
    assert!(matches!(done, Removed::Done(_)), "{done:?}");
    assert!(!setup.record_exists());
    assert!(!workspace.path.exists());
    assert!(setup.runs.lock(&name()).is_ok());

    // Removing again reports Unchanged.
    let again = setup
        .lifecycle()
        .remove_yes(&name(), allow, &RemoveAsked::new(true))
        .unwrap();
    assert!(matches!(again, Removed::Unchanged), "{again:?}");
}

#[test]
fn workspace_in_use_fails_closed_on_unreadable_record_or_sibling_archive() {
    // Case 1: unreadable workspace record keeps archive's service data/secrets.
    let setup = fresh();
    setup.create();
    let archive = setup.archive();
    assert!(
        setup
            .lifecycle()
            .workspace_in_use(&archive)
            .unwrap()
            .is_none()
    );
    let other: WorkspaceName = "other".parse().unwrap();
    let corrupt = setup.workspaces.store.path(&other);
    std::fs::write(&corrupt, "{ corrupt").unwrap();
    assert!(
        setup
            .lifecycle()
            .workspace_in_use(&archive)
            .unwrap()
            .is_some()
    );
    std::fs::remove_file(&corrupt).unwrap();
    assert!(
        setup
            .lifecycle()
            .workspace_in_use(&archive)
            .unwrap()
            .is_none()
    );

    // Case 2: sibling archive sharing workspace_id keeps service data/secrets.
    let sibling_name: WorkspaceName = "triage-2026-12-01".parse().unwrap();
    let sibling_dir = setup.archives.dir_of(&sibling_name);
    std::fs::create_dir_all(&sibling_dir).unwrap();
    let mut sibling: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(setup.archives.dir_of(&name()).join("archive.json")).unwrap(),
    )
    .unwrap();
    sibling["id"] = serde_json::Value::from("b".repeat(32));
    sibling["name"] = serde_json::Value::from("triage-2026-12-01");
    std::fs::write(sibling_dir.join("archive.json"), sibling.to_string()).unwrap();
    assert!(
        setup
            .lifecycle()
            .workspace_in_use(&archive)
            .unwrap()
            .is_some()
    );
}
