//! The command lines and steps that name a removal or a clean of a
//! workspace, for the hints and recoveries of the removal's failures.

use crumbkit::{Call, Recovery, Then};
use multiverse::Allow;

/// Returns the words after `mxv` of a removal of the workspace `name` with
/// the flags that `allow` stands for, followed by `last`, such as
/// `["remove", "notes", "--force", "--yes"]`.
pub(super) fn remove_words(name: &str, allow: Allow, last: &str) -> Vec<String> {
    let mut words = removal_words(name, allow);
    words.push(last.to_owned());
    words
}

/// Returns the words after `mxv` of a removal of the workspace `name` with
/// the flags that `allow` stands for, such as `["remove", "notes",
/// "--force"]`.
pub(super) fn removal_words(name: &str, allow: Allow) -> Vec<String> {
    let mut words = vec!["remove".to_owned(), name.to_owned()];
    if allow.discard_changes {
        words.push("--force".to_owned());
    }
    if allow.delete_unmerged {
        words.push("--delete-unmerged".to_owned());
    }
    words
}

/// Returns the words after `mxv` of `mxv clean NAME --disposable --idle
/// 0s` for the workspace `name`, followed by `last`, which deletes the
/// workspace's whole disposable set, the paths that only a repository's
/// own `mxv.toml` declares included, and no file outside that set.
fn clean_disposable_words(name: &str, last: &str) -> Vec<String> {
    ["clean", name, "--disposable", "--idle", "0s", last]
        .into_iter()
        .map(str::to_owned)
        .collect()
}

/// Returns the first step of a removal or an archive of the workspace
/// `name` that only paths that a repository's own `mxv.toml` declares
/// disposable stop: the dry run of the clean that would delete them, which
/// shows what the clean would free and changes nothing. The refusal's own
/// message lists the paths.
pub(crate) fn clean_disposable_dry_run(name: &str) -> Recovery {
    Recovery::Run(Call::typed(clean_disposable_words(name, "--dry-run")))
}

/// Returns the step after [`clean_disposable_dry_run`]: once the reader
/// has checked the paths that the refusal lists, the clean that deletes the
/// workspace's disposable set, those paths with it, and no file outside
/// that set. Its repair names no mxv command, because a command belongs in
/// a typed call.
pub(crate) fn clean_disposable(name: &str) -> Recovery {
    Recovery::after(
        "check that the paths that this error lists hold nothing you want to keep",
        Then::Run(Call::typed(clean_disposable_words(name, "--yes"))),
    )
}

/// Returns the command line of a removal of the workspace `name` that
/// allows what `allow` allows and runs without asking, such as
/// `mxv remove notes --force --yes`, for the text of a hint. A caller
/// without a terminal cannot answer the question, so the line has `--yes`.
pub(crate) fn remove_line(name: &str, allow: Allow) -> String {
    format!("mxv {}", remove_words(name, allow, "--yes").join(" "))
}

/// Returns the command line of a removal of the workspace `name` that
/// allows what `allow` allows, deletes the workspace's docker volumes and
/// runs without asking, such as `mxv remove notes --force
/// --delete-volumes --yes`, for the text of a hint.
pub(crate) fn remove_volumes_line(name: &str, allow: Allow) -> String {
    let mut words = remove_words(name, allow, "--delete-volumes");
    words.push("--yes".to_owned());
    format!("mxv {}", words.join(" "))
}

/// Returns the recovery that runs the removal of the workspace `name` with
/// the flags of `allow` and `--yes`.
pub(super) fn run_removal(name: &str, allow: Allow) -> Recovery {
    Recovery::Run(Call::typed(remove_words(name, allow, "--yes")))
}

/// Returns the recovery that makes `repair` and then runs the removal of
/// the workspace `name` with the flags of `allow` and `--yes`. `repair`
/// names no mxv command, because a command belongs in a typed call.
pub(super) fn removal_after(repair: impl Into<String>, name: &str, allow: Allow) -> Recovery {
    Recovery::after(
        repair,
        Then::Run(Call::typed(remove_words(name, allow, "--yes"))),
    )
}

/// Returns `allow` with discarding changes allowed as well.
pub(super) const fn forced(allow: Allow) -> Allow {
    Allow {
        discard_changes: true,
        ..allow
    }
}

/// Returns `allow` with deleting unmerged commits allowed as well.
pub(super) const fn unmerged(allow: Allow) -> Allow {
    Allow {
        delete_unmerged: true,
        ..allow
    }
}
