//! The command that archive, restore or removal of an archive refused, and
//! the failure that it gets. The step of a refusal repeats what the caller
//! gave, and every condition here is the library's own, so a step that mxv
//! prints is one that mxv takes.

use std::path::{Path, PathBuf};

use multiverse::health::{Rebuilt, rebuilt};
use multiverse::{Archive, ArchiveRefusal, Checkout, UnusableReason, Workspace, WorkspaceName};

use super::{ArchiveFailure, NameHolder, Occupant, PinHolder, Repair};
use crate::archive::archives;
use crate::environment::Environment;
use crate::failures::{MxvFailure, add};
use crate::question::seen;
use crate::verbs::configured;

mod given;
mod restore;
#[cfg(test)]
pub(crate) mod tests;

pub(crate) use given::Given;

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

    /// Returns the live workspace record of this name, when it can be read.
    fn live(&self) -> Option<Workspace> {
        let store = multiverse::Store::new(self.environment.records().ok()?);
        store.read(self.name).ok().flatten()
    }

    /// Returns the archive record of this name, when it can be read.
    fn archive(&self) -> Option<Archive> {
        archives(self.environment)
            .ok()?
            .read(self.name)
            .ok()
            .flatten()
    }

    /// Returns what holds the name of a refused restore when a live record
    /// exists.
    pub(super) fn occupant(&self) -> Occupant {
        let Some(workspace) = self.live() else {
            return Occupant::Workspace;
        };
        let Some(archive) = self.archive() else {
            return Occupant::Workspace;
        };
        match rebuilt(&archive, &workspace) {
            Rebuilt::Partly => Occupant::Partly(first_gone(&workspace)),
            Rebuilt::Whole | Rebuilt::Unrelated => Occupant::Workspace,
        }
    }

    /// Returns what held the commit of `folder` in the archive.
    pub(super) fn pin_holder(&self, folder: &str) -> PinHolder {
        let Some(archive) = self.archive() else {
            return PinHolder::Mirror(PathBuf::from(folder));
        };
        let Some(checkout) = archive
            .checkouts
            .iter()
            .find(|checkout| checkout.folder == folder)
        else {
            return PinHolder::Mirror(PathBuf::from(folder));
        };
        PinHolder::Mirror(checkout.mirror.clone())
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
                holder: name_holder(&archive, self.live().as_ref()),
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
            ArchiveRefusal::RecordTooLarge {
                bytes,
                most,
                largest,
            } => ArchiveFailure::RecordTooLarge {
                name,
                bytes,
                most,
                largest,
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
            return vec![Repair::Resume(*resume)];
        }
        let path = self
            .checkout(folder)
            .map_or_else(|| PathBuf::from(folder), |checkout| checkout.path);
        if *reason == UnusableReason::NotListed {
            return vec![Repair::Hand(linked_clone(&path))];
        }
        vec![Repair::Hand(by_hand(&path, reason))]
    }
}

/// Returns how `archive` relates to `live`, the workspace of the same name.
fn name_holder(archive: &Archive, live: Option<&Workspace>) -> NameHolder {
    let Some(live) = live else {
        return NameHolder::Older;
    };
    match rebuilt(archive, live) {
        Rebuilt::Whole => NameHolder::Rebuilt,
        Rebuilt::Partly => NameHolder::Partly(first_gone(live)),
        Rebuilt::Unrelated => NameHolder::Older,
    }
}

/// Returns the first missing directory of `workspace`.
fn first_gone(workspace: &Workspace) -> PathBuf {
    if !workspace.path.is_dir() {
        return workspace.path.clone();
    }
    workspace
        .checkouts
        .iter()
        .find(|checkout| !checkout.path.is_dir())
        .map_or_else(|| workspace.path.clone(), |checkout| checkout.path.clone())
}

/// Returns the repair of the clone at `path`, whose `.git` is no directory,
/// as when its git directory is somewhere else.
fn linked_clone(path: &Path) -> String {
    format!(
        "put the .git directory of the clone {} back in it, because its .git is no directory, and an archive reads only a clone that holds its repository itself",
        seen(path)
    )
}

/// Returns the repair by hand of the checkout at `path`, which an archive
/// cannot read for `reason`.
fn by_hand(path: &Path, reason: &UnusableReason) -> String {
    let at = seen(path);
    match reason {
        UnusableReason::DirectoryGone => format!("put the directory {at} back"),
        UnusableReason::GitGone => {
            format!("put the .git of the checkout {at} back, which is gone")
        }
        UnusableReason::GitUnreadable => format!(
            "put the .git of the checkout {at} back as it was, because it is there and git cannot read a repository through it"
        ),
        UnusableReason::NotListed => linked_clone(path),
        UnusableReason::NoCommit => format!(
            "give the checkout {at} a commit, because its HEAD names none: commit to its branch, or save its files and switch it to a branch that holds a commit"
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
