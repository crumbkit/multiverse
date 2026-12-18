//! The git commands that end a refusal of `mxv archive` for an operation
//! that a checkout paused, or for a file that git hides from the archive.

use std::path::Path;

use multiverse::Operation;

use crate::command::{self, Word};

/// Returns what ends the `operation` that the checkout at `dir` paused in
/// the submodule at `at`, or in the checkout itself when `at` is empty:
/// the git commands that finish and abort it, or the directory to finish or
/// abort it in when the directory cannot print in a command line.
pub(crate) fn paused(dir: &Path, at: &str, operation: Operation) -> String {
    let dir = if at.is_empty() {
        dir.to_path_buf()
    } else {
        dir.join(at.trim_end_matches('/'))
    };
    let git = |words: &[&str]| {
        let mut all: Vec<&dyn Word> = vec![&"-C", &dir];
        all.extend(words.iter().map(|word| word as &dyn Word));
        command::line("git", &all)
    };
    let shown = command::named(&dir.display().to_string());
    let finish_or_abort = |finish: &[&str], abort: &[&str]| match (git(finish), git(abort)) {
        (Some(finish), Some(abort)) => {
            format!("Finish it with `{finish}`, or abort it with `{abort}`.")
        }
        _ => format!("Finish or abort it in {shown}."),
    };
    match operation {
        Operation::Merge => finish_or_abort(&["commit"], &["merge", "--abort"]),
        Operation::Rebase => finish_or_abort(&["rebase", "--continue"], &["rebase", "--abort"]),
        Operation::CherryPick | Operation::Sequence => {
            finish_or_abort(&["cherry-pick", "--continue"], &["cherry-pick", "--abort"])
        }
        Operation::Revert => finish_or_abort(&["revert", "--continue"], &["revert", "--abort"]),
        Operation::Bisect => git(&["bisect", "reset"]).map_or_else(
            || format!("End it in {shown}."),
            |end| format!("End it with `{end}`."),
        ),
        _ => format!("Finish or abort it in {shown}."),
    }
}

/// Returns how to clear the mark `flag` names, such as
/// `--no-skip-worktree`, from `file` of the checkout at `dir`: the git
/// command, with `--` before the file so git reads a name that starts with
/// `-` as a file, or the directory to run it in when either cannot print in
/// a command line.
pub(crate) fn hidden(dir: &Path, file: &str, flag: &str) -> String {
    let line = command::line("git", &[&"-C", &dir, &"update-index", &flag, &"--", &file]);
    let shown = command::named(&dir.display().to_string());
    let clear = command::pasted(line, &format!("git update-index {flag} in {shown}"));
    format!("Clear the mark with {clear}, then archive again.")
}
