use std::path::Path;

use multiverse::{Checkout, UnusableReason};

use super::{Given, at_no_checkout, by_hand};

/// Returns the checkout at `path` on the branch `branch` of the repository
/// `source`, a clone with a mirror or a worktree.
fn checkout(path: &str, source: &str, branch: &str, mirror: Option<&str>) -> Checkout {
    let mut record = serde_json::json!({
        "name": "app",
        "backend": "git",
        "source": source,
        "path": path,
        "branch": branch,
        "base": "refs/remotes/origin/main",
        "commit": "0123abc",
    });
    if let Some(mirror) = mirror {
        record["mirror"] = mirror.into();
    }
    serde_json::from_value(record).unwrap()
}

/// Returns each reason, with `text` as the text that git or the file system
/// gave.
fn reasons(text: &str) -> Vec<UnusableReason> {
    vec![
        UnusableReason::AddUnfinished,
        UnusableReason::DirectoryGone,
        UnusableReason::RepositoryGone,
        UnusableReason::GitGone,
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

#[test]
fn every_repair_prints_a_path_with_a_line_feed_on_one_line() {
    let text = "/w/a\nb";
    for mirror in [None, Some("/m/a\nb")] {
        let checkout = checkout(text, text, text, mirror);
        for reason in reasons(text) {
            let mut repairs = by_hand(&checkout, Some(Path::new("/m")), &reason);
            repairs.push(at_no_checkout(text, &reason));
            for repair in repairs {
                assert!(!repair.contains('\n'), "{reason:?}: {repair}");
            }
        }
    }
}

#[test]
fn a_git_command_of_a_repair_quotes_a_path_with_a_space() {
    let checkout = checkout("/w/my app", "/r/my app", "triage", None);
    let first = |reason| by_hand(&checkout, None, &reason).remove(0);
    for (repair, command) in [
        (
            first(UnusableReason::GitGone),
            "`git -C '/r/my app' worktree repair`",
        ),
        (
            first(UnusableReason::NotListed),
            "`git -C '/r/my app' worktree add '/w/my app' triage`",
        ),
        (
            first(UnusableReason::Submodule("a b".to_owned())),
            "`git -C '/w/my app' submodule deinit -- 'a b'`",
        ),
    ] {
        assert!(repair.contains(command), "{repair}");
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
