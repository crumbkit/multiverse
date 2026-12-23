//! What the questions and the dry runs say that a run deletes of a restore
//! that stopped, and the failure of a restore after that deletion.

use std::fmt;

use crumbkit::{Code, Failure, Field, Recovery};
use multiverse::{Archive, StoppedRestore, Unrestored, WorkspaceName, printable};

use super::failure::{Finisher, restore_refusal};
use crate::failures::MxvFailure;
use crate::rows::{deleted_branches, left_directory};

/// Returns the work inside the directory of `stopped` that a person may have
/// added and that goes with the directory.
const fn since(stopped: &StoppedRestore) -> &'static str {
    if stopped.commits_in_directory {
        "files that you changed and commits that you made there since"
    } else {
        "files that you changed there since"
    }
}

/// Returns the sentences of the question of an archive's deletion that name
/// the directory and each branch of `stopped`, or nothing.
pub(super) fn removal_clause(stopped: &StoppedRestore) -> String {
    let mut clause = String::new();
    if let Some(directory) = &stopped.directory {
        clause = format!(
            " It deletes {}, including {}.",
            left_directory(&directory.display().to_string()),
            since(stopped)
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
        question.push_str(&first_deleted(stopped, "that directory"));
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
        first_deleted(stopped, &directory)
    )]
}

/// Returns the directory of `stopped` as the result of a restore shows it.
pub(super) fn deleted_directory(stopped: &StoppedRestore) -> Option<String> {
    stopped
        .directory
        .as_ref()
        .map(|directory| directory.display().to_string())
}

/// Returns what a restore first deletes, with the words `directory` for the
/// directory of `stopped`. A restore makes a deleted
/// branch again at the same commit, so it names no branch.
fn first_deleted(stopped: &StoppedRestore, directory: &str) -> String {
    if stopped.directory.is_some() {
        format!(
            "{directory}, with everything in it, including {}",
            since(stopped)
        )
    } else {
        "what that restore left".to_owned()
    }
}

/// The failure of a restore that had already deleted the directory that a
/// stopped restore left. It names the directory, because a run with `--yes`
/// named it nowhere else, and keeps the code, the causes, the fields and the
/// next steps of `failure`.
#[derive(Debug)]
struct FailedAfterDeletion {
    /// The directory, which is gone with everything that was in it.
    directory: String,
    /// What failed.
    failure: crumbkit::Error,
}

/// Returns `failure` as the failure of a restore that first deleted what
/// `stopped` names.
pub(super) fn after_deletion(
    stopped: &StoppedRestore,
    failure: crumbkit::Error,
) -> crumbkit::Error {
    match deleted_directory(stopped) {
        Some(directory) => FailedAfterDeletion { directory, failure }.into(),
        None => failure,
    }
}

/// Returns the failure of a restore of `name` that deleted what `stopped`
/// names and then ended without the workspace because of `why`.
pub(super) fn unrestored(
    name: &WorkspaceName,
    stopped: &StoppedRestore,
    why: Unrestored,
    finisher: impl FnOnce() -> Finisher,
) -> crumbkit::Error {
    let failure = match why {
        Unrestored::Refused(refusal) => restore_refusal(name, refusal, finisher).into(),
        Unrestored::Failed(error) => MxvFailure::from(error).into(),
    };
    after_deletion(stopped, failure)
}

impl fmt::Display for FailedAfterDeletion {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "mxv deleted {}, and then failed: {}",
            left_directory(&printable(&self.directory)),
            self.failure.failure()
        )
    }
}

impl std::error::Error for FailedAfterDeletion {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        // The message holds the failure's own text.
        self.failure.failure().source()
    }
}

impl Failure for FailedAfterDeletion {
    fn code(&self) -> Code<'_> {
        self.failure.failure().code()
    }

    fn causes(&self) -> Vec<String> {
        self.failure.failure().causes()
    }

    fn recovery(&self) -> Recovery {
        self.failure.failure().recovery()
    }

    fn alternatives(&self) -> Vec<Recovery> {
        self.failure.failure().alternatives()
    }

    fn fields(&self) -> Vec<Field<'_>> {
        let mut fields = self.failure.failure().fields();
        fields.push(Field::new("directory_deleted", &self.directory));
        fields
    }
}
