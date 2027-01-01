use std::path::Path;

use multiverse::UnusableReason;

use super::{Given, by_hand, linked_clone};

/// Returns each reason, with `text` as the text that git or the file system
/// gave.
fn reasons(text: &str) -> Vec<UnusableReason> {
    vec![
        UnusableReason::AddUnfinished,
        UnusableReason::DirectoryGone,
        UnusableReason::GitGone,
        UnusableReason::GitUnreadable,
        UnusableReason::NoCommit,
        UnusableReason::Link(text.into()),
        UnusableReason::NotListed,
        UnusableReason::Blocked(vec![text.to_owned()]),
        UnusableReason::ManifestLinked(text.into()),
        UnusableReason::Unexpected(text.to_owned()),
    ]
}

/// Returns the repair of each reason, for a checkout at `text`.
pub(crate) fn texts(text: &str) -> Vec<String> {
    let path = Path::new(text);
    reasons(text)
        .into_iter()
        .map(|reason| by_hand(path, &reason))
        .chain([linked_clone(path)])
        .collect()
}

#[test]
fn every_repair_prints_a_path_with_a_line_feed_on_one_line() {
    for text in texts("/w/a\nb") {
        assert!(!text.contains('\n'), "{text}");
    }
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
