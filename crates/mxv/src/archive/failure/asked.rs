//! The command that archive, restore or removal of an archive refused, and
//! the failure that it gets. The step of a refusal repeats what the caller
//! gave, and every condition here is the library's own, so a step that mxv
//! prints is one that mxv takes.

use std::path::{Path, PathBuf};

use crumbkit::Yes;
use multiverse::{
    ArchivePlanned, ArchiveRefusal, Checkout, UnusableReason, WorkspaceName, in_quotes,
};

use super::super::ArchiveArgs;
use super::{ArchiveFailure, Repair};
use crate::command::git_in;
use crate::environment::Environment;
use crate::failures::{MxvFailure, add};
use crate::question::seen;
use crate::verbs::configured;

mod given;
mod holder;
mod restore;
#[cfg(test)]
pub(crate) mod tests;

pub(crate) use given::Given;
use holder::holder;
pub(crate) use holder::lost;

/// A command about the archive of a name, which mxv refuses.
pub(crate) struct Asked<'a> {
    /// The environment of the run.
    environment: &'a Environment,
    /// The name of the workspace or the archive.
    name: &'a WorkspaceName,
    /// What the caller gave.
    given: Given,
}

impl<'a> Asked<'a> {
    /// Returns the command about `name` with the flags `given`.
    pub(crate) const fn new(
        environment: &'a Environment,
        name: &'a WorkspaceName,
        given: Given,
    ) -> Self {
        Self {
            environment,
            name,
            given,
        }
    }

    /// Returns the environment of the run.
    pub(crate) const fn environment(&self) -> &'a Environment {
        self.environment
    }

    /// Returns the flags that the caller gave.
    pub(crate) const fn given(&self) -> Given {
        self.given
    }

    /// Returns the name that the command is about.
    pub(crate) const fn name(&self) -> &'a WorkspaceName {
        self.name
    }

    /// Returns `planned`, the plan of the archive that `args` describe, or
    /// the error of the refusal that the archive makes before it asks
    /// anything: the plan's own refusal, or, without `--force`, a path that
    /// only a repository's own `mxv.toml` declares disposable when `--yes`
    /// answers the question or nothing asks it. `mxv archive` and the plan
    /// of the archive pass of `mxv clean` both call it, so the dry run of
    /// `mxv clean` refuses what its real run refuses.
    pub(crate) fn admitted(
        &self,
        planned: ArchivePlanned,
        args: &ArchiveArgs,
    ) -> Result<ArchivePlanned, crumbkit::Error> {
        let answered = args.yes != Yes::default() || args.unattended;
        match planned {
            ArchivePlanned::Refused(refusal) => Err(self.refused(refusal)),
            ArchivePlanned::Ready(plan)
                if !args.force && answered && !plan.removal.manifest.is_empty() =>
            {
                Err(ArchiveFailure::ManifestDisposable {
                    name: self.name.to_string(),
                    paths: plan.removal.manifest.clone(),
                    given: self.given,
                }
                .into())
            }
            planned @ (ArchivePlanned::Ready(_)
            | ArchivePlanned::Finish(_)
            | ArchivePlanned::Unchanged(_)) => Ok(planned),
        }
    }

    /// Returns the error of `refusal`: the failure of a workspace that
    /// `mxv new` did not finish, which every verb that needs a finished
    /// workspace shares, or else the archive's own.
    pub(crate) fn refused(&self, refusal: ArchiveRefusal) -> crumbkit::Error {
        if matches!(refusal, ArchiveRefusal::Creating) {
            let name = self.name.to_string();
            return MxvFailure::Creating { name }.into();
        }
        self.archive_refusal(refusal).into()
    }

    /// Returns the failure of `refusal`.
    fn archive_refusal(&self, refusal: ArchiveRefusal) -> ArchiveFailure {
        let name = self.name.to_string();
        let given = self.given;
        match refusal {
            ArchiveRefusal::NameTaken(archive) => ArchiveFailure::NameTaken {
                name,
                holder: holder(&archive, self.live().as_ref()),
            },
            ArchiveRefusal::PinsGone(archive) => ArchiveFailure::PinsGone {
                name,
                lost: lost(&archive),
                given,
            },
            ArchiveRefusal::WorkspaceRemoved(_) => ArchiveFailure::WorkspaceRemoved { name },
            ArchiveRefusal::RenameUnfinished(other) => ArchiveFailure::RenameUnfinished {
                name,
                other: other.name.to_string(),
            },
            ArchiveRefusal::MirrorMissing { folder, mirror } => ArchiveFailure::MirrorMissing {
                repo: self.repo_of_mirror(&folder),
                folder,
                mirror: mirror.display().to_string(),
                name,
                given,
            },
            ArchiveRefusal::Unusable { folder, reason } => ArchiveFailure::Unusable {
                name,
                repairs: self.repairs(&folder, &reason),
                folder,
                reason: reason.to_string(),
                given,
            },
            ArchiveRefusal::Unkeepable(found) => ArchiveFailure::Unkeepable {
                name,
                items: found.items,
                manifest: found.manifest,
                given,
            },
            ArchiveRefusal::SourceChanged {
                folder,
                differences,
            } => ArchiveFailure::SourceChanged {
                name,
                folder,
                differences,
                given,
            },
            ArchiveRefusal::RecordTooLarge { bytes, most } => ArchiveFailure::RecordTooLarge {
                name,
                bytes,
                most,
                given,
            },
            ArchiveRefusal::NotFound | ArchiveRefusal::Creating => {
                ArchiveFailure::NotFound { name }
            }
            _ => ArchiveFailure::NotFound { name },
        }
    }

    /// Returns the checkout `folder` of the workspace.
    fn checkout(&self, folder: &str) -> Option<Checkout> {
        self.live()?
            .checkouts
            .into_iter()
            .find(|checkout| checkout.name == folder)
    }

    /// Returns the value of `--repo` with which `mxv new` makes the mirror of
    /// the checkout `folder` again, or `None` when mxv does not know it.
    fn repo_of_mirror(&self, folder: &str) -> Option<PathBuf> {
        let workspaces = configured(self.environment).ok()?;
        workspaces.repo_of_mirror(&self.checkout(folder)?)
    }

    /// Returns the repairs of the checkout `folder`, which an archive cannot
    /// read for `reason`, the one that loses nothing first.
    fn repairs(&self, folder: &str, reason: &UnusableReason) -> Vec<Repair> {
        let mirrors = self.environment.mirrors().ok();
        if *reason == UnusableReason::AddUnfinished
            && let Some(workspace) = self.live()
            && let Some(MxvFailure::Incomplete { resume, .. }) =
                add::unfinished(&workspace, mirrors.as_deref())
        {
            return vec![Repair::Resume(resume)];
        }
        let path = self
            .checkout(folder)
            .map_or_else(|| PathBuf::from(folder), |checkout| checkout.path);
        let checkout = self.checkout(folder);
        let clone = checkout
            .as_ref()
            .is_some_and(|checkout| !checkout.made.is_worktree());
        if clone && *reason == UnusableReason::NotListed {
            return vec![Repair::Hand(linked_clone(&path))];
        }
        let source = checkout.map(|checkout| checkout.source);
        vec![Repair::Hand(by_hand(
            &path,
            source.as_deref().unwrap_or(&path),
            reason,
        ))]
    }
}

/// Returns the repair of the clone at `path`, whose `.git` is no directory,
/// as when its git directory is somewhere else.
fn linked_clone(path: &Path) -> String {
    format!(
        "put the .git directory of the clone {} back in it, because its .git is no directory, and an archive reads only a clone that holds its repository itself",
        seen(path)
    )
}

/// Returns the repair by hand of the checkout at `path`, whose repository is
/// `source` when it is a worktree, and which an archive cannot read for
/// `reason`. It holds a git command only where mxv read what makes the command
/// work and lose nothing: `UnusableReason::GitFileLost` and
/// `UnusableReason::Locked` both say that the repository lists the worktree.
/// Otherwise it says what is wrong and what to put back.
fn by_hand(path: &Path, source: &Path, reason: &UnusableReason) -> String {
    let (at, repository) = (seen(path), seen(source));
    match reason {
        UnusableReason::RepositoryGone => format!(
            "put the repository {repository} back, because the checkout {at} is a worktree of it"
        ),
        UnusableReason::GitFileLost => format!(
            "write the .git file of the worktree {at} with {}",
            git_in(source, &[&"worktree", &"repair"], "", "worktree repair")
        ),
        // The lock keeps git from pruning its entry of the worktree, which can
        // be all that names a commit, so the directory comes back first.
        UnusableReason::Locked(_) if !path.is_dir() => format!(
            "put the directory {at} back, which is gone, and leave the lock of the worktree until then"
        ),
        UnusableReason::Locked(_) => format!(
            "when nothing else uses the checkout {at}, whose directory is there, unlock it with {}",
            git_in(
                source,
                &[&"worktree", &"unlock", &path],
                "",
                "worktree unlock"
            )
        ),
        UnusableReason::DirectoryGone => format!("put the directory {at} back"),
        UnusableReason::GitGone | UnusableReason::RemovalStopped => {
            format!("put the .git of the checkout {at} back, which is gone")
        }
        UnusableReason::GitUnreadable => format!(
            "put the .git of the checkout {at} back as it was, because it is there and git cannot read a repository through it"
        ),
        UnusableReason::NotListedHead | UnusableReason::NotListed => format!(
            "put back the repository that the worktree {at} was made from when another one is at {repository} now, or else what git kept there about the worktree, because the repository at {repository} does not list it; keep a copy of the worktree's files first"
        ),
        UnusableReason::GitReplaced => format!(
            "put the .git file of the worktree {at} back, because a .git directory of another repository is in its place; keep that directory somewhere else when you need it"
        ),
        UnusableReason::NoCommit => format!(
            "give the checkout {at} a commit, because its HEAD names none: commit to its branch, or save its files and switch it to a branch that holds a commit"
        ),
        UnusableReason::Submodule(submodule) => format!(
            "push the commits of the submodule {} in {at}, and copy its ignored files somewhere else. Only a person decides to deinitialise it with git, which deletes every file in it",
            in_quotes(submodule)
        ),
        UnusableReason::Link(link) => format!(
            "put the directory that the symbolic link {} points to in the link's place",
            seen(link)
        ),
        UnusableReason::Blocked(entries) => format!(
            "give yourself read and write access to {} in the workspace's directory",
            crate::question::listed(entries)
        ),
        UnusableReason::ManifestLinked(manifest) => format!(
            "put a copy of the workspace manifest {} in its place, which has no other link",
            seen(manifest)
        ),
        UnusableReason::AddUnfinished | UnusableReason::Unexpected(_) | _ => {
            format!("repair the checkout {at} with git")
        }
    }
}
