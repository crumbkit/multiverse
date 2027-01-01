//! The git commands that end a refusal of `mxv archive` for an operation
//! that a checkout paused, a nested repository, or a file over `archive_max_file`.

use std::path::Path;

use multiverse::{Operation, Unkept, UnkeptKind};

use crate::command::{self, Word};

/// Returns what keeps `item`, one of `items`, which are all that the refusal names.
pub(super) fn of_item(item: &Unkept, _items: &[Unkept]) -> String {
    of(&item.dir, &item.kind)
}

/// Returns what keeps `kind`, which an archive of the checkout at `dir` cannot
/// keep. An agent follows the line, so what loses work says what goes and
/// that a person decides.
pub(crate) fn of(dir: &Path, kind: &UnkeptKind) -> String {
    match kind {
        UnkeptKind::Paused { operation } => paused(dir, *operation),
        UnkeptKind::Nested { .. } => {
            "Push it to a remote of its own and move it out of the workspace, or add it as a submodule.".to_owned()
        }
        UnkeptKind::Submodule { dir, .. } => {
            let shown = crate::question::seen(dir);
            format!(
                "Push the submodule's commits or save its stashes from {shown} before archiving."
            )
        }
        UnkeptKind::TooLarge { .. } | _ => {
            "Move it out of the workspace. Only a person decides to delete it.".to_owned()
        }
    }
}

/// Returns what ends the `operation` that the checkout at `dir` paused:
/// the git commands that finish and abort it, or the directory to finish or
/// abort it in when the directory cannot print in a command line.
pub(crate) fn paused(dir: &Path, operation: Operation) -> String {
    let git = |words: &[&str]| {
        let mut all: Vec<&dyn Word> = vec![&"-C", &dir];
        all.extend(words.iter().map(|word| word as &dyn Word));
        command::line("git", &all)
    };
    let shown = crate::question::seen(dir);
    let finish_or_abort = |finish: &[&str], abort: &[&str]| match (git(finish), git(abort)) {
        (Some(finish), Some(abort)) => {
            format!(
                "Finish it with `{finish}`. Only a person decides to abort it with `{abort}`, which drops the conflict resolutions and every other change made since it paused."
            )
        }
        _ => format!(
            "Finish it in {shown}. Only a person decides to abort it, which drops the conflict resolutions and every other change made since it paused."
        ),
    };
    match operation {
        Operation::Merge => finish_or_abort(&["commit"], &["merge", "--abort"]),
        Operation::Rebase => finish_or_abort(&["rebase", "--continue"], &["rebase", "--abort"]),
        Operation::CherryPick | Operation::Sequence => {
            finish_or_abort(&["cherry-pick", "--continue"], &["cherry-pick", "--abort"])
        }
        Operation::Revert => finish_or_abort(&["revert", "--continue"], &["revert", "--abort"]),
        Operation::Bisect => match (git(&["bisect", "log"]), git(&["bisect", "reset"])) {
            (Some(log), Some(end)) => format!(
                "Save what `{log}` prints, and then end it with `{end}`, which forgets its marks."
            ),
            _ => format!("Save its log and then end it in {shown}."),
        },
        _ => format!("Finish it in {shown}."),
    }
}
