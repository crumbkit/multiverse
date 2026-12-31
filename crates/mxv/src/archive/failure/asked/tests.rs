use std::path::Path;

use multiverse::UnusableReason;

use super::{Given, by_hand, linked_clone};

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
        UnusableReason::GitReplaced,
        UnusableReason::GitUnreadable,
        UnusableReason::RemovalStopped,
        UnusableReason::NoCommit,
        UnusableReason::Locked(text.to_owned()),
        UnusableReason::Link(text.into()),
        UnusableReason::NotListed,
        UnusableReason::Submodule(text.to_owned()),
        UnusableReason::UnreadSubmodule(text.to_owned()),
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
    let there = std::env::temp_dir();
    let locked = UnusableReason::Locked(String::new());
    texts
        .map(|reason| by_hand(path, path, &reason))
        .chain([linked_clone(path), by_hand(&there, path, &locked)])
        .collect()
}

#[test]
fn every_repair_prints_a_path_with_a_line_feed_on_one_line() {
    for text in texts("/w/a\nb") {
        assert!(!text.contains('\n'), "{text}");
    }
}

#[test]
fn only_a_worktree_that_its_repository_lists_gets_a_git_command() {
    let dir = tempfile::tempdir().unwrap();
    let there = dir.path().join("my app");
    std::fs::create_dir(&there).unwrap();
    let (path, source) = (Path::new("/w/my app"), Path::new("/r/my app"));
    let commands: Vec<String> = reasons("a b")
        .iter()
        .filter_map(|reason| {
            let text = by_hand(path, source, reason);
            text.split('`').nth(1).map(str::to_owned)
        })
        .collect();
    // Nothing is at `/w/my app`, so the lock stays.
    assert_eq!(commands, ["git -C '/r/my app' worktree repair"]);
    let locked = by_hand(&there, source, &UnusableReason::Locked(String::new()));
    let unlock = format!("`git -C '/r/my app' worktree unlock '{}'`", there.display());
    assert!(locked.contains(&unlock), "{locked}");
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
