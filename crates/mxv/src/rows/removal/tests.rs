use multiverse::printable;

use super::super::{BranchState, CheckoutRemovalRow, DirectoryFate, LifecycleState, RemovalResult};

/// A name with a line separator, a format character, an escape sequence and
/// a line feed, as a repository can choose it.
const NAME: &str = "a\u{2028}b\u{200b}c\u{1b}[2Kd\ne";

/// Reports whether a line of `text` holds a character that [`printable`]
/// escapes.
fn raw(text: &str) -> bool {
    text.split('\n').any(|line| line != printable(line))
}

/// Returns a removal of the workspace `triage` whose checkout ended with
/// `fate`, with `NAME` in every text that a repository chooses.
fn removal(fate: BranchState, planned: bool) -> RemovalResult {
    let named = || vec![NAME.to_owned()];
    RemovalResult {
        state: LifecycleState::Done,
        name: "triage".to_owned(),
        path: NAME.to_owned(),
        directory: DirectoryFate::Kept,
        branches_deleted: Vec::new(),
        checkouts: vec![CheckoutRemovalRow {
            name: "app".to_owned(),
            path: NAME.to_owned(),
            checkout: DirectoryFate::Removed,
            branch: NAME.to_owned(),
            repository: NAME.to_owned(),
            branch_fate: fate,
            unmerged_commits: Some(1),
            stray_commits: 1,
            stashes: 1,
        }],
        force: true,
        delete_unmerged: false,
        disposable: named(),
        discarded: named(),
        containers: named(),
        volumes: named(),
        services: Some(NAME.to_owned()),
        manifest_paths: named(),
        warnings: named(),
        manifest_deleted: Some(NAME.to_owned()),
        pins: named(),
        of_archive: false,
        planned,
    }
}

#[test]
fn a_removal_prints_each_name_that_a_repository_chose_escaped_on_its_own_line() {
    for fate in [
        BranchState::Deleted,
        BranchState::KeptUnmerged,
        BranchState::DeletedUnmerged,
        BranchState::KeptMoved,
        BranchState::Missing,
    ] {
        for planned in [false, true] {
            let text = removal(fate, planned).to_string();

            assert!(!raw(&text), "{text}");
            assert_eq!(text.lines().count(), 13, "{text}");
        }
    }
}

#[test]
fn a_removal_keeps_each_name_raw_in_json() {
    let json = serde_json::to_value(removal(BranchState::KeptMoved, false)).unwrap();

    assert_eq!(json["disposable"][0], NAME);
    assert_eq!(json["checkouts"][0]["branch"], NAME);
}
