use std::path::Path;

use multiverse::UnusableReason;

use super::{Given, by_hand};

/// Returns each reason, with `text` as the text that git or the file system
/// gave.
fn reasons(text: &str) -> Vec<UnusableReason> {
    vec![
        UnusableReason::AddUnfinished,
        UnusableReason::DirectoryGone,
        UnusableReason::RepositoryGone,
        UnusableReason::GitGone,
        UnusableReason::GitFileLost,
        UnusableReason::NotListedHead,
        UnusableReason::GitUnreadable,
        UnusableReason::RemovalStopped,
        UnusableReason::NoCommit,
        UnusableReason::Locked(text.to_owned()),
        UnusableReason::Link(text.into()),
        UnusableReason::NotListed,
        UnusableReason::Submodule(text.to_owned()),
        UnusableReason::Blocked(vec![text.to_owned()]),
        UnusableReason::ManifestLinked(text.into()),
        UnusableReason::Unexpected(text.to_owned()),
    ]
}

/// Returns the repair of each reason, for a checkout at `text`, whose
/// repository is there too.
pub(crate) fn texts(text: &str) -> Vec<String> {
    let path = Path::new(text);
    let texts = reasons(text).into_iter();
    texts.map(|reason| by_hand(path, path, &reason)).collect()
}

#[test]
fn every_repair_prints_a_path_with_a_line_feed_on_one_line() {
    for text in texts("/w/a\nb") {
        assert!(!text.contains('\n'), "{text}");
    }
}

#[test]
fn only_a_worktree_that_its_repository_lists_gets_a_git_command() {
    let (path, source) = (Path::new("/w/my app"), Path::new("/r/my app"));
    let commands: Vec<String> = reasons("a b")
        .iter()
        .filter_map(|reason| {
            let text = by_hand(path, source, reason);
            text.split('`').nth(1).map(str::to_owned)
        })
        .collect();
    assert_eq!(
        commands,
        [
            "git -C '/r/my app' worktree repair",
            "git -C '/r/my app' worktree unlock '/w/my app'",
        ]
    );
}

#[test]
fn a_call_holds_only_the_flags_that_the_caller_gave() {
    let words = |given: Given| format!("{:?}", given.call(&["restore", "triage"]));
    let none = words(Given::default());
    assert!(!none.contains("--"), "{none}");
    let all = words(Given {
        force: true,
        from_origin: true,
        delete_volumes: true,
        yes: true,
        dry_run: true,
    });
    assert!(
        all.contains(r#""--force", "--from-origin", "--delete-volumes", "--yes", "--dry-run""#),
        "{all}"
    );
}
