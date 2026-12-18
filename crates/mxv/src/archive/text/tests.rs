use multiverse::printable;

use super::super::{
    ArchiveResult, DisposableRow, IgnoredRow, KeptRow, LostPinRow, PinRow, PutBackRow,
    RestoreResult, RestoredCheckout,
};
use crate::rows::LifecycleState;

/// A name with a line separator, a format character, an escape sequence and
/// a line feed, as a repository can choose it.
const NAME: &str = "a\u{2028}b\u{200b}c\u{1b}[2Kd\ne";

/// Reports whether a line of `text` holds a character that [`printable`]
/// escapes.
fn raw(text: &str) -> bool {
    text.split('\n').any(|line| line != printable(line))
}

fn named() -> Vec<String> {
    vec![NAME.to_owned()]
}

#[test]
fn an_archive_prints_each_name_that_a_repository_chose_escaped_on_its_own_line() {
    let result = ArchiveResult {
        state: LifecycleState::Planned,
        name: "triage".to_owned(),
        path: "/w/triage".to_owned(),
        pins: vec![PinRow {
            folder: "app".to_owned(),
            branch: Some(NAME.to_owned()),
            commit: "abc".to_owned(),
            repository: NAME.to_owned(),
            reference: NAME.to_owned(),
        }],
        local_only: named(),
        kept: vec![KeptRow {
            folder: "app".to_owned(),
            branch: Some(NAME.to_owned()),
            uncommitted: true,
            changes: named(),
            untracked: named(),
            stashes: 1,
            branches: named(),
            tags: named(),
            worktree: named(),
            orphans: named(),
        }],
        ignored: vec![IgnoredRow {
            folder: "app".to_owned(),
            paths: named(),
            bytes: 1,
        }],
        lost: named(),
        stopped: named(),
        disposable: vec![DisposableRow {
            folder: "app".to_owned(),
            path: NAME.to_owned(),
            bytes: 1,
        }],
        late: named(),
        root_files: named(),
        volumes: named(),
        warnings: named(),
        restore: "mxv restore triage".to_owned(),
        cd: Some(NAME.to_owned()),
        planned: true,
    };

    let text = result.to_string();

    assert!(!raw(&text), "{text}");
    assert_eq!(text.lines().count(), 20, "{text}");
}

#[test]
fn a_restore_prints_each_name_that_a_repository_chose_escaped_on_its_own_line() {
    let result = RestoreResult {
        state: LifecycleState::Done,
        name: "triage".to_owned(),
        path: NAME.to_owned(),
        directory_deleted: Some(NAME.to_owned()),
        stale_pins: Vec::new(),
        stale: false,
        checkouts: vec![RestoredCheckout {
            folder: "app".to_owned(),
            path: NAME.to_owned(),
            branch: Some(NAME.to_owned()),
            commit: "abc".to_owned(),
        }],
        put_back: vec![PutBackRow {
            folder: "app".to_owned(),
            path: NAME.to_owned(),
            uncommitted: true,
            staged: 1,
            unstaged: 0,
            untracked: 0,
            stashes: 1,
            branches: named(),
            tags: named(),
            worktree: named(),
            kept: named(),
            submodules: named(),
            ignored: named(),
        }],
        lost: named(),
        lost_pins: vec![LostPinRow {
            folder: "app".to_owned(),
            what: NAME.to_owned(),
        }],
        ports: Vec::new(),
        missing_mirrors: Vec::new(),
        warnings: named(),
        planned: false,
    };

    let text = result.to_string();

    assert!(!raw(&text), "{text}");
    assert_eq!(text.lines().count(), 12, "{text}");
}
