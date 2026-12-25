//! The parts of a removal's result that only `mxv remove --archived` fills:
//! the pins, and what a restore of the archive that stopped had left.

use std::fmt;

use multiverse::{Archive, StoppedBranch, StoppedRestore, in_quotes, printable};
use schemars::JsonSchema;
use serde::Serialize;

use super::removal_result::{DirectoryFate, LifecycleState, RemovalResult, unmerged};

#[cfg(test)]
mod tests;

/// A branch that a stopped restore created for a worktree, and that the
/// deletion of its archive deletes.
#[derive(Debug, Serialize, JsonSchema)]
pub(crate) struct DeletedBranchRow {
    /// The repository that holds the branch.
    repository: String,
    /// The branch's name.
    branch: String,
    /// The number of commits on the branch that are not on its base, or
    /// null when the base that the archive names is gone, so the number is
    /// unknown.
    unmerged_commits: Option<u32>,
}

impl From<&StoppedBranch> for DeletedBranchRow {
    fn from(stopped: &StoppedBranch) -> Self {
        Self {
            repository: stopped.repository.display().to_string(),
            branch: stopped.branch.clone(),
            unmerged_commits: stopped.unmerged_commits,
        }
    }
}

/// Prints the branch as the object of a sentence that deletes it, with the
/// names that a repository controls as [`in_quotes`] shows them.
impl fmt::Display for DeletedBranchRow {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "the branch {} of {}",
            in_quotes(&self.branch),
            in_quotes(&self.repository)
        )?;
        if self.unmerged_commits != Some(0) {
            write!(formatter, ", although {}", unmerged(self.unmerged_commits))?;
        }
        Ok(())
    }
}

/// Returns the directory `path` that a stopped restore left as the object
/// of a sentence that deletes it.
pub(crate) fn left_directory(path: &str) -> String {
    format!(
        "the directory {}, which a stopped restore left, with everything in it",
        in_quotes(path)
    )
}

impl RemovalResult {
    /// Returns the result of deleting `archive` and `volumes`, which a dry
    /// run only planned when `planned` is set.
    pub(crate) fn of_archive(
        archive: &Archive,
        volumes: Vec<String>,
        warnings: Vec<String>,
        planned: bool,
    ) -> Self {
        Self {
            state: LifecycleState::of(planned),
            name: archive.name.to_string(),
            path: archive.path.display().to_string(),
            directory: DirectoryFate::Missing,
            branches_deleted: Vec::new(),
            checkouts: Vec::new(),
            force: false,
            delete_unmerged: false,
            disposable: Vec::new(),
            discarded: Vec::new(),
            containers: Vec::new(),
            volumes,
            services: None,
            manifest_paths: Vec::new(),
            warnings,
            manifest_deleted: None,
            pins: archive
                .checkouts
                .iter()
                .map(|checkout| checkout.pin.clone())
                .collect(),
            of_archive: true,
            secrets: 0,
            planned,
        }
    }

    /// Returns this result with what the removal deletes of a restore that
    /// stopped.
    pub(crate) fn with_stopped(mut self, stopped: &StoppedRestore) -> Self {
        if stopped.directory.is_some() {
            self.directory = DirectoryFate::Removed;
        }
        self.branches_deleted = deleted_branches(stopped);
        self
    }

    /// Prints one sentence for each thing that the deletion of an archive
    /// deletes, where `deletes` is the verb in the tense of the run.
    pub(super) fn write_archived(
        &self,
        formatter: &mut fmt::Formatter<'_>,
        deletes: &str,
    ) -> fmt::Result {
        for pin in &self.pins {
            writeln!(formatter, "mxv {deletes} the pin {}.", in_quotes(&pin))?;
        }
        for volume in &self.volumes {
            writeln!(
                formatter,
                "mxv {deletes} the docker volume {} and the data in it.",
                in_quotes(&volume)
            )?;
        }
        if let Some(path) = &self.services {
            writeln!(
                formatter,
                "mxv {deletes} the service data {}.",
                in_quotes(&path)
            )?;
        }
        if self.directory == DirectoryFate::Removed {
            writeln!(formatter, "mxv {deletes} {}.", left_directory(&self.path))?;
        }
        for branch in &self.branches_deleted {
            writeln!(formatter, "mxv {deletes} {branch}.")?;
        }
        if self.planned {
            writeln!(
                formatter,
                "mxv {deletes} any secrets that it saved for the archive's workspace in the login Keychain, when no live workspace uses them."
            )?;
        } else if self.secrets > 0 {
            writeln!(
                formatter,
                "mxv {deletes} the secrets that it saved for the archive's workspace in the login Keychain."
            )?;
        }
        write!(
            formatter,
            "mxv {deletes} the archive {}.",
            printable(&self.name)
        )
    }
}

/// Returns the branches of `stopped` as rows.
pub(crate) fn deleted_branches(stopped: &StoppedRestore) -> Vec<DeletedBranchRow> {
    stopped
        .branches
        .iter()
        .map(DeletedBranchRow::from)
        .collect()
}
