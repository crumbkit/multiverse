//! What [`Workspaces::stopped_restore`] says that the undo of a killed
//! restore deletes, against what the undo deletes.

use super::*;
use crate::archive::Unrestored;
use crate::archive::{ArchivedRemoval, StoppedRestore};
use crate::lifecycle::{ArchiveDeleted, Lifecycle, Restoration, VolumesAsked};

const KINDS: [Kind; 2] = [Kind::Worktree, Kind::Clone];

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

    /// Returns the commit of the branch `triage` in the person's
    /// repository.
    fn tip(&self) -> Option<String> {
        Git.branch_tip(&self.setup.fixture.clone, "triage").unwrap()
    }
}

/// Archives a workspace with a local commit, and deletes the branch that
/// the archive of a worktree left, so a restore creates it.
fn without_its_branch(kind: Kind) -> Archived {
    let made = archived(kind);
    if kind == Kind::Worktree {
        git(&made.setup.fixture.clone, &["branch", "-D", "triage"]);
    }
    made
}

/// Commits work in the checkout, and returns the commit.
fn commit_later(made: &Archived) -> String {
    git(
        &made.setup.checkout(),
        &["commit", "--quiet", "--allow-empty", "-m", "Later"],
    );
    made.setup.head()
}

#[test]
fn the_removal_deletes_what_the_decision_names_after_a_kill_at_each_step() {
    for kind in KINDS {
        for step in KILL_STEPS {
            let what = format!("{kind:?} {step}");
            let made = without_its_branch(kind);
            made.kill_at(step);
            let directory = made.directory().exists();
            let branch = made.tip().filter(|_| kind == Kind::Worktree);

            let stopped = made.stopped();

            assert_eq!(
                stopped.directory,
                directory.then(|| made.directory()),
                "{what}"
            );
            let named: Vec<_> = stopped
                .branches
                .iter()
                .map(|named| (named.repository.clone(), named.branch.as_str()))
                .collect();
            let expected: Vec<_> = branch
                .iter()
                .map(|_| (made.setup.fixture.clone.clone(), "triage"))
                .collect();
            assert_eq!(named, expected, "{what}");
            assert_eq!(made.stopped(), stopped, "{what}: the decision wrote");
            assert_eq!(made.directory().exists(), directory, "{what}");
            let removed = made.deleted(stopped.clone());
            assert_eq!(removed.stopped, stopped, "{what}");
            assert!(!made.directory().exists(), "{what}");
            if kind == Kind::Worktree {
                assert_eq!(made.tip(), None, "{what}");
            }
            assert!(made.setup.record().is_none(), "{what}");
        }
    }
}

#[test]
fn a_restore_returns_the_directory_that_it_deleted_after_a_kill_at_each_step() {
    for kind in KINDS {
        for step in KILL_STEPS {
            let what = format!("{kind:?} {step}");
            let made = without_its_branch(kind);
            made.kill_at(step);
            let stopped = made.stopped();
            let plan = made.setup.restore_plan();
            assert_eq!(plan.stopped, stopped, "{what}");
            let outcome = made.lifecycle().restore(&plan).unwrap();
            let Restoration::Done(restored) = outcome else {
                panic!("{what}: {outcome:?}");
            };
            assert_eq!(restored.stopped, stopped, "{what}");
            assert!(made.setup.checkout().is_dir(), "{what}");
        }
    }
}

#[test]
fn an_archive_without_a_mark_names_and_deletes_nothing_of_a_stopped_restore() {
    for kind in KINDS {
        let made = without_its_branch(kind);
        fs::create_dir_all(made.directory()).unwrap();
        assert_eq!(made.stopped(), StoppedRestore::default(), "{kind:?}");
        let removed = made.deleted(StoppedRestore::default());
        assert_eq!(removed.stopped, StoppedRestore::default(), "{kind:?}");
        assert!(made.directory().is_dir(), "{kind:?}");
    }
}

#[test]
fn a_branch_that_the_killed_restore_found_is_neither_named_nor_deleted() {
    let made = archived(Kind::Worktree);
    let tip = made.tip();
    assert!(tip.is_some());
    made.kill_at("kept");
    let stopped = made.stopped();
    assert_eq!(stopped.directory, Some(made.directory()));
    assert_eq!(stopped.branches, []);
    assert_eq!(made.deleted(stopped.clone()).stopped, stopped);
    assert_eq!(made.tip(), tip);
}

#[test]
fn a_branch_that_moved_after_the_question_stays_and_the_removal_does_not_name_it() {
    let made = without_its_branch(Kind::Worktree);
    made.kill_at("kept");
    let named = made.stopped();
    assert_eq!(named.branches.len(), 1);
    let moved = commit_later(&made);
    assert_eq!(made.stopped().branches, []);
    let removed = made.deleted(named);
    assert_eq!(removed.stopped.directory, Some(made.directory()));
    assert_eq!(removed.stopped.branches, []);
    assert_eq!(made.tip(), Some(moved));
}

#[test]
fn the_decision_counts_the_commits_that_are_not_on_the_base_of_the_branch() {
    for (base, expected) in [(None, Some(1)), (Some("refs/remotes/origin/gone"), None)] {
        let setup = setup(Kind::Worktree);
        setup.create();
        setup.commit_locally();
        let archive = setup.archive();
        let made = Archived {
            setup,
            before: Vec::new(),
            archive,
            kept: String::new(),
        };
        git(&made.setup.fixture.clone, &["branch", "-D", "triage"]);
        made.kill_at("kept");
        let mut marked = made.marked();
        if let Some(base) = base {
            base.clone_into(&mut marked.checkouts[0].base);
        }
        let stopped = made.setup.workspaces.stopped_restore(&marked).unwrap();
        assert_eq!(stopped.branches[0].unmerged_commits, expected, "{base:?}");
    }
}

#[test]
fn a_restore_that_was_killed_after_the_question_keeps_the_archive_and_what_it_made() {
    for kind in KINDS {
        let made = without_its_branch(kind);
        let named = made.stopped();
        made.kill_at("root");
        let marked = made.marked();
        let tip = made.tip();
        let outcome = made.delete(named).unwrap();
        assert!(matches!(outcome, ArchiveDeleted::Changed), "{outcome:?}");
        assert_eq!(made.marked(), marked, "{kind:?}");
        assert!(made.setup.checkout().is_dir(), "{kind:?}");
        assert_eq!(made.tip(), tip, "{kind:?}");
    }
}

#[test]
fn a_branch_that_the_question_did_not_name_keeps_the_archive() {
    let made = without_its_branch(Kind::Worktree);
    made.kill_at("root");
    let marked = made.marked();
    let mut named = made.stopped();
    named.branches.clear();
    let outcome = made.delete(named).unwrap();
    assert!(matches!(outcome, ArchiveDeleted::Changed), "{outcome:?}");
    assert_eq!(made.marked(), marked);
    assert!(made.tip().is_some());
}

#[test]
fn a_changed_number_of_unmerged_commits_after_the_question_is_no_change() {
    let made = without_its_branch(Kind::Worktree);
    made.kill_at("root");
    let mut named = made.stopped();
    named.branches[0].unmerged_commits = Some(99);
    let removed = made.deleted(named.clone());
    assert_ne!(removed.stopped, named);
    assert_eq!(removed.stopped.branches.len(), 1);
    assert_eq!(made.tip(), None);
}

#[test]
fn a_repair_after_the_question_lets_the_removal_finish_and_name_nothing() {
    for kind in KINDS {
        let made = without_its_branch(kind);
        made.kill_at("root");
        let named = made.stopped();
        made.repair(Mode::Change);
        let removed = made.deleted(named);
        assert_eq!(removed.stopped, StoppedRestore::default(), "{kind:?}");
        assert!(made.setup.record().is_none(), "{kind:?}");
    }
}

#[test]
fn a_restore_changes_nothing_when_another_was_killed_after_the_question() {
    for kind in KINDS {
        let made = without_its_branch(kind);
        let plan = made.setup.restore_plan();
        made.kill_at("root");
        let marked = made.marked();
        let outcome = made.lifecycle().restore(&plan).unwrap();
        assert!(matches!(outcome, Restoration::Changed), "{outcome:?}");
        assert_eq!(made.marked(), marked, "{kind:?}");
        assert!(made.setup.checkout().is_dir(), "{kind:?}");
    }
}

#[test]
fn a_repair_after_the_question_lets_the_restore_finish_and_name_nothing() {
    for kind in KINDS {
        let made = without_its_branch(kind);
        made.kill_at("root");
        let plan = made.setup.restore_plan();
        made.repair(Mode::Change);
        let outcome = made.lifecycle().restore(&plan).unwrap();
        let Restoration::Done(restored) = outcome else {
            panic!("{kind:?}: {outcome:?}");
        };
        assert_eq!(restored.stopped, StoppedRestore::default(), "{kind:?}");
        assert!(made.setup.checkout().is_dir(), "{kind:?}");
    }
}

#[test]
fn nothing_is_named_or_undone_while_a_workspace_has_the_name() {
    for kind in KINDS {
        let made = without_its_branch(kind);
        made.kill_at("root");
        let marked = made.marked();
        let mut workspace = marked.workspace().finished();
        made.setup.workspaces.store.create(&mut workspace).unwrap();
        let tip = made.tip();
        assert_eq!(made.stopped(), StoppedRestore::default(), "{kind:?}");
        let removed = made.deleted(StoppedRestore::default());
        assert_eq!(removed.stopped, StoppedRestore::default(), "{kind:?}");
        assert!(made.setup.checkout().is_dir(), "{kind:?}");
        assert_eq!(made.tip(), tip, "{kind:?}");
    }
}

#[test]
fn an_empty_directory_is_named_and_deleted_when_the_mark_was_written_before_it() {
    for (kind, file) in [
        (Kind::Worktree, false),
        (Kind::Clone, false),
        (Kind::Worktree, true),
        (Kind::Clone, true),
    ] {
        let made = without_its_branch(kind);
        let mut marked = made.marked();
        marked.restoring = Some(RestoreMark::default());
        made.setup.archives.write(&mut marked).unwrap();
        assert_eq!(made.stopped().directory, None, "{kind:?}");
        fs::create_dir_all(made.directory()).unwrap();
        if file {
            write(made.directory().join("mine.txt"), "mine\n");
        }
        let stopped = made.stopped();
        assert_eq!(
            stopped.directory,
            (!file).then(|| made.directory()),
            "{kind:?}"
        );
        let removed = made.deleted(stopped.clone());
        assert_eq!(removed.stopped, stopped, "{kind:?}");
        assert_eq!(made.directory().exists(), file, "{kind:?}");
    }
}

#[test]
fn a_directory_that_appears_after_the_decision_under_the_lock_stays_with_the_mark() {
    for kind in KINDS {
        let made = without_its_branch(kind);
        made.kill_at("directory");
        fs::remove_dir(made.directory()).unwrap();
        let marked = made.marked();
        let stopped = made.stopped();
        assert_eq!(stopped, StoppedRestore::default(), "{kind:?}");
        let directory = made.directory();
        set_hook(move |at| {
            if at == "volumes" {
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
        assert!(made.directory().is_dir(), "{kind:?}");
        assert_eq!(made.marked(), marked, "{kind:?}");
        let again = made.stopped();
        assert_eq!(again.directory, Some(made.directory()), "{kind:?}");
        assert_eq!(made.deleted(again.clone()).stopped, again, "{kind:?}");
    }
}

#[test]
fn a_removal_killed_before_the_undo_names_the_same_again() {
    for kind in KINDS {
        let made = without_its_branch(kind);
        made.kill_at("root");
        let stopped = made.stopped();
        kill("volumes", || drop(made.delete(stopped.clone())));
        assert_eq!(made.stopped(), stopped, "{kind:?}");
        kill("unpinned", || drop(made.delete(stopped.clone())));
        assert_eq!(made.stopped(), StoppedRestore::default(), "{kind:?}");
        assert_eq!(made.marked().restoring, None, "{kind:?}");
        let removed = made.deleted(StoppedRestore::default());
        assert_eq!(removed.stopped, StoppedRestore::default(), "{kind:?}");
    }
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
fn a_link_at_the_path_refuses_the_decision_the_removal_and_the_repair_before_the_volumes_go() {
    for kind in KINDS {
        let what = format!("{kind:?}");
        let made = without_its_branch(kind);
        made.kill_at("root");
        let (marked, named, tip) = (made.marked(), made.stopped(), made.tip());
        let saved = move_away_and_link(&made.directory());
        let files = paths_below(&saved);

        refused_link(made.setup.workspaces.stopped_restore(&marked), &what);
        set_hook(|at| {
            assert_ne!(at, "volumes", "the removal passed the volumes");
            Ok(())
        });
        let removal = made.delete(named.clone());
        clear_hook();
        refused_link(removal, &what);
        for mode in [Mode::DryRun, Mode::Change] {
            let repair = made
                .setup
                .workspaces
                .repair(&made.setup.archives, &name(), mode);
            refused_link(repair, &what);
        }
        assert_eq!(paths_below(&saved), files, "{what}");
        assert_eq!(made.marked(), marked, "{what}");
        assert_eq!(made.tip(), tip, "{what}");

        // With the directory back at its path, the removal deletes it.
        fs::remove_file(made.directory()).unwrap();
        fs::rename(&saved, made.directory()).unwrap();
        assert_eq!(made.deleted(named.clone()).stopped, named, "{what}");
        assert!(!made.directory().exists(), "{what}");
    }
}

#[test]
fn a_link_put_at_the_path_after_the_decision_under_the_lock_stops_the_undo() {
    for kind in KINDS {
        let what = format!("{kind:?}");
        let made = without_its_branch(kind);
        made.kill_at("root");
        let (marked, named, tip) = (made.marked(), made.stopped(), made.tip());
        let files = paths_below(&made.directory()).len();
        let directory = made.directory();
        set_hook(move |at| {
            if at == "volumes" {
                move_away_and_link(&directory);
            }
            Ok(())
        });
        let removal = made.delete(named);
        clear_hook();
        refused_link(removal, &what);
        let saved = made.directory().with_file_name("saved");
        assert_eq!(paths_below(&saved).len(), files, "{what}");
        assert_eq!(made.marked(), marked, "{what}");
        assert_eq!(made.tip(), tip, "{what}");
    }
}

#[test]
fn a_link_stays_and_lets_the_removal_finish_when_the_restore_had_made_no_directory() {
    for kind in KINDS {
        let made = without_its_branch(kind);
        let mut marked = made.marked();
        marked.restoring = Some(RestoreMark::default());
        made.setup.archives.write(&mut marked).unwrap();
        let target = made.directory().with_file_name("theirs");
        fs::create_dir_all(&target).unwrap();
        std::os::unix::fs::symlink(&target, made.directory()).unwrap();
        let removed = made.deleted(made.stopped());
        assert_eq!(removed.stopped, StoppedRestore::default(), "{kind:?}");
        assert!(made.directory().is_symlink(), "{kind:?}");
        assert!(target.is_dir(), "{kind:?}");
    }
}

#[test]
fn a_restore_that_fails_after_the_undo_returns_the_directory_that_it_deleted() {
    for kind in KINDS {
        for killed in [true, false] {
            let what = format!("{kind:?}, killed before: {killed}");
            let made = without_its_branch(kind);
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
}

#[test]
fn an_undo_that_fails_after_it_deleted_the_directory_returns_it_and_keeps_the_mark() {
    let made = without_its_branch(Kind::Worktree);
    made.kill_at("root");
    let plan = made.setup.restore_plan();
    // git cannot delete a branch whose lock another git holds.
    let lock = made.setup.fixture.clone.join(".git/refs/heads/triage.lock");
    write(&lock, "");
    let outcome = made.lifecycle().restore(&plan);
    fs::remove_file(&lock).unwrap();
    let Ok(Restoration::Unrestored { stopped, .. }) = outcome else {
        panic!("{outcome:?}");
    };
    assert_eq!(stopped.directory, Some(made.directory()));
    assert_eq!(stopped.branches, []);
    assert!(!made.directory().exists());
    assert!(made.marked().restoring.is_some());
    assert!(made.tip().is_some());
}

#[test]
fn the_decision_reads_from_the_head_of_now_whether_commits_go_with_the_directory() {
    let clone = without_its_branch(Kind::Clone);
    clone.kill_at("root");
    assert!(clone.stopped().commits_in_directory);

    let made = without_its_branch(Kind::Worktree);
    assert!(!made.stopped().commits_in_directory);
    made.kill_at("root");
    assert!(!made.stopped().commits_in_directory);
    git(&made.setup.checkout(), &["checkout", "--quiet", "--detach"]);
    assert!(made.stopped().commits_in_directory);
    let commit = commit_later(&made);
    assert_ne!(made.tip(), Some(commit));
    assert!(made.stopped().commits_in_directory);
    let mut marked = made.marked();
    marked.checkouts[0].detached = true;
    made.setup.archives.write(&mut marked).unwrap();
    git(
        &made.setup.checkout(),
        &["checkout", "--quiet", "-b", "later"],
    );
    assert!(!made.stopped().commits_in_directory);
    fs::remove_dir_all(made.directory()).unwrap();
    assert!(!made.stopped().commits_in_directory);
}
