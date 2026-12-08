//! What the questions and the dry runs say that a run deletes of a restore
//! that stopped.

use multiverse::{Archive, StoppedRestore};

use crate::rows::{deleted_branches, left_directory};

/// Returns the work inside the directory of a stopped restore of `archive`
/// that a person may have added and that goes with the directory. A commit
/// on a worktree's branch stays in its repository, so only a clone and a
/// detached worktree lose commits.
fn since(archive: &Archive) -> &'static str {
    if archive
        .checkouts
        .iter()
        .any(|checkout| checkout.mirror.is_some() || checkout.detached)
    {
        "files that you changed and commits that you made there since"
    } else {
        "files that you changed there since"
    }
}

/// Returns the sentences of the question of the deletion of `archive` that
/// name the directory and each branch of `stopped`, or nothing.
pub(super) fn removal_clause(archive: &Archive, stopped: &StoppedRestore) -> String {
    let mut clause = String::new();
    if let Some(directory) = &stopped.directory {
        clause = format!(
            " It deletes {}, including {}.",
            left_directory(&directory.display().to_string()),
            since(archive)
        );
    }
    for branch in deleted_branches(stopped) {
        clause.push_str(&format!(" It deletes {branch}."));
    }
    clause
}

/// Returns the question of a restore of `archive`, which says what the run
/// first deletes of a restore that stopped when the archive holds its mark.
pub(super) fn restore_question(archive: &Archive, stopped: &StoppedRestore) -> String {
    let mut question = format!(
        "Restore the workspace {} at {}?",
        archive.name,
        archive.path.display()
    );
    if archive.restoring.is_some() {
        question.push_str(" A restore of it stopped, so mxv first deletes ");
        question.push_str(&first_deleted(archive, stopped, "that directory"));
        question.push('.');
    }
    question
}

/// Returns the warnings of a dry run of `mxv restore`: one that says what
/// the run first deletes of a restore of `archive` that stopped, or none
/// when the archive holds no mark.
pub(super) fn restore_notes(archive: &Archive, stopped: &StoppedRestore) -> Vec<String> {
    if archive.restoring.is_none() {
        return Vec::new();
    }
    let directory = format!("the directory {}", archive.path.display());
    vec![format!(
        "a restore of this workspace stopped, so mxv first deletes {}",
        first_deleted(archive, stopped, &directory)
    )]
}

/// Returns the directory of `stopped` as the result of a restore shows it.
pub(super) fn deleted_directory(stopped: &StoppedRestore) -> Option<String> {
    stopped
        .directory
        .as_ref()
        .map(|directory| directory.display().to_string())
}

/// Returns what a restore of `archive` first deletes, with the words
/// `directory` for the directory of `stopped`. A restore makes a deleted
/// branch again at the same commit, so it names no branch.
fn first_deleted(archive: &Archive, stopped: &StoppedRestore, directory: &str) -> String {
    if stopped.directory.is_some() {
        format!(
            "{directory}, with everything in it, including {}",
            since(archive)
        )
    } else {
        "what that restore left".to_owned()
    }
}
