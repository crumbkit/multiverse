use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use multiverse::{MergeTips, Workspace, WorkspaceKind};

use super::{Decision, MOST_AT_ONCE, Verdicts, decide, judged};
use crate::sweep::tests::live;
use crate::together::tests::Open;

fn merged() -> Decision {
    Decision::Merged(MergeTips::default())
}

/// Returns a decision that names `workspace`, or `Merged` for a name that
/// starts with `merged`.
fn own_verdict(workspace: &Workspace) -> Decision {
    if workspace.name.as_str().starts_with("merged") {
        merged()
    } else {
        Decision::Kept(format!("{} is open", workspace.name))
    }
}

#[test]
fn four_decisions_overlap_and_each_workspace_keeps_its_place_and_its_own_verdict() {
    let names = [
        "merged-a", "b", "c", "merged-d", "e", "merged-f", "g", "h", "i",
    ];
    let open = Open::default();

    let Verdicts { found, unchecked } = decide(
        names.map(live).to_vec(),
        None,
        || false,
        |workspace| {
            open.wait_for(MOST_AT_ONCE);
            own_verdict(workspace)
        },
    );

    assert_eq!(open.most(), MOST_AT_ONCE);
    assert_eq!(unchecked, 0);
    let expected: Vec<_> = names
        .map(live)
        .into_iter()
        .map(|workspace| {
            let verdict = own_verdict(&workspace);
            (workspace.name, verdict)
        })
        .collect();
    let found: Vec<_> = found
        .into_iter()
        .map(|(workspace, verdict)| (workspace.name, verdict))
        .collect();
    assert_eq!(found, expected);
}

#[test]
fn the_sweep_before_new_starts_no_decision_once_its_time_has_passed() {
    let names = ["one", "own", "two", "three", "four", "five", "six"];
    let begun = Open::default();
    let decided = Mutex::new(Vec::new());
    // The time passes while the first four decisions are open.
    let asked = AtomicUsize::new(0);
    let out_of_time = || asked.fetch_add(1, Ordering::SeqCst) >= MOST_AT_ONCE;

    let Verdicts { found, unchecked } = decide(
        names.map(live).to_vec(),
        Some("own"),
        out_of_time,
        |workspace| {
            decided.lock().unwrap().push(workspace.name.to_string());
            begun.wait_for(MOST_AT_ONCE);
            merged()
        },
    );

    let mut decided = decided.into_inner().unwrap();
    decided.sort();
    assert_eq!(decided, ["four", "one", "three", "two"]);
    assert_eq!(unchecked, 2);
    let kept = |reason: &str| Decision::Kept(reason.to_owned());
    let verdicts: Vec<Decision> = found.into_iter().map(|(_, verdict)| verdict).collect();
    assert_eq!(
        verdicts,
        [
            merged(),
            kept("`mxv new` names it"),
            merged(),
            merged(),
            merged(),
            kept("mxv ran out of time to check it"),
            kept("mxv ran out of time to check it"),
        ]
    );
}

#[test]
fn a_decision_that_panics_gives_no_verdict_of_any_workspace() {
    let result = catch_unwind(AssertUnwindSafe(|| {
        decide(
            ["merged-a", "b", "merged-c"].map(live).to_vec(),
            None,
            || false,
            |workspace| {
                assert_ne!(workspace.name.as_str(), "b", "this decision panics");
                own_verdict(workspace)
            },
        )
    }));
    assert!(result.is_err());
}

#[test]
fn workspaces_of_worktrees_are_judged_one_after_another_beside_the_clones() {
    let worktree = |name: &str| {
        let mut workspace = live(name);
        workspace.kind = WorkspaceKind::Worktree;
        workspace
    };
    let workspaces = vec![
        live("a"),
        worktree("b"),
        live("c"),
        worktree("d"),
        worktree("e"),
    ];
    let every = Open::default();
    let worktrees = Open::default();

    let found = judged(
        workspaces,
        |workspace| workspace,
        |workspace| {
            // The two clones and one worktree are open together.
            every.wait_for(3);
            if workspace.kind == WorkspaceKind::Worktree {
                worktrees.wait_for_company(Duration::from_millis(50));
            }
            workspace.name.to_string()
        },
    );

    assert_eq!(every.most(), 3);
    assert_eq!(worktrees.most(), 1);
    let answers: Vec<String> = found.into_iter().map(|(_, answer)| answer).collect();
    assert_eq!(answers, ["a", "b", "c", "d", "e"]);
}
