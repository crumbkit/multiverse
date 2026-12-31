//! The workspaces of one store: their settings, and the reads that find
//! one.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::backend::Backend;
use crate::disposable::PathGlob;
use crate::error::Error;
use crate::git::{FETCH_DEADLINE, InnerRepository, LOCAL_DEADLINE};
use crate::host::Host;
use crate::name::WorkspaceName;
use crate::record::{HostData, Workspace};
use crate::store::{Records, Store};

mod add;
mod address;
#[cfg(test)]
mod agents_tests;
mod clone;
mod clone_removal;
#[cfg(test)]
mod clone_tests;
mod committed;
mod concealed_work;
mod create;
mod disposable_set;
mod existing;
mod fetching;
#[cfg(test)]
mod fetching_tests;
#[cfg(test)]
mod hidden_repository_tests;
#[cfg(test)]
mod hidden_work_tests;
#[cfg(test)]
mod host_tests;
#[cfg(test)]
mod kept_git_directory_tests;
mod leftover;
mod listing;
mod make;
mod manifest_source;
#[cfg(test)]
mod multi_tests;
mod outcome;
mod plan_removal;
mod provider;
mod read_source;
mod removal;
mod remove;
mod repo;
mod resume;
mod sorted;
mod source;
mod start;
#[cfg(test)]
mod start_tests;
#[cfg(test)]
pub(crate) mod tests;
mod together;
mod undo;
mod untracked;
#[cfg(test)]
mod untracked_repository_tests;

pub(crate) use clone::CloneStart;
pub use committed::{CommittedFile, CommittedRepos};
pub use create::CreateOptions;
pub use disposable_set::DISPOSABLE;
pub use existing::{Start, StartRefusal, StartRefused};
pub use outcome::{AddOutcome, NewOutcome};
pub use removal::{
    Allow, ApartCommits, BranchFate, CheckoutRemoval, Fate, Removal, RemovalKind, RemovalOutcome,
    RemovalPlan,
};
pub(crate) use remove::{beside, delete_directory};
pub use repo::{Repo, folder_name};
pub use source::RepoSource;
pub(crate) use start::default_branch;
pub(crate) use together::together;
pub(crate) use undo::MadeSoFar;

/// Whether an operation changes anything.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// The operation makes its changes.
    Change,
    /// The operation reports what it would change, and changes nothing.
    DryRun,
}

/// The workspaces whose records one store keeps and whose checkouts one backend makes.
///
/// A workspace lives in a directory below a root directory that the caller
/// passes to [`Workspaces::create`]. A workspace named `reading-list` of the repository `app` lives at
/// `<root>/reading-list`. That directory holds the workspace's `AGENTS.md`
/// and the checkout `<root>/reading-list/app`, so git never sees the
/// `AGENTS.md`, and a later workspace can hold one checkout for each of
/// several repositories beside it.
#[derive(Debug)]
pub struct Workspaces<B> {
    /// The store of workspace records.
    pub(crate) store: Store,
    /// The backend that makes and removes checkouts.
    pub(crate) backend: B,
    /// The globs of disposable paths that the person declares, which
    /// extend the built-in [`DISPOSABLE`] set and each repository's own
    /// globs in every checkout.
    pub(crate) disposable: Vec<PathGlob>,
    /// The directory of the bare mirrors that the clones borrow objects
    /// from, or `None`, in which case [`Workspaces::create`] makes git
    /// worktrees of the person's repository as mxv did before clones.
    pub(crate) mirrors: Option<PathBuf>,
    /// How long [`Workspaces::create`] waits for the lock of a mirror that
    /// another command fetches, which is [`MIRROR_WAIT`] outside the tests.
    pub(crate) mirror_wait: Duration,
    /// What an archive or a restore calls after each stage, which does
    /// nothing outside the tests.
    pub(crate) checkpoint: fn(&str) -> Result<(), Error>,
    /// What [`Workspaces::create`] calls, with the mirror and how long it
    /// waits, when another command holds the lock of a mirror, so a person
    /// at a terminal learns why the command pauses.
    pub(crate) mirror_notice: Option<fn(&Path, Duration)>,
    /// The submodules and linked worktrees of other checkouts that checkouts are
    /// made from.
    pub(crate) inner: Vec<InnerRepository>,
    /// The host whose names the workspaces write: its manifest file, its
    /// `AGENTS.md` text, its aside suffix and its git references.
    pub(crate) host: Host,
}

/// How long `create` waits for another command to finish with a mirror: a
/// whole fetch, and the local work that the lock covers too, which is a clone
/// without files and up to 10 seconds in which that command ends its listing
/// of the origin.
pub const MIRROR_WAIT: Duration = FETCH_DEADLINE.saturating_add(LOCAL_DEADLINE);

/// Whether something is at `path`, without following a symbolic link.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Entry {
    /// Nothing is at the path.
    Absent,
    /// A symbolic link is at the path.
    Link,
    /// A file or a directory is at the path.
    Present,
}

impl Entry {
    /// Returns what is at `path`.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Inaccessible`] when mxv cannot tell, such as when a
    /// parent directory cannot be searched, so nothing treats the path as
    /// present or absent by guess.
    pub(crate) fn at(path: &Path) -> Result<Self, Error> {
        match fs::symlink_metadata(path) {
            Ok(metadata) if metadata.file_type().is_symlink() => Ok(Self::Link),
            Ok(_) => Ok(Self::Present),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Self::Absent),
            Err(source) => Err(Error::Inaccessible {
                path: path.to_path_buf(),
                source,
            }),
        }
    }
}

impl<B: Backend> Workspaces<B> {
    /// Returns the workspaces with their records in `store` and their
    /// checkouts made by `backend`.
    #[must_use]
    pub const fn new(store: Store, backend: B) -> Self {
        Self {
            store,
            backend,
            disposable: Vec::new(),
            mirrors: None,
            mirror_wait: MIRROR_WAIT,
            checkpoint: crate::archive::no_checkpoint,
            mirror_notice: None,
            inner: Vec::new(),
            host: Host::mxv(),
        }
    }

    /// Returns the workspaces with `host`'s names: a new workspace reads
    /// `host`'s manifest file and gets `host`'s `AGENTS.md` text, a removal
    /// moves a clone aside under `host`'s suffix, and the copies of a
    /// clone's mirror lie below `refs/<host>/origin/`. The store's records
    /// read with `host`'s names, as [`Store::with_host`] says. Without it
    /// the workspaces use [`Host::mxv`].
    #[must_use]
    pub fn with_host(mut self, host: Host) -> Self {
        self.store = self.store.with_host(&host);
        self.host = host;
        self
    }

    /// Refuses `archives` when its host is not the workspaces' host, so an
    /// archive's references, folders and commits are written and read
    /// under one host's names. Each method that takes an [`Archives`]
    /// calls it first, before it reads or writes anything.
    pub(crate) fn same_host(&self, archives: &crate::archive::Archives) -> Result<(), Error> {
        if archives.host().name() == self.host.name() {
            Ok(())
        } else {
            Err(Error::HostMismatch {
                workspaces: self.host.name().clone(),
                archives: archives.host().name().clone(),
            })
        }
    }

    /// Refuses `workspace` with [`Error::OtherHost`] when another host
    /// profile than the workspaces' host owns it, as its
    /// [`Workspace::host`] says. A workspace that no host claims passes.
    pub(crate) fn check_owner(&self, workspace: &Workspace) -> Result<(), Error> {
        match workspace.owner() {
            Some(owner) if owner != self.host.name() => Err(Error::OtherHost {
                workspace: workspace.name.clone(),
                owner: owner.clone(),
            }),
            _ => Ok(()),
        }
    }

    /// Refuses `data` for the workspace `name` with [`Error::OtherHost`]
    /// when it names another profile than the workspaces' host, and with
    /// [`Error::HostDataTooLarge`] when it passes its limits.
    fn check_host_data(&self, name: &WorkspaceName, data: &HostData) -> Result<(), Error> {
        if data.profile != *self.host.name() {
            return Err(Error::OtherHost {
                workspace: name.clone(),
                owner: data.profile.clone(),
            });
        }
        data.check(name)
    }

    /// Replaces the host data of the workspace `name` with `data`, and
    /// returns the record as written. The record is written at
    /// [`HOST_RECORD_VERSION`](crate::HOST_RECORD_VERSION), which
    /// multiverse 0.6.0 and older refuse to read, so they never rewrite it
    /// without the data. The caller holds the workspace's lock.
    ///
    /// # Errors
    ///
    /// Returns [`Error::RecordMissing`] when no workspace has the name,
    /// [`Error::OtherHost`] when another host owns the workspace or `data`
    /// names another profile than the workspaces' host, and
    /// [`Error::HostDataTooLarge`] when `data` passes its limits, each
    /// before anything is written, and the errors of [`Store::update`].
    pub fn set_host_data(&self, name: &WorkspaceName, data: HostData) -> Result<Workspace, Error> {
        let Some(mut workspace) = self.store.read(name)? else {
            return Err(Error::RecordMissing { name: name.clone() });
        };
        self.check_owner(&workspace)?;
        self.check_host_data(name, &data)?;
        workspace.host = Some(data);
        self.store.update(&mut workspace)?;
        Ok(workspace)
    }

    /// Returns the workspaces with `dir` as the directory of the bare
    /// mirrors, so [`Workspaces::create`] makes each checkout a clone of a
    /// mirror there, with a `.git` of its own.
    #[must_use]
    pub fn with_mirrors(mut self, dir: PathBuf) -> Self {
        self.mirrors = Some(dir);
        self
    }

    /// Reads `inner` through the git directory that its checkout keeps, whenever a
    /// checkout is made from the repository in its folder.
    pub fn read_through(&mut self, inner: InnerRepository) {
        self.inner.push(inner);
    }

    /// Returns the workspaces with `notice`, which [`Workspaces::create`]
    /// calls once, with the mirror's directory and how long it will wait,
    /// before it waits for another command to release the lock of a
    /// mirror.
    #[must_use]
    pub fn with_mirror_notice(mut self, notice: fn(&Path, Duration)) -> Self {
        self.mirror_notice = Some(notice);
        self
    }

    /// Returns the workspaces with `globs`, the globs of disposable paths
    /// that the person declares, added to the built-in [`DISPOSABLE`] set
    /// and to each repository's own globs.
    #[must_use]
    pub fn with_disposable(mut self, globs: Vec<PathGlob>) -> Self {
        self.disposable = globs;
        self
    }

    /// Returns every workspace, in name order, and a problem for each
    /// record that cannot be read.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Store::list`].
    pub fn list(&self) -> Result<Records, Error> {
        self.store.list()
    }

    /// Returns the workspace named `name`, or `None`.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Store::read`].
    pub fn find(&self, name: &WorkspaceName) -> Result<Option<Workspace>, Error> {
        self.store.read(name)
    }

    /// Returns the top-level directory of the repository of `repo` and the
    /// folder that its checkout gets: the one that `repo` gives, or else
    /// the repository's name. For an origin, the directory is its mirror,
    /// which has no working tree, and the folder defaults to the last
    /// component of the origin's path.
    ///
    /// # Errors
    ///
    /// Returns [`Error::RepositoryNotFound`] for a path that is not in a
    /// git repository.
    pub fn resolve(&self, repo: &Repo) -> Result<(PathBuf, String), Error> {
        let found = self.found(repo)?;
        let folder = Self::folder_of(repo, &found);
        Ok((found.source().to_path_buf(), folder))
    }
}
