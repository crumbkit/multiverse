use multiverse::printable;

use crate::command::testing::{UNPRINTABLE, VALUES, check_read_back, leaves_out, words};
use crate::question::results_tests::check_text;

use super::super::removal_result::{
    BranchState, CheckoutRemovalRow, DirectoryFate, LifecycleState, RemovalResult,
};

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
            // A branch of a submodule can hold such a commit.
            assert!(
                text.contains(" 1 commit that only the checkout \""),
                "{text}"
            );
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

/// Returns the words of `git -C <repository>` with each of `after`.
fn git_lines(repository: &str, after: &[&[&str]]) -> Vec<Vec<String>> {
    let git = ["git", "-C", repository];
    after
        .iter()
        .map(|after| words(&[&git, *after].concat()))
        .collect()
}

#[test]
fn a_removal_names_a_deletion_of_a_branch_as_a_persons_with_the_flags_that_the_caller_gave() {
    for force in [false, true] {
        for volumes in [false, true] {
            for planned in [false, true] {
                let mut result = removal(BranchState::KeptUnmerged, planned);
                result.force = force;
                if !volumes {
                    result.volumes = Vec::new();
                }
                result.checkouts[0].branch = "own".to_owned();
                result.checkouts[0].repository = "/r/app".to_owned();
                let text = result.to_string();
                check_text(&text);
                let given = |given: bool, flag| if given { flag } else { "" };
                let command = if planned {
                    format!(
                        "mxv remove triage{} --delete-unmerged{}",
                        given(force, " --force"),
                        given(volumes, " --delete-volumes")
                    )
                } else {
                    "git -C /r/app branch -D own".to_owned()
                };
                assert!(
                    text.contains(&format!("let a person run `{command}`, because")),
                    "{text}"
                );
            }
        }
    }
    for fate in [
        BranchState::Deleted,
        BranchState::KeptMoved,
        BranchState::DeletedUnmerged,
        BranchState::Missing,
    ] {
        check_text(&removal(fate, false).to_string());
        check_text(&removal(fate, true).to_string());
    }
}

#[test]
fn a_branch_that_a_removal_keeps_is_one_word_of_each_git_command() {
    for value in VALUES.into_iter().chain(UNPRINTABLE) {
        let repository = format!("/r/{value}");
        for (fate, words_after) in [
            (BranchState::KeptMoved, &[&["log", value][..]][..]),
            (
                BranchState::KeptUnmerged,
                &[&["log", value], &["branch", "-D", value]],
            ),
        ] {
            let text = removal_of(value, fate).to_string();
            if UNPRINTABLE.contains(&value) {
                // The sentence also names the branch, as it did before the
                // command was quoted, so the check reads the repository.
                assert!(leaves_out(&text, "git", &repository), "{text}");
                continue;
            }
            check_read_back(&text, &git_lines(&repository, words_after));
        }
    }
}

#[test]
fn a_punctuated_branch_is_one_word_of_the_git_commands_of_a_removal() {
    for value in ["a;echo two", "a\\';echo two;#"] {
        let repository = format!("/r/{value}");
        for (fate, after) in [
            (BranchState::KeptMoved, &[&["log", value][..]][..]),
            (
                BranchState::KeptUnmerged,
                &[&["log", value], &["branch", "-D", value]],
            ),
        ] {
            check_read_back(
                &removal_of(value, fate).to_string(),
                &git_lines(&repository, after),
            );
        }
    }
}
