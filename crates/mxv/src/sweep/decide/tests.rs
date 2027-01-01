use std::panic::{AssertUnwindSafe, catch_unwind};

use multiverse::{MergeTips, Workspace};

use super::{Decision, MOST_AT_ONCE, decide};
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

    let found = decide(names.map(live).to_vec(), |workspace| {
        open.wait_for(MOST_AT_ONCE);
        own_verdict(workspace)
    });

    assert_eq!(open.most(), MOST_AT_ONCE);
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
fn a_decision_that_panics_gives_no_verdict_of_any_workspace() {
    let result = catch_unwind(AssertUnwindSafe(|| {
        decide(
            ["merged-a", "b", "merged-c"].map(live).to_vec(),
            |workspace| {
                assert_ne!(workspace.name.as_str(), "b", "this decision panics");
                own_verdict(workspace)
            },
        )
    }));
    assert!(result.is_err());
}
