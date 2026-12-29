//! Creates a workspace: checks that nothing is in its way, takes its name
//! with its record, and has its checkouts made.

use std::ops::ControlFlow;
use std::path::Path;

use super::make::Making;
use super::repo::{Found, Placed, folder_name, folder_taken};
use super::together::together;
use super::undo::MadeSoFar;
use super::{Entry, Mode, NewOutcome, Repo, Workspaces};
use crate::backend::Backend;
use crate::error::Error;
use crate::manifest::ManifestCopy;
use crate::name::WorkspaceName;
use crate::record::{self, Checkout, HostData, Workspace};
use crate::store::Created;

/// What [`Workspaces::create_with`] writes besides the checkouts.
#[derive(Clone, Debug, Default)]
#[non_exhaustive]
pub struct CreateOptions<'a> {
    /// The workspace manifest, as
    /// [`Workspaces::create_with_manifest`] takes it, or `None`.
    pub manifest: Option<&'a ManifestCopy>,
    /// The data of the host that owns the workspace, or `None`.
    pub host: Option<HostData>,
}

impl<'a> CreateOptions<'a> {
    /// Returns the options with `manifest` and `host`.
    #[must_use]
    pub const fn new(manifest: Option<&'a ManifestCopy>, host: Option<HostData>) -> Self {
        Self { manifest, host }
    }
}

impl<B: Backend> Workspaces<B> {
    /// Creates the workspace `name` in the directory `<root>/<name>`, with
    /// one checkout of the repository at `repository`, on a new branch
    /// `name` from the freshly fetched default branch of `origin`.
    ///
    /// With [`Workspaces::with_mirrors`], the checkout is a clone. `create`
    /// takes the lock of the origin's mirror, makes the mirror when it does
    /// not exist, fetches it from the origin, and clones it with
    /// `--shared`, all under the lock, and then sets the clone's `origin`
    /// to the origin itself and checks out the branch. The default branch
    /// is the one that the person's repository names as `origin/HEAD`, and
    /// the person's repository is only read. Without mirrors, the checkout
    /// is a git worktree of the person's repository, as mxv made them
    /// before clones. [`Workspaces::create_repos`] says how several
    /// repositories are fetched.
    ///
    /// It writes the record before it makes the checkout, so a run that
    /// stops partway leaves a record that [`Workspaces::remove`] can clean
    /// up, and a failed checkout deletes the record and the directory
    /// again. A dry run reads the default branch that the repository last
    /// fetched, and fetches nothing.
    ///
    /// # Errors
    ///
    /// Returns [`Error::RepositoryNotFound`] or [`Error::NoOrigin`] for a
    /// path that is not a repository with an `origin`, the failures of the
    /// fetch and the checkout, [`Error::MirrorBusy`] when another command
    /// holds the mirror's lock for longer than [`MIRROR_WAIT`],
    /// [`Error::MirrorFetchFailed`] when the mirror's fetch fails,
    /// [`Error::SshRefused`] when ssh refuses that fetch, and
    /// [`Error::Unwritable`] when a directory, the record or `AGENTS.md`
    /// cannot be written.
    ///
    /// [`MIRROR_WAIT`]: crate::MIRROR_WAIT
    pub fn create(
        &self,
        root: &Path,
        name: &WorkspaceName,
        repository: &Path,
        mode: Mode,
    ) -> Result<NewOutcome, Error> {
        self.create_with_manifest(root, name, repository, mode, None)
    }

    /// Creates the workspace as [`Workspaces::create`] does, and writes
    /// `manifest`, when it is given, as the workspace manifest
    /// [`Workspace::manifest_file`], beside `AGENTS.md`. A failure after
    /// the manifest was written deletes it with the rest of the workspace.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Workspaces::create`], and
    /// [`Error::Unwritable`] when the manifest cannot be written.
    pub fn create_with_manifest(
        &self,
        root: &Path,
        name: &WorkspaceName,
        repository: &Path,
        mode: Mode,
        manifest: Option<&ManifestCopy>,
    ) -> Result<NewOutcome, Error> {
        self.create_repos(root, name, &[Repo::new(repository)], mode, manifest)
    }

    /// Creates the workspace `name` as [`Workspaces::create_with_manifest`]
    /// does, with one checkout of each of `repos`, in the order given. Each
    /// checkout lives in `<root>/<name>/<folder>`, where the folder is the
    /// repository's name or the one that [`Repo::folder`] gives, and each
    /// is on a new branch `name`, or on the branch of its origin that
    /// [`Repo::start`] names. A failure of any checkout deletes every
    /// checkout that the run made.
    ///
    /// A run finds each branch to start on before it writes the record, and
    /// returns [`NewOutcome::StartRefused`] for the first one that it
    /// refuses. A mirror that it fetched by then stays. It contacts up to four
    /// different origins at the same time, and makes the checkouts one after
    /// another. When several origins fail, it returns the failure of the first
    /// one given, once every contact in progress has ended.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Workspaces::create`].
    pub fn create_repos(
        &self,
        root: &Path,
        name: &WorkspaceName,
        repos: &[Repo],
        mode: Mode,
        manifest: Option<&ManifestCopy>,
    ) -> Result<NewOutcome, Error> {
        let options = CreateOptions {
            manifest,
            host: None,
        };
        self.create_with(root, name, repos, mode, options)
    }

    /// Creates the workspace `name` as [`Workspaces::create_repos`] does,
    /// with the workspace manifest and the host data that `options` give.
    /// The record holds the host data from its first write.
    ///
    /// # Errors
    ///
    /// Returns [`Error::OtherHost`] when the host data names another
    /// profile than the workspaces' host, and [`Error::HostDataTooLarge`]
    /// when it passes its limits, both before anything is written, and the
    /// errors of [`Workspaces::create`].
    pub fn create_with(
        &self,
        root: &Path,
        name: &WorkspaceName,
        repos: &[Repo],
        mode: Mode,
        options: CreateOptions<'_>,
    ) -> Result<NewOutcome, Error> {
        let CreateOptions { manifest, host } = options;
        if let Some(data) = &host {
            self.check_host_data(name, data)?;
        }
        if let Some(existing) = self.store.read(name)? {
            return Ok(NewOutcome::NameTaken(existing));
        }
        let path = root.join(name.as_str());
        let mut placed: Vec<Placed> = Vec::new();
        for (index, repo) in repos.iter().enumerate() {
            let repository = self.found(repo)?;
            let folder = Self::folder_of(repo, &repository);
            // A workspace of one repository gives its checkout's names no
            // prefix, so any repository's name works there.
            if repos.len() > 1
                && let Err(reason) = folder_name(&folder)
            {
                return Ok(NewOutcome::BadFolder {
                    index,
                    folder,
                    repository: repository.shown(),
                    reason,
                });
            }
            if folder_taken(
                &folder,
                placed
                    .iter()
                    .map(|other| other.folder.as_str())
                    .chain([self.host.manifest_file()]),
            ) {
                return Ok(NewOutcome::FolderTaken {
                    index,
                    folder,
                    repository: repository.shown(),
                });
            }
            placed.push(Placed {
                found: repository,
                chosen_by: repo.chosen_by,
                folder,
                start: repo.start.clone(),
            });
        }
        if Entry::at(&path)? != Entry::Absent {
            return Ok(NewOutcome::PathTaken(path));
        }
        // A clone's branch lives in the clone, and a branch of the same
        // name in the person's repository would still be confusing once
        // either is pushed, so both kinds refuse it. An origin has no
        // repository of the person's to hold one. A clone that starts on an
        // existing branch makes no branch of the workspace's name, and the
        // person often has that existing branch in their repository.
        for placed in placed.iter().filter(|placed| placed.start.is_none()) {
            let Found::Repository(repository) = &placed.found else {
                continue;
            };
            if self
                .backend
                .branch_tip(&repository.root, name.as_str())?
                .is_some()
            {
                return Ok(NewOutcome::BranchTaken {
                    repository: repository.root.clone(),
                    branch: name.to_string(),
                });
            }
        }
        if let Some(mirrors) = &self.mirrors {
            let options = CreateOptions { manifest, host };
            return self.create_clone(root, name, &placed, mirrors, mode, options);
        }
        if let Some(refused) = self.start_without_mirrors(&placed)? {
            return Ok(NewOutcome::StartRefused(refused));
        }
        let mut checkouts = Vec::new();
        for Placed { found, folder, .. } in &placed {
            // An origin is refused before this, because `found` reads one
            // only with mirrors.
            let Found::Repository(repository) = found else {
                return Err(Error::RepositoryNotFound {
                    path: found.shown(),
                });
            };
            if mode == Mode::Change {
                self.backend.fetch(&repository.root)?;
            }
            let base = self.backend.base(&repository.root)?;
            checkouts.push(Checkout::new(
                folder.clone(),
                &repository.root,
                path.join(folder),
                name.to_string(),
                base,
                record::Made::Worktree,
            ));
        }
        let mut workspace = Workspace::new(name.clone(), path, checkouts)
            .of_worktrees()
            .with_host(&self.host);
        workspace.host = host;
        workspace.raise_version();
        let mut workspace = match self.claim(workspace, mode)? {
            ControlFlow::Continue(workspace) => workspace,
            ControlFlow::Break(outcome) => return Ok(outcome),
        };
        let mut made = MadeSoFar::default();
        match self.make(root, &mut workspace, manifest, &mut made) {
            Ok(Making::Done) => Ok(NewOutcome::Created(workspace)),
            Ok(Making::BranchTaken { repository, branch }) => {
                self.undo(&workspace, &made);
                Ok(NewOutcome::BranchTaken { repository, branch })
            }
            Err(error) => {
                self.undo(&workspace, &made);
                Err(error)
            }
        }
    }

    /// Creates the workspace `name` of [`Workspaces::create_repos`] with a
    /// clone of the mirror below `mirrors` of each repository's origin.
    fn create_clone(
        &self,
        root: &Path,
        name: &WorkspaceName,
        placed: &[Placed],
        mirrors: &Path,
        mode: Mode,
        options: CreateOptions<'_>,
    ) -> Result<NewOutcome, Error> {
        let CreateOptions { manifest, host } = options;
        let path = root.join(name.as_str());
        let mut checkouts = Vec::new();
        let mut urls = Vec::new();
        // Every branch to start on is checked before the record is written,
        // so a refused one leaves no workspace. Different origins are asked
        // at the same time, and the first refusal or failure in the order
        // given ends the creation.
        let planned = together(
            placed.len(),
            &self.by_mirror(placed, mirrors),
            |index| {
                let one = (index, placed.get(index)?);
                Some(self.planned_clone((name, &path), one, mirrors, mode))
            },
            |planned| !matches!(planned, Some(Ok(Ok(_)))),
        );
        for planned in planned.into_iter().flatten().flatten() {
            let (checkout, fetch) = match planned? {
                Ok(planned) => planned,
                Err(refused) => return Ok(NewOutcome::StartRefused(refused)),
            };
            checkouts.push(checkout);
            urls.push(fetch);
        }
        let mut workspace = Workspace::new(name.clone(), path, checkouts).with_host(&self.host);
        workspace.host = host;
        workspace.raise_version();
        let mut workspace = match self.claim(workspace, mode)? {
            ControlFlow::Continue(workspace) => workspace,
            ControlFlow::Break(outcome) => return Ok(outcome),
        };
        let mut made = MadeSoFar::default();
        match self.make_clones(root, &mut workspace, &urls, manifest, &mut made) {
            Ok(Ok(())) => Ok(NewOutcome::Created(workspace)),
            Ok(Err(refused)) => {
                self.undo(&workspace, &made);
                Ok(NewOutcome::ManifestRefused(refused))
            }
            Err(error) => {
                self.undo(&workspace, &made);
                Err(error)
            }
        }
    }

    /// Takes the name of `workspace` by writing its record, and returns the
    /// workspace for the caller to make. It breaks with the outcome of the
    /// creation instead on a dry run, which writes nothing, and when a
    /// record has held the name since the caller looked.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Store::create`](crate::Store::create) and
    /// [`Store::read`](crate::Store::read).
    pub(super) fn claim(
        &self,
        mut workspace: Workspace,
        mode: Mode,
    ) -> Result<ControlFlow<NewOutcome, Workspace>, Error> {
        if mode == Mode::DryRun {
            return Ok(ControlFlow::Break(NewOutcome::Planned(workspace)));
        }
        if self.store.create(&mut workspace)? == Created::Taken {
            let holder = self.store.read(&workspace.name)?;
            return Ok(ControlFlow::Break(holder.map_or(
                NewOutcome::PathTaken(workspace.path),
                NewOutcome::NameTaken,
            )));
        }
        Ok(ControlFlow::Continue(workspace))
    }
}
