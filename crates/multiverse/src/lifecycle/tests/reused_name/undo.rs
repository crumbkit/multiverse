//! The undo of a stopped restore of an earlier archive that moved to its
//! dated name, beside the newer workspace, whose git worktree shares the
//! repository, the branch and the commit.

use std::panic::{AssertUnwindSafe, catch_unwind};

use super::*;
use crate::archive::StoppedRestore;

/// The three ways to undo a stopped restore.
#[derive(Clone, Copy, Debug)]
enum Undo {
    Repair,
    Restore,
    Removal,
}

const UNDOS: [Undo; 3] = [Undo::Repair, Undo::Restore, Undo::Removal];

/// The earlier archive, moved to its dated name, whose restore was killed
/// after it made the branch and the reference that keeps a commit, beside
/// the live newer workspace on the same branch at the same commit.
struct Stopped {
    setup: Setup,
    dated: WorkspaceName,
    checkout: PathBuf,
    /// The commit that only `refs/mxv/kept/` of the repository holds.
    kept: String,
}

/// Commits on a detached `HEAD` of `checkout` when `commit` is none, or
/// looks at `commit` there, goes back to the branch, and returns the commit,
/// which only the reflog holds.
fn detached(checkout: &Path, commit: Option<&str>) -> String {
    git(checkout, &["switch", "--quiet", "--detach"]);
    match commit {
        Some(commit) => git(checkout, &["switch", "--quiet", "--detach", commit]),
        None => git(
            checkout,
            &["commit", "--quiet", "--allow-empty", "-m", "Detached"],
        ),
    };
    let commit = git(checkout, &["rev-parse", "HEAD"]).trim().to_owned();
    git(checkout, &["switch", "--quiet", "triage"]);
    commit
}

/// Leaves a [`Stopped`]. With `relies`, the newer workspace was archived and
/// restored, and its restore counts on the kept reference that it found.
fn stopped(relies: bool) -> Stopped {
    let setup = fresh();
    let workspace = setup.create();
    let checkout = workspace.checkouts[0].path.clone();
    let kept = detached(&checkout, None);
    let archive = setup.archive();
    git(&setup.fixture.clone, &["branch", "-D", "triage"]);
    let plan = setup.restore_plan();
    set_hook(|at| {
        assert_ne!(at, "marker", "killed");
        Ok(())
    });
    let killed = catch_unwind(AssertUnwindSafe(|| {
        drop(setup.lifecycle().restore(&plan));
    }));
    HOOK.with(|hook| *hook.borrow_mut() = None);
    assert!(killed.is_err(), "the restore was not killed");
    // The person deletes the directory, and a newer workspace starts.
    std::fs::remove_dir_all(&workspace.path).unwrap();
    git(&setup.fixture.clone, &["worktree", "prune"]);
    git(&setup.fixture.clone, &["branch", "-D", "triage"]);
    setup.create();
    if relies {
        detached(&checkout, Some(&kept));
        setup.archive_again();
        setup.restore();
    } else {
        let outcome = setup
            .lifecycle()
            .with_in_use(in_use)
            .archive(setup.archive_plan(), &VolumesAsked::default())
            .unwrap();
        assert!(matches!(outcome, Archived::InUse(_)), "{outcome:?}");
    }
    let dated = dated(&archive, "");
    let moved = setup.archives.read(&dated).unwrap().unwrap();
    assert!(moved.restoring.is_some());
    let stopped = Stopped {
        setup,
        dated,
        checkout,
        kept,
    };
    assert!(stopped.keeps_the_commit());
    stopped
}

impl Stopped {
    /// Reports whether the repository's kept reference is there.
    fn keeps_the_commit(&self) -> bool {
        let reference = format!("refs/mxv/kept/{}", self.kept);
        !git(&self.setup.fixture.clone, &["for-each-ref", &reference]).is_empty()
    }

    /// Undoes the stopped restore, and returns what the undo said before.
    fn undo(&self, way: Undo) -> StoppedRestore {
        let setup = &self.setup;
        let archive = setup.archives.read(&self.dated).unwrap().unwrap();
        let decided = setup.workspaces.stopped_restore(&archive).unwrap();
        match way {
            Undo::Repair => {
                let planned = setup
                    .workspaces
                    .repair(&setup.archives, &self.dated, Mode::DryRun)
                    .unwrap();
                let done = setup.lifecycle().repair(&self.dated, &planned).unwrap();
                assert!(matches!(done, Repairing::Done(_)), "{done:?}");
            }
            Undo::Restore => {
                let planned = setup
                    .workspaces
                    .plan_restore(&setup.archives, &self.dated, RestoreOptions::default())
                    .unwrap();
                let RestorePlanned::Ready(plan) = planned else {
                    panic!("{planned:?}");
                };
                // git refuses a second worktree on the branch, after the undo.
                let restored = setup.lifecycle().restore(&plan);
                assert!(restored.is_err(), "{restored:?}");
            }
            Undo::Removal => {
                let asked = VolumesAsked::default().with_stopped(decided.clone());
                let done = setup.lifecycle().delete_archive(&archive, &asked).unwrap();
                assert!(matches!(done, ArchiveDeleted::Done(_)), "{done:?}");
            }
        }
        let left = setup.archives.read(&self.dated).unwrap();
        assert!(left.is_none_or(|archive| archive.restoring.is_none()));
        decided
    }
}

#[test]
fn no_undo_of_a_moved_archive_deletes_the_branch_of_the_newer_workspace() {
    for way in UNDOS {
        let stopped = stopped(false);
        let head = git(&stopped.checkout, &["rev-parse", "HEAD"]);

        let decided = stopped.undo(way);

        assert!(decided.branches.is_empty(), "{way:?}: {decided:?}");
        let tip = git(&stopped.setup.fixture.clone, &["rev-parse", "triage"]);
        assert_eq!(tip, head, "{way:?}");
        assert_eq!(git(&stopped.checkout, &["status", "--porcelain"]), "");
        stopped.setup.archive_again();
    }
}

#[test]
fn no_undo_of_a_moved_archive_deletes_a_kept_reference_that_the_newer_workspace_relies_on() {
    for way in UNDOS {
        let stopped = stopped(true);
        stopped.undo(way);
        assert!(stopped.keeps_the_commit(), "{way:?}");
    }
}

#[test]
fn no_undo_deletes_a_kept_reference_that_the_archive_of_a_restored_workspace_relies_on() {
    for way in [Undo::Repair, Undo::Removal] {
        let stopped = stopped(true);
        // The restored worktree's reflog does not name the commit, so the
        // second archive does not pin it.
        stopped.setup.archive_again();
        stopped.undo(way);
        assert!(stopped.keeps_the_commit(), "{way:?}");
    }
}

/// Leaves a [`Stopped`] whose newer workspace is gone, so nothing but what
/// the test adds counts on the kept reference.
fn alone() -> Stopped {
    let stopped = stopped(false);
    let setup = &stopped.setup;
    setup
        .lifecycle()
        .remove(setup.removal(), &RemoveAsked::default())
        .unwrap();
    stopped
}

#[test]
fn an_undo_keeps_a_kept_reference_while_a_record_cannot_be_read() {
    for (way, record) in [
        (Undo::Repair, "archives/billing/archive.json"),
        (Undo::Removal, "archives/billing/archive.json"),
        (Undo::Repair, "state/billing.json"),
        (Undo::Removal, "state/billing.json"),
    ] {
        let stopped = alone();
        let record = stopped.setup.base.join(record);
        std::fs::create_dir_all(record.parent().unwrap()).unwrap();
        write(&record, "{");
        stopped.undo(way);
        assert!(stopped.keeps_the_commit(), "{way:?} {}", record.display());
    }
}

/// Writes the archive `billing` as a copy of `archive` whose worktrees are of
/// `source`, with its pins there. It stands for the archive of a workspace
/// whose restore counted on a kept reference.
fn write_other_archive(archives: &Archives, archive: &Archive, source: &Path) {
    let id = "0123456789abcdef0123456789abcdef";
    let text = serde_json::to_string(archive).unwrap();
    let mut other: serde_json::Value =
        serde_json::from_str(&text.replace(archive.id.as_str(), id)).unwrap();
    other["name"] = "billing".into();
    other.as_object_mut().unwrap().remove("restoring");
    for checkout in other["checkouts"].as_array_mut().unwrap() {
        checkout["source"] = source.to_str().unwrap().into();
        let pin = checkout["pin"].as_str().unwrap();
        git(source, &["update-ref", pin, "HEAD"]);
    }
    let name = "billing".parse().unwrap();
    let dir = archives.dir_of(&name);
    std::fs::create_dir_all(&dir).unwrap();
    write(dir.join("archive.json"), other.to_string());
    let read = archives.read(&name).unwrap().unwrap();
    assert_eq!(read.checkouts[0].source, source);
}

#[test]
fn an_undo_keeps_a_kept_reference_for_an_archive_of_any_path_to_the_repository() {
    for (other, kept) in [("linked", true), ("gone", true), ("unrelated", false)] {
        let stopped = alone();
        let setup = &stopped.setup;
        let source = setup.base.join(other);
        let path = source.to_str().unwrap();
        match other {
            "linked" | "gone" => {
                git(
                    &setup.fixture.clone,
                    &["worktree", "add", "--quiet", "--detach", path],
                );
            }
            _ => {
                git(&setup.base, &["init", "--quiet", path]);
                git(
                    &source,
                    &["commit", "--quiet", "--allow-empty", "-m", "One"],
                );
            }
        }
        let archive = setup.archives.read(&stopped.dated).unwrap().unwrap();
        write_other_archive(&setup.archives, &archive, &source);
        if other == "gone" {
            std::fs::remove_dir_all(&source).unwrap();
        }
        stopped.undo(Undo::Repair);
        assert_eq!(stopped.keeps_the_commit(), kept, "{other}");
    }
}

#[test]
fn an_undo_that_cannot_list_the_archives_deletes_nothing_and_keeps_the_mark() {
    let stopped = alone();
    let setup = &stopped.setup;
    let mut archive = setup.archives.read(&stopped.dated).unwrap().unwrap();
    let decided = setup.workspaces.stopped_restore(&archive).unwrap();
    // A file stands where the directory of the archives would be.
    let file = setup.base.join("file");
    write(&file, "");
    let unlisted = Archives::new(file, setup.base.join("data/archives"));
    let undone = setup.workspaces.undo_stopped_restore(
        &unlisted,
        &mut archive,
        &decided,
        &mut StoppedRestore::default(),
    );
    assert!(
        matches!(undone, Err(Error::StateUnreadable { .. })),
        "{undone:?}"
    );
    assert!(archive.restoring.is_some());
    assert!(stopped.keeps_the_commit());
}

#[test]
fn a_restore_that_fails_keeps_a_kept_reference_that_another_archive_can_count_on() {
    for counted_on in [false, true] {
        let setup = fresh();
        let workspace = setup.create();
        let commit = detached(&workspace.checkouts[0].path, None);
        let archive = setup.archive();
        git(&setup.fixture.clone, &["branch", "-D", "triage"]);
        let plan = setup.restore_plan();
        let (archives, source) = (setup.archives.clone(), setup.fixture.clone.clone());
        set_hook(move |step| {
            if step != "marker" {
                return Ok(());
            }
            if counted_on {
                write_other_archive(&archives, &archive, &source);
            }
            Err(Error::Unwritable {
                path: PathBuf::from(step),
                source: io::Error::other("stopped by the test"),
            })
        });
        let failed = setup.lifecycle().restore(&plan);
        HOOK.with(|hook| *hook.borrow_mut() = None);
        assert!(failed.is_err(), "{failed:?}");
        assert!(setup.archive_record().unwrap().restoring.is_none());
        let reference = format!("refs/mxv/kept/{commit}");
        let left = git(&setup.fixture.clone, &["for-each-ref", &reference]);
        assert_eq!(!left.is_empty(), counted_on);
    }
}

#[test]
fn an_undo_keeps_a_branch_that_only_the_record_of_a_live_workspace_names() {
    let stopped = stopped(false);
    // A person looks at another commit, so no worktree is on the branch.
    git(&stopped.checkout, &["switch", "--quiet", "--detach"]);
    stopped.undo(Undo::Repair);
    git(&stopped.checkout, &["switch", "--quiet", "triage"]);
}

#[test]
fn an_undo_keeps_a_branch_that_a_worktree_outside_mxv_is_on() {
    let stopped = stopped(false);
    let setup = &stopped.setup;
    setup
        .lifecycle()
        .remove(setup.removal(), &RemoveAsked::default())
        .unwrap();
    let clone = &setup.fixture.clone;
    let start = setup.archives.read(&stopped.dated).unwrap().unwrap();
    git(
        clone,
        &["branch", "-f", "triage", &start.checkouts[0].commit],
    );
    let own = setup.base.join("own");
    git(
        clone,
        &[
            "worktree",
            "add",
            "--quiet",
            own.to_str().unwrap(),
            "triage",
        ],
    );
    stopped.undo(Undo::Repair);
    assert_eq!(git(&own, &["status", "--porcelain"]), "");
    git(&own, &["rev-parse", "HEAD"]);
}

#[test]
fn an_undo_still_deletes_the_branch_and_the_kept_reference_once_nothing_uses_them() {
    for way in [Undo::Repair, Undo::Removal] {
        let stopped = stopped(false);
        let setup = &stopped.setup;
        setup
            .lifecycle()
            .remove(setup.removal(), &RemoveAsked::default())
            .unwrap();
        let clone = &setup.fixture.clone;
        let start = setup.archives.read(&stopped.dated).unwrap().unwrap();
        git(
            clone,
            &["branch", "-f", "triage", &start.checkouts[0].commit],
        );

        let decided = stopped.undo(way);

        assert_eq!(decided.branches.len(), 1, "{way:?}: {decided:?}");
        assert_eq!(git(clone, &["branch", "--list", "triage"]), "", "{way:?}");
        assert!(!stopped.keeps_the_commit(), "{way:?}");
    }
}

#[test]
fn a_checkout_whose_directory_is_gone_does_not_hide_another_one_on_its_branch() {
    let setup = fresh();
    let workspace = setup.create();
    let own = &workspace.checkouts[0];
    let other = setup.base.join("other");
    let other_path = other.to_str().unwrap();
    git(
        &setup.fixture.clone,
        &[
            "worktree", "add", "--quiet", "--force", other_path, "triage",
        ],
    );
    std::fs::remove_dir_all(&own.path).unwrap();
    let in_use = |setup: &Setup| setup.workspaces.branch_in_use(&name(), own).unwrap();
    assert!(in_use(&setup));
    std::fs::remove_dir_all(&other).unwrap();
    assert!(!in_use(&setup));
}
