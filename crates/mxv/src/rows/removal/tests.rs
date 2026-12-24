use multiverse::printable;

use crate::command::testing::{UNPRINTABLE, VALUES, check_read_back, leaves_out, words};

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
        secrets: 1,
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
            assert_eq!(
                text.lines().count(),
                if planned { 15 } else { 14 },
                "{text}"
            );
            assert!(text.contains("login Keychain"), "{text}");
            assert_eq!(text.contains("skip-worktree"), planned, "{text}");
        }
    }
}

#[test]
fn a_finished_removal_names_the_keychain_only_when_it_deleted_a_secret_from_it() {
    for of_archive in [false, true] {
        let text = |secrets, planned| {
            let result = RemovalResult {
                secrets,
                of_archive,
                ..removal(BranchState::Deleted, planned)
            };
            result.to_string()
        };

        assert!(!text(0, false).contains("Keychain"), "{}", text(0, false));
        assert!(text(2, false).contains("mxv deleted the secrets that it saved"));
        assert!(text(0, true).contains("mxv would delete any secrets that it saved"));
    }
}

#[test]
fn a_removal_keeps_each_name_raw_in_json() {
    let json = serde_json::to_value(removal(BranchState::KeptMoved, false)).unwrap();

    assert_eq!(json["disposable"][0], NAME);
    assert_eq!(json["checkouts"][0]["branch"], NAME);
}

/// Returns a removal of the checkout at the repository `/r/<value>` whose
/// branch `value` ended with `fate`.
fn removal_of(value: &str, fate: BranchState) -> RemovalResult {
    let mut removal = removal(fate, false);
    removal.checkouts[0].repository = format!("/r/{value}");
    removal.checkouts[0].branch = value.to_owned();
    removal
}

#[test]
fn a_branch_that_a_removal_keeps_is_one_word_of_each_git_command() {
    for value in VALUES.into_iter().chain(UNPRINTABLE) {
        let repository = format!("/r/{value}");
        for (fate, words_after) in [
            (BranchState::KeptMoved, ["log", value].as_slice()),
            (BranchState::KeptUnmerged, &["branch", "-D", value]),
        ] {
            let text = removal_of(value, fate).to_string();
            if UNPRINTABLE.contains(&value) {
                // The sentence also names the branch, as it did before the
                // command was quoted, so the check reads the repository.
                assert!(leaves_out(&text, "git", &repository), "{text}");
                continue;
            }
            let mut expected = words(&["git", "-C", &repository]);
            expected.extend(words(words_after));
            check_read_back(&text, &[expected]);
        }
    }
}

#[test]
fn a_punctuated_branch_is_one_word_of_the_git_commands_of_a_removal() {
    for value in ["a;echo two", "a\\';echo two;#"] {
        let repository = format!("/r/{value}");
        for (fate, after) in [
            (BranchState::KeptMoved, ["log", value].as_slice()),
            (BranchState::KeptUnmerged, &["branch", "-D", value]),
        ] {
            let mut expected = words(&["git", "-C", &repository]);
            expected.extend(words(after));
            check_read_back(&removal_of(value, fate).to_string(), &[expected]);
        }
    }
}
