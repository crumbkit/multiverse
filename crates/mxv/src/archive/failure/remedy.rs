//! The git commands that end a refusal of `mxv archive` for an operation
//! that a checkout paused, or for a file that git hides from the archive.

use std::path::{Path, PathBuf};

use multiverse::{Files, Operation, Unkept, UnkeptKind};

use crate::command::{self, Word, git_in};
use crate::failures::{NO_FILES, readable};

/// What keeps a repository, or a stash entry, that is in a submodule whose changes
/// mxv does not read.
pub(crate) const PART_OF_UNREAD: &str = "Move the submodule that it is part of out of the workspace, and run no git command in it, because it has a config and hooks of its own.";

/// Returns what keeps `item`, one of `items`, which are all that the refusal names.
pub(super) fn of_item(item: &Unkept, items: &[Unkept]) -> String {
    if let UnkeptKind::Nested { path, .. }
    | UnkeptKind::Submodule {
        path,
        files: Files::Present,
        ..
    } = &item.kind
        && items.iter().any(|other| {
            other.dir == item.dir
                && matches!(&other.kind, UnkeptKind::Unread(unread) if unread.covers(path))
        })
    {
        return PART_OF_UNREAD.to_owned();
    }
    of(&item.dir, &item.kind)
}

/// Returns what keeps `kind`, which an archive of the checkout at `dir` cannot
/// keep. An agent follows the line, so what loses work says what goes and
/// that a person decides.
pub(crate) fn of(dir: &Path, kind: &UnkeptKind) -> String {
    match kind {
        UnkeptKind::Paused { at, operation } => paused(dir, at, *operation),
        UnkeptKind::Hidden {
            at,
            path,
            skip_worktree,
            ..
        } => {
            let flag = if *skip_worktree {
                "--no-skip-worktree"
            } else {
                "--no-assume-unchanged"
            };
            hidden(&place(dir, at), path, flag)
        }
        UnkeptKind::Nested { .. } => "Push it to a remote of its own and move it out of the workspace, or add it as a submodule.".to_owned(),
        UnkeptKind::Unread(unread) if unread.hides_changes() => {
            let repair = readable(dir, unread);
            let (first, rest) = repair.split_at(1);
            format!("{}{rest}.", first.to_ascii_uppercase())
        }
        UnkeptKind::Unread(_) => "Make it readable, or move it out of the workspace.".to_owned(),
        UnkeptKind::Submodule { files, dir, .. } if *files != Files::Present => kept(dir, *files),
        UnkeptKind::Submodule { .. } => "Commit and push that work in the submodule. Only a person decides to discard it, which loses it.".to_owned(),
        UnkeptKind::Root { .. } => "Stop what made it, or move it out of the workspace. Only a person decides to delete it.".to_owned(),
        UnkeptKind::TooLarge { .. }
        | UnkeptKind::Ignored { .. }
        | UnkeptKind::Unlisted { .. }
        | _ => "Move it out of the workspace. Only a person decides to delete it.".to_owned(),
    }
}

/// Returns how to save the work in `dir`, the git directory that the checkout
/// keeps for a submodule whose folder holds `files`.
fn kept(dir: &Path, files: Files) -> String {
    let branch = git_in(dir, &[&NO_FILES, &"branch"], "<NAME> <COMMIT>", "branch");
    let push = git_in(dir, &[&NO_FILES, &"push"], "<REMOTE> <BRANCH>", "push");
    let why = if files == Files::Replaced {
        " Run no git command in the submodule's folder, because it holds another repository, with a config and hooks of its own."
    } else {
        ""
    };
    format!(
        "To save that work, keep each commit that no branch holds on a branch with {branch}, and push the commits of the branch with {push}.{why} Only a person decides to discard it, which loses it."
    )
}

/// Returns the directory of the submodule at `at` of the checkout at `dir`,
/// or `dir` itself when `at` is empty.
fn place(dir: &Path, at: &str) -> PathBuf {
    if at.is_empty() {
        dir.to_path_buf()
    } else {
        dir.join(at.trim_end_matches('/'))
    }
}

/// Returns what ends the `operation` that the checkout at `dir` paused in
/// the submodule at `at`, or in the checkout itself when `at` is empty:
/// the git commands that finish and abort it, or the directory to finish or
/// abort it in when the directory cannot print in a command line.
pub(crate) fn paused(dir: &Path, at: &str, operation: Operation) -> String {
    let dir = place(dir, at);
    let git = |words: &[&str]| {
        let mut all: Vec<&dyn Word> = vec![&"-C", &dir];
        all.extend(words.iter().map(|word| word as &dyn Word));
        command::line("git", &all)
    };
    let shown = crate::question::seen(&dir);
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

/// Returns how to clear the mark `flag` names, such as
/// `--no-skip-worktree`, from `file` of the checkout at `dir`: the git
/// command, with `--` before the file so git reads a name that starts with
/// `-` as a file, or the directory to run it in when either cannot print in
/// a command line.
pub(crate) fn hidden(dir: &Path, file: &str, flag: &str) -> String {
    let line = command::line("git", &[&"-C", &dir, &"update-index", &flag, &"--", &file]);
    let shown = crate::question::seen(dir);
    let clear = command::pasted(line, &format!("git update-index {flag} in {shown}"));
    format!("Clear the mark with {clear}.")
}
