//! The text of a removal's result, with each name that a repository or the
//! file system chose as [`printable`] shows it. The JSON keeps the names raw.

use std::fmt;
use std::path::Path;

use crumbkit::Call;
use multiverse::{Allow, Removal, WorkspaceName, in_quotes, printable};

use crate::calls;
use crate::command;
use crate::failures::RemoveFlags;

use super::removal_result::{
    BranchState, CheckoutRemovalRow, DirectoryFate, LifecycleState, RemovalResult, commits,
    stashes, unmerged,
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
            writeln!(formatter, "mxv {discards} {}.", in_quotes(path))?;
        }
        for path in &self.disposable {
            let shown = in_quotes(path);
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
            let container = in_quotes(container);
            writeln!(formatter, "mxv {removes} the docker container {container}.")?;
        }
        if let Some(path) = &self.manifest_deleted {
            let path = in_quotes(path);
            writeln!(formatter, "mxv {deletes} the workspace manifest {path}.")?;
        }
        for volume in self.volumes.iter().map(in_quotes) {
            writeln!(
                formatter,
                "mxv {deletes} the docker volume {volume} and the data in it."
            )?;
        }
        if let Some(path) = &self.services {
            let path = in_quotes(path);
            writeln!(formatter, "mxv {deletes} the service data {path}.")?;
        }
        for checkout in &self.checkouts {
            let (path, branch) = (in_quotes(&checkout.path), in_quotes(&checkout.branch));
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
                    "mxv {keeps} the branch {branch}, because {}. {}.",
                    unmerged(checkout.unmerged_commits),
                    self.deletion(checkout)
                )?,
                BranchState::KeptMoved => writeln!(
                    formatter,
                    "mxv {keeps} the branch {branch}, because it moved after mxv planned the removal, so it may hold work that mxv did not show. {} shows its commits.",
                    log(checkout)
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
        if self.secrets > 0 && !self.planned {
            writeln!(
                formatter,
                "mxv {deletes} the secrets that it saved for the workspace in the login Keychain."
            )?;
        }
        if self.planned {
            writeln!(
                formatter,
                "mxv {deletes} any secrets that it saved for the workspace in the login Keychain."
            )?;
            writeln!(
                formatter,
                "It would delete work that no refusal lists too: each edit of a file that git's index marks skip-worktree or assume-unchanged, and each stash entry and ignored file inside a submodule."
            )?;
        }
        let path = in_quotes(&self.path);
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

/// Returns the git command that shows the commits of the branch of `checkout`,
/// between backticks, or its name alone when the branch or the repository
/// holds a character that no command line prints.
fn log(checkout: &CheckoutRemovalRow) -> String {
    let words: [&dyn command::Word; 4] = [&"-C", &checkout.repository, &"log", &checkout.branch];
    let instead = format!("git log in {}", in_quotes(&checkout.repository));
    command::pasted(command::line("git", &words), &instead)
}

impl RemovalResult {
    /// Returns the sentences that leave the deletion of the branch of
    /// `checkout`, which the removal keeps because it holds unmerged commits,
    /// to a person. Before the removal, the command is the same removal with
    /// `--delete-unmerged`. After it, the record is gone, so it is the git
    /// command that deletes the branch, after the one that shows its
    /// commits.
    fn deletion(&self, checkout: &CheckoutRemovalRow) -> String {
        if self.planned {
            // mxv refuses a removal of a workspace with docker volumes
            // unless the caller gave the flag, so volumes say that it did.
            let flags = RemoveFlags {
                allow: Allow {
                    discard_changes: self.force,
                    delete_unmerged: true,
                },
                delete_volumes: !self.volumes.is_empty(),
                dry_run: false,
            };
            return format!(
                "To delete it too, {}",
                calls::left_to_person(
                    &Call::typed(flags.words(&self.name)),
                    "the commits that only that branch holds, with all that this dry run lists"
                )
            );
        }
        let words: [&dyn command::Word; 5] = [
            &"-C",
            &checkout.repository,
            &"branch",
            &"-D",
            &checkout.branch,
        ];
        let instead = format!("git branch -D in {}", in_quotes(&checkout.repository));
        format!(
            "{} shows its commits. To delete it, let a person run {}, because the command deletes the commits that only that branch holds",
            log(checkout),
            command::pasted(command::line("git", &words), &instead)
        )
    }
}

impl RemovalResult {
    /// Returns the result of `removal`, which a dry run only planned when
    /// `planned` is set.
    pub(crate) fn new(removal: &Removal, planned: bool) -> Self {
        Self {
            state: LifecycleState::of(planned),
            name: removal.workspace.name.to_string(),
            path: removal.workspace.path.display().to_string(),
            directory: removal.directory.into(),
            branches_deleted: Vec::new(),
            checkouts: removal
                .checkouts
                .iter()
                .map(CheckoutRemovalRow::from)
                .collect(),
            force: removal.allow.discard_changes,
            delete_unmerged: removal.allow.delete_unmerged,
            disposable: removal.disposable.clone(),
            discarded: removal.discarded.clone(),
            containers: Vec::new(),
            volumes: Vec::new(),
            services: None,
            manifest_paths: removal.manifest.clone(),
            warnings: removal.warnings.clone(),
            manifest_deleted: removal
                .workspace_manifest
                .as_ref()
                .map(|path| path.display().to_string()),
            pins: Vec::new(),
            of_archive: false,
            secrets: 0,
            planned,
        }
    }

    /// Returns the result of a removal of `name` that had nothing to do,
    /// because no workspace has the name, or with `of_archive` no archive.
    /// `planned` is set on a dry run, as for every result.
    pub(crate) fn unchanged(
        name: &WorkspaceName,
        path: &Path,
        of_archive: bool,
        planned: bool,
    ) -> Self {
        Self {
            state: LifecycleState::Unchanged,
            name: name.to_string(),
            path: path.display().to_string(),
            directory: DirectoryFate::Missing,
            branches_deleted: Vec::new(),
            checkouts: Vec::new(),
            force: false,
            delete_unmerged: false,
            disposable: Vec::new(),
            discarded: Vec::new(),
            containers: Vec::new(),
            volumes: Vec::new(),
            services: None,
            manifest_paths: Vec::new(),
            warnings: Vec::new(),
            manifest_deleted: None,
            pins: Vec::new(),
            of_archive,
            secrets: 0,
            planned,
        }
    }

    /// Returns this result with the docker containers that the removal
    /// removes and the volumes that it deletes.
    pub(crate) fn with_docker(mut self, containers: Vec<String>, volumes: Vec<String>) -> Self {
        self.containers = containers;
        self.volumes = volumes;
        self
    }

    /// Returns this result with `services`, the directory of the service
    /// data that the removal deletes, or none.
    pub(crate) fn with_services(mut self, services: Option<&Path>) -> Self {
        self.services = services.map(|path| path.display().to_string());
        self
    }

    /// Returns this result with the number of Keychain items that the removal
    /// deleted.
    pub(crate) fn with_secrets(mut self, secrets: usize) -> Self {
        self.secrets = secrets;
        self
    }

    /// Returns this result with `warnings` added after its own.
    pub(crate) fn with_warnings(mut self, warnings: Vec<String>) -> Self {
        self.warnings.extend(warnings);
        self
    }
}
