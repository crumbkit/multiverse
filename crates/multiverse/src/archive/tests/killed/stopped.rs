//! What [`Workspaces::stopped_restore`] says that the undo of a killed
//! restore deletes, against what the undo deletes.

use super::*;
use crate::archive::Unrestored;
use crate::archive::{ArchivedRemoval, StoppedRestore};
use crate::lifecycle::{ArchiveDeleted, Lifecycle, Restoration, VolumesAsked};

impl Archived {
    fn lifecycle(&self) -> Lifecycle<'_, Git> {
        Lifecycle::new(
            &self.setup.workspaces,
            &self.setup.archives,
            &self.setup.runs,
        )
    }

    fn stopped(&self) -> StoppedRestore {
        self.setup
            .workspaces
            .stopped_restore(&self.marked())
            .unwrap()
    }

    /// Deletes the archive after a question that named `stopped`.
    fn delete(&self, stopped: StoppedRestore) -> Result<ArchiveDeleted, Error> {
        self.lifecycle().delete_archive(
            &self.marked(),
            &VolumesAsked::default().with_stopped(stopped),
        )
    }

    /// Deletes the archive after a question that named `stopped`, and
    /// returns what went.
    fn deleted(&self, stopped: StoppedRestore) -> ArchivedRemoval {
        let outcome = self.delete(stopped).unwrap();
        let ArchiveDeleted::Done(removed) = outcome else {
            panic!("{outcome:?}");
        };
        *removed
    }

    fn directory(&self) -> PathBuf {
        self.setup.root.join("triage")
    }
}

#[test]
fn the_removal_deletes_what_the_decision_names_after_a_kill_at_each_step() {
    for step in KILL_STEPS {
        let made = archived();
        made.kill_at(step);
        let directory = made.directory().exists();

        let stopped = made.stopped();

        assert_eq!(
            stopped.directory,
            directory.then(|| made.directory()),
            "{step}"
        );
        assert!(stopped.branches.is_empty(), "{step}");
        assert_eq!(made.stopped(), stopped, "{step}: the decision wrote");
        assert_eq!(made.directory().exists(), directory, "{step}");
        let removed = made.deleted(stopped.clone());
        assert_eq!(removed.stopped, stopped, "{step}");
        assert!(!made.directory().exists(), "{step}");
        assert!(made.setup.record().is_none(), "{step}");
    }
}

#[test]
fn a_restore_returns_the_directory_that_it_deleted_after_a_kill_at_each_step() {
    for step in KILL_STEPS {
        let made = archived();
        made.kill_at(step);
        let stopped = made.stopped();
        let plan = made.setup.restore_plan();
        assert_eq!(plan.stopped, stopped, "{step}");
        let outcome = made.lifecycle().restore(&plan).unwrap();
        let Restoration::Done(restored) = outcome else {
            panic!("{step}: {outcome:?}");
        };
        assert_eq!(restored.stopped, stopped, "{step}");
        assert!(made.setup.checkout().is_dir(), "{step}");
    }
}

#[test]
fn an_archive_without_a_mark_names_and_deletes_nothing_of_a_stopped_restore() {
    let made = archived();
    fs::create_dir_all(made.directory()).unwrap();
    assert_eq!(made.stopped(), StoppedRestore::default());
    let removed = made.deleted(StoppedRestore::default());
    assert_eq!(removed.stopped, StoppedRestore::default());
    assert!(made.directory().is_dir());
}

#[test]
fn a_restore_that_was_killed_after_the_question_keeps_the_archive_and_what_it_made() {
    let made = archived();
    let named = made.stopped();
    made.kill_at("root");
    let marked = made.marked();
    let outcome = made.delete(named).unwrap();
    assert!(matches!(outcome, ArchiveDeleted::Changed), "{outcome:?}");
    assert_eq!(made.marked(), marked);
    assert!(made.setup.checkout().is_dir());
}

#[test]
fn a_repair_after_the_question_lets_the_removal_finish_and_name_nothing() {
    let made = archived();
    made.kill_at("root");
    let named = made.stopped();
    made.repair(Mode::Change);
    let removed = made.deleted(named);
    assert_eq!(removed.stopped, StoppedRestore::default());
    assert!(made.setup.record().is_none());
}

#[test]
fn a_restore_changes_nothing_when_another_was_killed_after_the_question() {
    let made = archived();
    let plan = made.setup.restore_plan();
    made.kill_at("root");
    let marked = made.marked();
    let outcome = made.lifecycle().restore(&plan).unwrap();
    assert!(matches!(outcome, Restoration::Changed), "{outcome:?}");
    assert_eq!(made.marked(), marked);
    assert!(made.setup.checkout().is_dir());
}

#[test]
fn a_repair_after_the_question_lets_the_restore_finish_and_name_nothing() {
    let made = archived();
    made.kill_at("root");
    let plan = made.setup.restore_plan();
    made.repair(Mode::Change);
    let outcome = made.lifecycle().restore(&plan).unwrap();
    let Restoration::Done(restored) = outcome else {
        panic!("{outcome:?}");
    };
    assert_eq!(restored.stopped, StoppedRestore::default());
    assert!(made.setup.checkout().is_dir());
}

#[test]
fn nothing_is_named_or_undone_while_a_workspace_has_the_name() {
    let made = archived();
    made.kill_at("root");
    let marked = made.marked();
    let mut workspace = marked.workspace().finished();
    made.setup.workspaces.store.create(&mut workspace).unwrap();
    assert_eq!(made.stopped(), StoppedRestore::default());
    let removed = made.deleted(StoppedRestore::default());
    assert_eq!(removed.stopped, StoppedRestore::default());
    assert!(made.setup.checkout().is_dir());
}

#[test]
fn an_empty_directory_is_named_and_deleted_when_the_mark_was_written_before_it() {
    for file in [false, true] {
        let made = archived();
        let mut marked = made.marked();
        marked.restoring = Some(RestoreMark::default());
        made.setup.archives.write(&marked).unwrap();
        assert_eq!(made.stopped().directory, None);
        fs::create_dir_all(made.directory()).unwrap();
        if file {
            write(made.directory().join("mine.txt"), "mine\n");
        }
        let stopped = made.stopped();
        assert_eq!(stopped.directory, (!file).then(|| made.directory()));
        let removed = made.deleted(stopped.clone());
        assert_eq!(removed.stopped, stopped);
        assert_eq!(made.directory().exists(), file);
    }
}

#[test]
fn a_directory_that_appears_after_the_decision_under_the_lock_stays_with_the_mark() {
    let made = archived();
    made.kill_at("directory");
    fs::remove_dir(made.directory()).unwrap();
    let marked = made.marked();
    let stopped = made.stopped();
    assert_eq!(stopped, StoppedRestore::default());
    let directory = made.directory();
    set_hook(move |at| {
        if at == "services" {
            fs::create_dir_all(&directory).unwrap();
        }
        Ok(())
    });
    let outcome = made.delete(stopped);
    clear_hook();
    assert!(
        matches!(outcome, Err(Error::Unwritable { .. })),
        "{outcome:?}"
    );
    assert!(made.directory().is_dir());
    assert_eq!(made.marked(), marked);
    let again = made.stopped();
    assert_eq!(again.directory, Some(made.directory()));
    assert_eq!(made.deleted(again.clone()).stopped, again);
}

#[test]
fn a_removal_killed_before_the_undo_names_the_same_again() {
    let made = archived();
    made.kill_at("root");
    let stopped = made.stopped();
    kill("services", || drop(made.delete(stopped.clone())));
    assert_eq!(made.stopped(), stopped);
    kill("unpinned", || drop(made.delete(stopped.clone())));
    assert_eq!(made.stopped(), StoppedRestore::default());
    assert_eq!(made.marked().restoring, None);
    let removed = made.deleted(StoppedRestore::default());
    assert_eq!(removed.stopped, StoppedRestore::default());
}

/// Moves the directory of the killed restore away, as a person who saves its
/// files would, leaves a symbolic link to it at the old path, and returns
/// where the files are.
fn move_away_and_link(directory: &Path) -> PathBuf {
    let saved = directory.with_file_name("saved");
    fs::rename(directory, &saved).unwrap();
    std::os::unix::fs::symlink(&saved, directory).unwrap();
    saved
}

/// Returns every path below `dir`, sorted.
fn paths_below(dir: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(path) = stack.pop() {
        if path.is_dir() && !path.is_symlink() {
            stack.extend(
                fs::read_dir(&path)
                    .unwrap()
                    .map(|entry| entry.unwrap().path()),
            );
        }
        found.push(path);
    }
    found.sort();
    found
}

fn refused_link<T: std::fmt::Debug>(result: Result<T, Error>, what: &str) {
    assert!(
        matches!(
            result,
            Err(Error::StoppedRestoreHoldsOtherFiles {
                found: OtherFiles::Link,
                ..
            })
        ),
        "{what}: {result:?}"
    );
}

#[test]
fn a_link_at_the_path_refuses_the_decision_the_removal_and_the_repair_before_the_services_go() {
    let made = archived();
    made.kill_at("root");
    let (marked, named) = (made.marked(), made.stopped());
    let saved = move_away_and_link(&made.directory());
    let files = paths_below(&saved);

    refused_link(made.setup.workspaces.stopped_restore(&marked), "stopped");
    set_hook(|at| {
        assert_ne!(at, "services", "the removal passed the service data");
        Ok(())
    });
    let removal = made.delete(named.clone());
    clear_hook();
    refused_link(removal, "delete");
    for mode in [Mode::DryRun, Mode::Change] {
        let repair = made
            .setup
            .workspaces
            .repair(&made.setup.archives, &name(), mode);
        refused_link(repair, "repair");
    }
    assert_eq!(paths_below(&saved), files);
    assert_eq!(made.marked(), marked);

    // With the directory back at its path, the removal deletes it.
    fs::remove_file(made.directory()).unwrap();
    fs::rename(&saved, made.directory()).unwrap();
    assert_eq!(made.deleted(named.clone()).stopped, named);
    assert!(!made.directory().exists());
}

#[test]
fn a_link_put_at_the_path_after_the_decision_under_the_lock_stops_the_undo() {
    let made = archived();
    made.kill_at("root");
    let (marked, named) = (made.marked(), made.stopped());
    let files = paths_below(&made.directory()).len();
    let directory = made.directory();
    set_hook(move |at| {
        if at == "services" {
            move_away_and_link(&directory);
        }
        Ok(())
    });
    let removal = made.delete(named);
    clear_hook();
    refused_link(removal, "delete");
    let saved = made.directory().with_file_name("saved");
    assert_eq!(paths_below(&saved).len(), files);
    assert_eq!(made.marked(), marked);
}

#[test]
fn a_link_stays_and_lets_the_removal_finish_when_the_restore_had_made_no_directory() {
    let made = archived();
    let mut marked = made.marked();
    marked.restoring = Some(RestoreMark::default());
    made.setup.archives.write(&marked).unwrap();
    let target = made.directory().with_file_name("theirs");
    fs::create_dir_all(&target).unwrap();
    std::os::unix::fs::symlink(&target, made.directory()).unwrap();
    let removed = made.deleted(made.stopped());
    assert_eq!(removed.stopped, StoppedRestore::default());
    assert!(made.directory().is_symlink());
    assert!(target.is_dir());
}

#[test]
fn a_restore_that_fails_after_the_undo_returns_the_directory_that_it_deleted() {
    for killed in [true, false] {
        let what = format!("killed before: {killed}");
        let made = archived();
        if killed {
            made.kill_at("root");
        }
        let plan = made.setup.restore_plan();
        set_hook(|at| match at {
            "kept" => Err(Error::Unwritable {
                path: PathBuf::from("/full"),
                source: std::io::Error::other("the disk is full"),
            }),
            _ => Ok(()),
        });
        let outcome = made.lifecycle().restore(&plan);
        clear_hook();
        match outcome {
            Ok(Restoration::Unrestored { stopped, why }) if killed => {
                assert_eq!(stopped, plan.stopped, "{what}");
                assert_eq!(stopped.directory, Some(made.directory()), "{what}");
                assert!(
                    matches!(*why, Unrestored::Failed(Error::Unwritable { .. })),
                    "{what}: {why:?}"
                );
            }
            Err(Error::Unwritable { .. }) if !killed => {}
            other => panic!("{what}: {other:?}"),
        }
        assert!(!made.directory().exists(), "{what}");
        assert_eq!(made.marked().restoring, None, "{what}");
    }
}

#[test]
fn the_decision_reads_from_the_head_of_now_whether_commits_go_with_the_directory() {
    let clone = archived();
    clone.kill_at("root");
    assert!(clone.stopped().commits_in_directory);
    fs::remove_dir_all(clone.directory()).unwrap();
    assert!(!clone.stopped().commits_in_directory);
}
