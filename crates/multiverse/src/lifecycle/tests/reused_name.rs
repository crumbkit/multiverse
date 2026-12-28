//! An archive of a workspace whose name a finished archive of an earlier
//! workspace holds.

use std::path::Path;

use super::*;

mod undo;

/// The steps of the move of the earlier archive at which a kill leaves two
/// records of one archive: right after the record under the dated name, and
/// right before the deletion of the old directory.
const MOVE_STEPS: [&str; 2] = ["renamed", "entries moved"];

/// Returns the dated name of `archive` with `suffix` after the date.
fn dated(archive: &Archive, suffix: &str) -> WorkspaceName {
    let days = i64::try_from(archive.time / 86_400).unwrap();
    let (year, month, day) = phase::calendar::civil_from_days(days);
    format!("triage-{year:04}-{month:02}-{day:02}{suffix}")
        .parse()
        .unwrap()
}

/// An in-use check that finds a process.
#[expect(
    clippy::unnecessary_wraps,
    reason = "the check of a lifecycle returns a result"
)]
fn in_use(_: &Workspace) -> Result<Option<String>, Error> {
    Ok(Some("a process works in it".to_owned()))
}

impl Setup {
    /// Leaves the finished archive of an earlier workspace, which held a
    /// file of its own, beside a newer workspace of the name.
    pub(super) fn reused(&self) -> Archive {
        let earlier = self.create();
        write(earlier.path.join("notes.md"), "earlier\n");
        write(self.fixture.clone.join(".git/info/exclude"), ".env\n");
        write(earlier.checkouts[0].path.join(".env"), "SECRET=1\n");
        let archive = self.archive();
        // A worktree archive keeps its branch in the repository, which the
        // newer workspace of the name needs.
        git(&self.fixture.clone, &["branch", "-D", "triage"]);
        let newer = self.create();
        write(newer.path.join("notes.md"), "newer\n");
        archive
    }

    /// Stops the archive of the newer workspace at `step`.
    pub(super) fn stop_the_move(&self, step: &'static str) {
        let plan = self.archive_plan();
        stop_at(step);
        let stopped = self.lifecycle().archive(plan, &VolumesAsked::default());
        HOOK.with(|hook| *hook.borrow_mut() = None);
        assert!(
            matches!(stopped, Err(Error::Unwritable { .. })),
            "{step}: {stopped:?}"
        );
    }

    /// Archives the workspace of the name, and returns its archive.
    fn archive_again(&self) -> Archive {
        let outcome = self
            .lifecycle()
            .archive(self.archive_plan(), &VolumesAsked::default())
            .unwrap();
        let Archived::Done(done) = outcome else {
            panic!("{outcome:?}");
        };
        done.finished.archive
    }

    /// Checks that `earlier` is whole under `name` and that nothing is broken.
    fn assert_moved(&self, earlier: &Archive, name: &WorkspaceName) {
        let moved = self.archives.read(name).unwrap().unwrap();
        assert_eq!(moved.id, earlier.id);
        assert_eq!(moved.state, ArchiveState::Archived);
        assert_eq!(notes(self, name), "earlier\n");
        assert_eq!(self.pins_of(&moved), self.pins_of(earlier));
        assert!(!self.pins_of(&moved).is_empty());
        let health = crate::health::classify(
            &Git,
            &self.workspaces.list().unwrap(),
            &self.archives.list().unwrap(),
        );
        assert!(health.archives.is_empty(), "{health:?}");
        assert!(health.workspaces.is_empty(), "{health:?}");
    }
}

/// Returns the archived copy of `notes.md` of the archive `name`.
fn notes(setup: &Setup, name: &WorkspaceName) -> String {
    let mut found = Vec::new();
    let mut dirs = vec![setup.archives.dir_of(name)];
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                dirs.push(path);
            } else if path.ends_with("notes.md") {
                found.push(std::fs::read_to_string(path).unwrap());
            }
        }
    }
    found.concat()
}

#[test]
fn an_archive_killed_while_it_renames_the_older_one_is_finished_by_running_it_again() {
    for step in MOVE_STEPS {
        let setup = fresh();
        let earlier = setup.reused();
        let to = dated(&earlier, "");
        setup.stop_the_move(step);
        for name in [&name(), &to] {
            let half = setup.archives.read(name).unwrap().unwrap();
            assert_eq!(half.id, earlier.id, "{step}: {name}");
        }
        assert!(setup.record_exists(), "{step}");
        assert!(setup.base.join("mxv/triage/notes.md").is_file(), "{step}");

        let newer = setup.archive_again();

        assert_ne!(newer.id, earlier.id, "{step}");
        assert!(!setup.record_exists(), "{step}");
        assert_eq!(setup.archive_record(), Some(newer), "{step}");
        assert_eq!(notes(&setup, &name()), "newer\n", "{step}");
        setup.assert_moved(&earlier, &to);
    }
}

#[test]
fn an_archive_killed_while_it_renames_the_older_one_is_finished_by_a_repair_too() {
    for step in MOVE_STEPS {
        let setup = fresh();
        let earlier = setup.reused();
        let to = dated(&earlier, "");
        setup.stop_the_move(step);

        let planned = setup.repair_plan();
        let repaired = setup.lifecycle().repair(&name(), &planned).unwrap();

        assert!(matches!(repaired, Repairing::Done(_)), "{repaired:?}");
        assert_eq!(setup.archive_record(), None, "{step}");
        assert!(setup.record_exists(), "{step}");
        setup.assert_moved(&earlier, &to);
        setup.archive_again();
        setup.assert_moved(&earlier, &to);
    }
}

#[test]
fn a_dated_copy_whose_files_have_not_all_arrived_is_not_restored() {
    let setup = fresh();
    let earlier = setup.reused();
    setup.stop_the_move("renamed");

    let planned = setup
        .workspaces
        .plan_restore(
            &setup.archives,
            &dated(&earlier, ""),
            RestoreOptions::default(),
        )
        .unwrap();

    assert!(
        matches!(
            planned,
            RestorePlanned::Refused(crate::RestoreRefusal::Unfinished(_))
        ),
        "{planned:?}"
    );
}

#[test]
fn an_archive_of_a_reused_name_holds_the_locks_of_both_names_at_every_step() {
    let setup = fresh();
    let earlier = setup.reused();
    let plan = setup.archive_plan();
    let probe = setup.probe();
    let held_names = [name(), dated(&earlier, "")];
    let seen = std::rc::Rc::new(RefCell::new(Vec::new()));
    let log = std::rc::Rc::clone(&seen);
    set_hook(move |step| {
        let busy = held_names.iter().all(|held| probe.lock(held).is_err());
        log.borrow_mut().push((step.to_owned(), busy));
        Ok(())
    });

    let outcome = setup
        .lifecycle()
        .archive(plan, &VolumesAsked::default())
        .unwrap();

    assert!(matches!(outcome, Archived::Done(_)), "{outcome:?}");
    let seen = seen.borrow();
    for step in MOVE_STEPS {
        assert!(seen.iter().any(|(at, _)| at == step), "{step}: {seen:?}");
    }
    assert!(seen.iter().all(|(_, busy)| *busy), "{seen:?}");
}

#[test]
fn a_dated_name_that_anything_holds_is_passed_over_and_never_overwritten() {
    // An archive of its own, a directory of the workspace root and a
    // directory of the archives without a record each hold a name.
    let setup = fresh();
    let earlier = setup.reused();
    let mut other = earlier.renamed(&dated(&earlier, ""));
    other.id = crate::ArchiveId::mint().unwrap();
    let held = setup.archives.dir_of(&other.name);
    std::fs::create_dir_all(&held).unwrap();
    let record = serde_json::to_vec_pretty(&other).unwrap();
    write(held.join("archive.json"), &record);
    let directory = setup.base.join("mxv").join(dated(&earlier, "-2").as_str());
    std::fs::create_dir_all(directory).unwrap();
    std::fs::create_dir_all(setup.archives.dir_of(&dated(&earlier, "-3"))).unwrap();

    setup.archive_again();

    setup.assert_moved(&earlier, &dated(&earlier, "-4"));
    assert_eq!(std::fs::read(held.join("archive.json")).unwrap(), record);
}

#[test]
fn a_dated_name_that_is_taken_while_the_question_waits_changes_nothing() {
    let setup = fresh();
    let earlier = setup.reused();
    let plan = setup.archive_plan();
    let taken = setup.base.join("mxv").join(dated(&earlier, "").as_str());
    std::fs::create_dir_all(taken).unwrap();

    let outcome = setup.lifecycle().archive(plan, &VolumesAsked::default());

    assert!(matches!(outcome, Ok(Archived::Changed)), "{outcome:?}");
    assert_eq!(setup.archive_record(), Some(earlier));
    assert!(setup.record_exists());
}

#[test]
fn an_archive_that_ends_after_the_move_leaves_the_earlier_archive_whole() {
    let setup = fresh();
    let earlier = setup.reused();

    let outcome = setup
        .lifecycle()
        .with_in_use(in_use)
        .archive(setup.archive_plan(), &VolumesAsked::default())
        .unwrap();

    assert!(matches!(outcome, Archived::InUse(_)), "{outcome:?}");
    assert!(setup.record_exists());
    assert_eq!(setup.archive_record(), None);
    setup.assert_moved(&earlier, &dated(&earlier, ""));
    setup.archive_again();
    setup.assert_moved(&earlier, &dated(&earlier, ""));
}

#[test]
fn an_archive_without_the_lifecycle_never_writes_over_the_earlier_one() {
    let setup = fresh();
    let earlier = setup.reused();
    let plan = setup.archive_plan();

    let outcome = setup.workspaces.archive(&setup.archives, plan).unwrap();

    assert!(
        matches!(
            outcome,
            ArchiveOutcome::Refused(crate::ArchiveRefusal::NameTaken(_))
        ),
        "{outcome:?}"
    );
    assert_eq!(setup.archive_record(), Some(earlier));
    assert_eq!(notes(&setup, &name()), "earlier\n");
    assert!(setup.record_exists());
}

#[test]
fn neither_half_of_a_move_that_stopped_is_deleted() {
    for step in MOVE_STEPS {
        let setup = fresh();
        let earlier = setup.reused();
        let tar = setup.archives.ignored_tar(&earlier).unwrap();
        let to = dated(&earlier, "");
        setup.stop_the_move(step);
        for name in [&name(), &to] {
            let half = setup.archives.read(name).unwrap().unwrap();

            let refused = setup
                .lifecycle()
                .delete_archive(&half, &VolumesAsked::default());
            let without_a_lifecycle =
                setup
                    .workspaces
                    .remove_archive(&setup.archives, half.clone(), Mode::Change);

            assert!(
                !matches!(refused, Ok(ArchiveDeleted::Done(_))),
                "{step} {name}: {refused:?}"
            );
            assert!(without_a_lifecycle.is_err(), "{step} {name}");
            assert_eq!(setup.archives.read(name).unwrap(), Some(half));
            assert!(tar.is_file(), "{step} {name}");
            assert!(!setup.pins_of(&earlier).is_empty(), "{step} {name}");
        }
        let planned = setup.repair_plan();
        setup.lifecycle().repair(&name(), &planned).unwrap();
        setup.assert_moved(&earlier, &to);
        assert!(tar.is_file(), "{step}");
    }
}

#[test]
fn after_the_repair_the_removal_of_either_archive_leaves_the_other_one_whole() {
    for removes_the_earlier in [true, false] {
        let setup = fresh();
        let earlier = setup.reused();
        let to = dated(&earlier, "");
        setup.stop_the_move("renamed");
        let planned = setup.repair_plan();
        setup.lifecycle().repair(&name(), &planned).unwrap();
        let newer = setup.archive_again();
        let moved = setup.archives.read(&to).unwrap().unwrap();
        let (goes, stays) = if removes_the_earlier {
            (&moved, &newer)
        } else {
            (&newer, &moved)
        };

        let outcome = setup
            .lifecycle()
            .delete_archive(goes, &VolumesAsked::default())
            .unwrap();

        assert!(matches!(outcome, ArchiveDeleted::Done(_)), "{outcome:?}");
        let planned = setup
            .workspaces
            .plan_restore(&setup.archives, &stays.name, RestoreOptions::default())
            .unwrap();
        let RestorePlanned::Ready(plan) = planned else {
            panic!("{planned:?}");
        };
        let restored = setup.lifecycle().restore(&plan).unwrap();
        assert!(matches!(restored, Restoration::Done(_)), "{restored:?}");
        assert!(setup.pins_of(goes).is_empty());
    }
}
