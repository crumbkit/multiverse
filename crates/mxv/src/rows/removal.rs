//! The text of a removal's result, with each name that a repository or the
//! file system chose as [`printable`] shows it. The JSON keeps the names raw.

use std::fmt;

use multiverse::printable;

use super::{
    Allow, BranchState, CheckoutRemovalRow, DirectoryFate, LifecycleState, RemovalResult, commits,
    remove_line, stashes, unmerged,
};

#[cfg(test)]
mod tests;

/// Prints one sentence for the workspace, one for each checkout, and one
/// for the record, in the future tense for a dry run.
impl fmt::Display for RemovalResult {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.state == LifecycleState::Unchanged {
            let what = if self.of_archive {
                "archive"
            } else {
                "workspace"
            };
            return writeln!(
                formatter,
                "There is no {what} named {}, so there is nothing to do.",
                printable(&self.name)
            );
        }
        let (removes, deletes, keeps, discards) = if self.planned {
            (
                "would remove",
                "would delete",
                "would keep",
                "would discard",
            )
        } else {
            ("removed", "deleted", "kept", "discarded")
        };
        for warning in &self.warnings {
            writeln!(formatter, "Warning: {}.", printable(warning))?;
        }
        if self.of_archive {
            return self.write_archived(formatter, deletes);
        }
        for path in &self.discarded {
            writeln!(formatter, "mxv {discards} {}.", printable(path))?;
        }
        for path in &self.disposable {
            let shown = printable(path);
            if self.manifest_paths.contains(path) {
                writeln!(
                    formatter,
                    "mxv {deletes} the ignored directory {shown}, which only the repository's mxv.toml declares disposable."
                )?;
            } else {
                writeln!(
                    formatter,
                    "mxv {deletes} the ignored build directory {shown}."
                )?;
            }
        }
        for container in &self.containers {
            let container = printable(container);
            writeln!(formatter, "mxv {removes} the docker container {container}.")?;
        }
        if let Some(path) = &self.manifest_deleted {
            let path = printable(path);
            writeln!(formatter, "mxv {deletes} the workspace manifest {path}.")?;
        }
        for volume in self.volumes.iter().map(|volume| printable(volume)) {
            writeln!(
                formatter,
                "mxv {deletes} the docker volume {volume} and the data in it."
            )?;
        }
        if let Some(path) = &self.services {
            let path = printable(path);
            writeln!(formatter, "mxv {deletes} the service data {path}.")?;
        }
        for checkout in &self.checkouts {
            let (path, branch) = (printable(&checkout.path), printable(&checkout.branch));
            match checkout.checkout {
                DirectoryFate::Removed | DirectoryFate::Kept => {
                    writeln!(formatter, "mxv {removes} the checkout {path}.")?;
                }
                DirectoryFate::Missing => {
                    writeln!(formatter, "The checkout {path} was already gone.")?;
                }
            }
            if checkout.stashes > 0 {
                writeln!(
                    formatter,
                    "mxv {deletes} {} from the checkout {path}.",
                    stashes(checkout.stashes)
                )?;
            }
            if checkout.stray_commits > 0 {
                writeln!(
                    formatter,
                    "mxv {deletes} {} that no branch holds from the checkout {path}.",
                    commits(checkout.stray_commits)
                )?;
            }
            match checkout.branch_fate {
                BranchState::Deleted => writeln!(formatter, "mxv {deletes} the branch {branch}.")?,
                BranchState::KeptUnmerged => writeln!(
                    formatter,
                    "mxv {keeps} the branch {branch}, because {}. `{}` deletes it.",
                    unmerged(checkout.unmerged_commits),
                    self.deletion(checkout)
                )?,
                BranchState::KeptMoved => writeln!(
                    formatter,
                    "mxv {keeps} the branch {branch}, because it moved after mxv planned the removal, so it may hold work that mxv did not show. `git -C {} log {branch}` shows its commits.",
                    printable(&checkout.repository)
                )?,
                BranchState::DeletedUnmerged => writeln!(
                    formatter,
                    "mxv {deletes} the branch {branch}, although {}.",
                    unmerged(checkout.unmerged_commits)
                )?,
                BranchState::Missing => {
                    writeln!(formatter, "The branch {branch} was already gone.")?;
                }
            }
        }
        let path = printable(&self.path);
        match self.directory {
            DirectoryFate::Removed => writeln!(formatter, "mxv {removes} the directory {path}.")?,
            DirectoryFate::Kept => writeln!(
                formatter,
                "mxv {keeps} the directory {path}, because it holds other files."
            )?,
            DirectoryFate::Missing => {
                writeln!(formatter, "The directory {path} was already gone.")?
            }
        }
        write!(
            formatter,
            "mxv {deletes} the record of the workspace {}.",
            printable(&self.name)
        )
    }
}

impl RemovalResult {
    /// Returns the command line that deletes the branch of `checkout`,
    /// which the removal keeps because it holds unmerged commits. Before the
    /// removal, it is the same removal with `--delete-unmerged`. After it,
    /// the record is gone, so it is the git command that deletes the
    /// branch.
    fn deletion(&self, checkout: &CheckoutRemovalRow) -> String {
        if self.planned {
            remove_line(
                &self.name,
                Allow {
                    discard_changes: self.force,
                    delete_unmerged: true,
                },
            )
        } else {
            format!(
                "git -C {} branch -D {}",
                printable(&checkout.repository),
                printable(&checkout.branch)
            )
        }
    }
}
