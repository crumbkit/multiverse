use multiverse::printable;

use super::super::options::WithYes;
use super::super::restore_result::{LostPinRow, PutBackRow, RestoreResult, RestoredCheckout};
use super::super::result::{ArchiveResult, DisposableRow, IgnoredRow, KeptRow, PinRow};
use crate::command::testing::{UNPRINTABLE, VALUES, check_read_back, leaves_out, words};
use crate::question::results_tests::check_text;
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
        would_ask: Some(true),
        earlier_archive: Some("triage-2026-12-23".to_owned()),
        with_yes: Some(WithYes {
            deletes: vec![DisposableRow {
                folder: "app".to_owned(),
                path: NAME.to_owned(),
                bytes: 1,
            }],
            keeps: named(),
            refuses: None,
        }),
        planned: true,
        marked: false,
    };

    let text = result.to_string();

    assert!(!raw(&text), "{text}");
    assert_eq!(text.lines().count(), 23, "{text}");
}

#[test]
fn an_archive_names_the_restore_as_a_persons_only_where_it_first_deletes_something() {
    for state in [
        LifecycleState::Unchanged,
        LifecycleState::Planned,
        LifecycleState::Done,
    ] {
        for marked in [false, true] {
            let result = ArchiveResult {
                state,
                name: "own".to_owned(),
                path: "/w/own".to_owned(),
                pins: Vec::new(),
                local_only: Vec::new(),
                kept: Vec::new(),
                ignored: Vec::new(),
                lost: Vec::new(),
                stopped: Vec::new(),
                disposable: Vec::new(),
                late: Vec::new(),
                root_files: Vec::new(),
                volumes: Vec::new(),
                warnings: Vec::new(),
                restore: "mxv restore own".to_owned(),
                cd: None,
                with_yes: None,
                would_ask: None,
                earlier_archive: None,
                planned: state == LifecycleState::Planned,
                marked,
            };
            let text = result.to_string();
            check_text(&text);
            let person = marked && state == LifecycleState::Unchanged;
            assert_eq!(
                text.contains("let a person run `mxv restore own`"),
                person,
                "{text}"
            );
        }
    }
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

#[test]
fn a_submodule_that_a_restore_leaves_uninitialised_names_its_checkout_as_one_word() {
    for value in VALUES.into_iter().chain(UNPRINTABLE) {
        let path = format!("/w/{value}");
        let row = PutBackRow {
            folder: "app".to_owned(),
            path: path.clone(),
            uncommitted: false,
            staged: 0,
            unstaged: 0,
            untracked: 0,
            stashes: 0,
            branches: Vec::new(),
            tags: Vec::new(),
            worktree: Vec::new(),
            kept: Vec::new(),
            submodules: vec!["vendor".to_owned()],
            ignored: Vec::new(),
        };
        let text = super::super::text::Submodules(&row).to_string();
        if UNPRINTABLE.contains(&value) {
            assert!(leaves_out(&text, "git", value), "{text}");
            continue;
        }
        check_read_back(
            &text,
            &[words(&[
                "git",
                "-C",
                &path,
                "submodule",
                "update",
                "--init",
            ])],
        );
    }
}

#[test]
fn a_punctuated_checkout_path_is_one_word_of_the_submodule_command_of_a_restore() {
    for value in ["a;echo two", "a\\';echo two;#"] {
        let path = format!("/w/{value}");
        let row = PutBackRow {
            folder: "app".to_owned(),
            path: path.clone(),
            uncommitted: false,
            staged: 0,
            unstaged: 0,
            untracked: 0,
            stashes: 0,
            branches: Vec::new(),
            tags: Vec::new(),
            worktree: Vec::new(),
            kept: Vec::new(),
            submodules: vec!["vendor".to_owned()],
            ignored: Vec::new(),
        };
        check_read_back(
            &super::super::text::Submodules(&row).to_string(),
            &[words(&[
                "git",
                "-C",
                &path,
                "submodule",
                "update",
                "--init",
            ])],
        );
    }
}
