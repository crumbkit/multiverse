//! An archive of merged work goes ahead only while the workspace holds what
//! it held when the check whether its change merged began.

use super::*;

/// Runs the archive of the workspace of `setup` that `change` changes after
/// its tips were read, with `in_use` as the in-use check, and returns the
/// outcome.
fn archived(setup: &Setup, change: impl FnOnce(&std::path::Path), in_use: InUse) -> Archived {
    let workspace = setup.create();
    let tips = setup.workspaces.merge_tips(&workspace).unwrap();
    change(&workspace.checkouts[0].path);
    let plan = setup.archive_plan();
    let asked = VolumesAsked::default().while_merged(tips);
    let lifecycle = setup.lifecycle().with_in_use(in_use);
    let outcome = lifecycle.archive(plan, &asked).unwrap();
    if matches!(outcome, Archived::ChangedSinceMerged { .. }) {
        assert!(workspace.checkouts[0].path.is_dir());
        assert!(setup.record_exists());
        assert_eq!(setup.archive_record(), None);
    }
    outcome
}

fn change_of(outcome: &Archived) -> &str {
    let Archived::ChangedSinceMerged { change, .. } = outcome else {
        panic!("{outcome:?}");
    };
    change
}

/// Writes a file into the workspace, as an editor does while mxv checks for
/// other processes, and finds none.
fn writes_a_file(workspace: &Workspace) -> Result<Option<String>, Error> {
    write(workspace.checkouts[0].path.join("late.md"), "late");
    Ok(None)
}

#[test]
fn a_workspace_that_holds_what_it_held_is_archived() {
    let outcome = archived(&fresh(), |_| (), nobody);
    assert!(matches!(outcome, Archived::Done(_)), "{outcome:?}");
}

#[test]
fn a_commit_a_branch_a_file_and_a_stash_after_the_check_each_keep_the_workspace() {
    let moved = "has another commit or branch checked out";
    let commit = |checkout: &std::path::Path| {
        git(
            checkout,
            &["commit", "--quiet", "--allow-empty", "-m", "Late"],
        );
    };
    let outcome = archived(&fresh(), commit, nobody);
    assert!(change_of(&outcome).contains(moved), "{outcome:?}");

    let branch = |checkout: &std::path::Path| {
        git(checkout, &["checkout", "--quiet", "-b", "other"]);
    };
    let outcome = archived(&fresh(), branch, nobody);
    assert!(change_of(&outcome).contains(moved), "{outcome:?}");

    let file = |checkout: &std::path::Path| write(checkout.join("late.md"), "late");
    let outcome = archived(&fresh(), file, nobody);
    let change = change_of(&outcome);
    assert!(change.contains("has uncommitted changes"), "{change}");

    let stash = |checkout: &std::path::Path| {
        write(checkout.join("late.md"), "late");
        git(checkout, &["stash", "--quiet", "--include-untracked"]);
    };
    let outcome = archived(&fresh(), stash, nobody);
    let change = change_of(&outcome);
    assert!(change.contains("has stashes"), "{change}");
}

#[test]
fn a_file_written_after_the_plan_under_the_lock_keeps_the_workspace_too() {
    let outcome = archived(&fresh(), |_| (), writes_a_file);
    let change = change_of(&outcome);
    assert!(change.contains("has uncommitted changes"), "{change}");
}

#[test]
fn a_workspace_with_another_id_or_other_checkouts_has_changed() {
    let setup = fresh();
    let workspace = setup.create();
    let tips = setup.workspaces.merge_tips(&workspace).unwrap();
    let changed = |workspace: &Workspace| {
        setup
            .workspaces
            .changed_since(workspace, &tips)
            .unwrap()
            .is_some()
    };
    assert!(!changed(&workspace));

    let mut other = workspace.clone();
    other.id = Some(phase::WorkspaceId::mint().unwrap());
    assert!(changed(&other));

    let mut fewer = workspace;
    fewer.checkouts.clear();
    assert!(changed(&fewer));
}

#[test]
fn a_change_before_the_lock_leaves_an_earlier_archive_under_the_name() {
    let setup = fresh();
    let earlier = setup.reused();
    let workspace = setup.workspaces.store.read(&name()).unwrap().unwrap();
    let tips = setup.workspaces.merge_tips(&workspace).unwrap();
    write(workspace.checkouts[0].path.join("late.md"), "late");
    let plan = setup.archive_plan();
    assert!(plan.earlier.is_some());
    let asked = VolumesAsked::default().while_merged(tips);

    let outcome = setup.lifecycle().archive(plan, &asked).unwrap();

    assert!(change_of(&outcome).contains("uncommitted"), "{outcome:?}");
    assert_eq!(setup.archive_record().unwrap().id, earlier.id);
    assert_eq!(setup.archives.list().unwrap().archives.len(), 1);
}
