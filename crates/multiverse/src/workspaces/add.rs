//! Adds a checkout to a workspace, or resumes an `add` that stopped.

use std::fs;

use super::leftover::Leftover;
use super::remove::delete_clone;
use super::repo::{Found, Placed, folder_name, folder_taken, prefix_usable};
use super::start::Fetch;
use super::{AddOutcome, Entry, Mode, Repo, Workspaces};
use crate::backend::Backend;
use crate::error::Error;
use crate::lookup::{checkout_prefix, prefixed};
use crate::manifest::{Manifest, ManifestError};
use crate::name::WorkspaceName;
use crate::record::{Workspace, WorkspaceKind, WorkspaceState};
use crate::store;

impl<B: Backend> Workspaces<B> {
    /// Adds a checkout of `repo` to the workspace `name`, as a clone of the
    /// mirror of its origin on the branch `name`, or on the branch of the
    /// origin that [`Repo::start`] names, in the folder
    /// `<workspace>/<folder>`, and writes `AGENTS.md` and the record again.
    /// It returns [`AddOutcome::StartRefused`] for a branch that it cannot
    /// start on, before it writes the record.
    ///
    /// `manifest`, when it is given, is the text of the workspace manifest
    /// that the workspace reads once it has the new checkout, with its
    /// paths relative to the workspace's directory. A workspace that has
    /// one checkout and a workspace manifest needs it, because that
    /// manifest's paths are relative to the checkout, and `add` returns
    /// [`AddOutcome::ManifestNeeded`] without it. After the clone, `add`
    /// reads the merged manifest that the workspace would read, and returns
    /// [`AddOutcome::ManifestRefused`] when it fails. Only then does it
    /// write `manifest` to the workspace manifest's path.
    ///
    /// The workspace keeps each host port whose name the merged manifest
    /// declares. When the workspace had one checkout, a port of that
    /// checkout's `mxv.toml` moves to its prefixed name, and every other
    /// port is released, so no port stays held under a name that nothing
    /// declares.
    ///
    /// It writes the record with the new checkout, without a commit, before
    /// it clones, so a run that stops partway leaves a record that names
    /// the unfinished checkout. The same `add` resumes it: it clones
    /// afresh in place of a partial clone, keeps a clone that reached the
    /// checkout's branch, and returns [`AddOutcome::ResumeBlocked`] for a
    /// directory that holds work. Any other `add` returns
    /// [`AddOutcome::Incomplete`]. A failure deletes the new clone and
    /// writes the record, `AGENTS.md` and the workspace manifest as they
    /// were. The caller makes sure that none of the workspace's processes
    /// run, because the names of its units change.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Workspaces::create`].
    pub fn add(
        &self,
        name: &WorkspaceName,
        repo: &Repo,
        mode: Mode,
        manifest: Option<&str>,
    ) -> Result<AddOutcome, Error> {
        let Some(mut workspace) = self.store.read(name)? else {
            return Ok(AddOutcome::NotFound);
        };
        if workspace.state() == WorkspaceState::Creating {
            return Ok(AddOutcome::Creating(workspace));
        }
        let Some(mirrors) = self
            .mirrors
            .as_ref()
            .filter(|_| workspace.kind == WorkspaceKind::Clone)
        else {
            return Ok(AddOutcome::Worktrees(workspace));
        };
        let repository = self.found(repo)?;
        let folder = Self::folder_of(repo, &repository);
        if let Err(reason) = folder_name(&folder) {
            return Ok(AddOutcome::BadFolder {
                folder,
                repository: repository.shown(),
                reason,
            });
        }
        let unfinished = workspace
            .unfinished_checkout()
            .map(|checkout| (checkout.name.clone(), checkout.source.clone()));
        let resumed = match unfinished {
            Some((unfinished, source)) => {
                if unfinished != folder || source != repository.source() {
                    return Ok(AddOutcome::Incomplete {
                        folder: unfinished,
                        repository: source,
                        workspace,
                    });
                }
                workspace.leave_out_unfinished(&folder);
                true
            }
            None => false,
        };
        let taken = folder_taken(
            &folder,
            workspace
                .checkouts
                .iter()
                .map(|checkout| checkout.name.as_str())
                .chain([self.host.manifest_file()]),
        ) || (!resumed && Entry::at(&workspace.path.join(&folder))? != Entry::Absent);
        if taken {
            return Ok(AddOutcome::FolderTaken {
                workspace,
                folder,
                repository: repository.shown(),
            });
        }
        if repo.start.is_none()
            && let Found::Repository(repository) = &repository
            && self
                .backend
                .branch_tip(&repository.root, name.as_str())?
                .is_some()
        {
            return Ok(AddOutcome::BranchTaken {
                repository: repository.root.clone(),
                branch: name.to_string(),
            });
        }
        // The folder of a workspace's one checkout gains its use as a
        // prefix only now, and `new` with one repository never checked it.
        if !workspace.has_several_checkouts()
            && let Some(first) = workspace.checkouts.first()
            && let Err(reason) = prefix_usable(&first.name)
        {
            return Ok(AddOutcome::ExistingFolderInvalid {
                folder: first.name.clone(),
                reason,
                workspace,
            });
        }
        if manifest.is_none()
            && let Some(first) = workspace.checkout_that_needs_manifest()
        {
            return Ok(AddOutcome::ManifestNeeded {
                manifest: workspace.manifest_file(),
                folder: first.name.clone(),
                workspace,
            });
        }
        let before = workspace.clone();
        let placed = Placed {
            found: repository,
            folder,
            start: repo.start.clone(),
        };
        let planned = self.planned_clone((name, &workspace.path), (0, &placed), mirrors, mode)?;
        let (checkout, fetch) = match planned {
            Ok(planned) => planned,
            Err(refused) => return Ok(AddOutcome::StartRefused(refused)),
        };
        let leftover = if resumed {
            let mut with = workspace.clone();
            with.checkouts.push(checkout.clone());
            self.leftover(&with, &checkout, Some(fetch.tracks))?
        } else {
            Leftover::Absent
        };
        if let Leftover::Kept(reason) = leftover {
            let path = checkout.path.clone();
            workspace.checkouts.push(checkout);
            return Ok(AddOutcome::ResumeBlocked {
                workspace,
                path,
                reason,
            });
        }
        workspace.checkouts.push(checkout);
        if mode == Mode::DryRun {
            return Ok(AddOutcome::Planned(workspace));
        }
        self.store.update(&mut workspace)?;
        let finished = matches!(leftover, Leftover::Finished(_));
        let made = self.finish_add(&mut workspace, &before, leftover, &fetch, manifest);
        match made {
            Ok(Ok(())) => Ok(AddOutcome::Added(workspace)),
            Ok(Err(refused)) => match self.undo_add(&workspace, before, finished) {
                None => Ok(AddOutcome::ManifestRefused(refused)),
                Some(work) => {
                    let path = workspace
                        .checkouts
                        .last()
                        .map(|checkout| checkout.path.clone())
                        .unwrap_or_default();
                    Ok(AddOutcome::ResumeBlocked {
                        workspace,
                        path,
                        reason: format!(
                            "the merged manifest fails ({refused}), and {work}, so mxv kept the clone and the record that names it unfinished"
                        ),
                    })
                }
            },
            Err(error) => {
                self.undo_add(&workspace, before, finished);
                Err(error)
            }
        }
    }

    /// Makes the new checkout of `workspace`, its last, from `leftover`,
    /// checks the merged manifest with `manifest`, and writes the workspace
    /// manifest, `AGENTS.md` and the record. `before` is the record without
    /// the new checkout. It returns the merged manifest's error when the
    /// merged manifest fails, having written nothing.
    fn finish_add(
        &self,
        workspace: &mut Workspace,
        before: &Workspace,
        leftover: Leftover,
        fetch: &Fetch,
        manifest: Option<&str>,
    ) -> Result<Result<(), ManifestError>, Error> {
        let Some(checkout) = workspace.checkouts.last_mut() else {
            return Ok(Ok(()));
        };
        match leftover {
            Leftover::Finished(commit) => checkout.commit = Some(commit),
            Leftover::Debris => {
                delete_clone(&checkout.path, &self.host)?;
                self.make_clone(checkout, fetch, &mut 0)?;
            }
            Leftover::Absent | Leftover::Kept(_) => self.make_clone(checkout, fetch, &mut 0)?,
        }
        let merged = match manifest {
            Some(text) => workspace.merged_manifest_with(text).map(Some),
            None => workspace.manifest(),
        };
        let merged = match merged {
            Ok(merged) => merged,
            Err(refused) => return Ok(Err(refused)),
        };
        workspace.ports = ports_after_add(before, merged.as_ref());
        self.write_agents(workspace)?;
        // A workspace made before mxv wrote markers gains one here. The
        // undo of a failed `add` keeps it, because the workspace stays.
        crate::marker::ensure(&workspace.path)?;
        let path = workspace.manifest_file();
        let previous = manifest.map(|_| store::read(&path).ok());
        if let Some(text) = manifest {
            store::replace_file(&path, text.as_bytes())?;
        }
        if let Err(error) = self.store.update(workspace) {
            match previous {
                Some(Some(bytes)) => {
                    let _ = store::replace_file(&path, &bytes);
                }
                Some(None) => {
                    let _ = fs::remove_file(&path);
                }
                None => {}
            }
            return Err(error);
        }
        Ok(Ok(()))
    }

    /// Undoes an `add` that failed after it wrote the record with the new
    /// checkout of `workspace`: it writes `AGENTS.md` as `before` had it,
    /// deletes the new clone, and writes the record as `before`, so no
    /// unfinished checkout is left behind. A clone that an earlier run
    /// finished is kept when it holds work, as [`Workspaces::work_in`]
    /// finds it, and so is the record that names it unfinished; the
    /// returned sentence says what the clone holds. A clone that cannot be
    /// deleted also keeps the record that names it.
    fn undo_add(&self, workspace: &Workspace, before: Workspace, finished: bool) -> Option<String> {
        let _ = self.write_agents(&before);
        let checkout = workspace.checkouts.last()?;
        if finished && let Some(work) = self.work_in(workspace, checkout, true) {
            return Some(work);
        }
        if delete_clone(&checkout.path, &self.host).is_ok() {
            let mut before = before;
            let _ = self.store.update(&mut before);
        }
        None
    }
}

/// Returns the host ports that a workspace holds once it gains a checkout
/// and reads `merged`, where `before` is its record without the new
/// checkout. It keeps each port whose name `merged` declares. When
/// `before` had one checkout, a port of that checkout's `mxv.toml` moves
/// to its prefixed name, when `merged` declares that name and `before`
/// holds no port under it. Every other port is released, so no port stays
/// held under a name that nothing declares. The numbers stay as they were,
/// and `mxv up` allocates a number only for a name that holds none.
fn ports_after_add(
    before: &Workspace,
    merged: Option<&Manifest>,
) -> std::collections::BTreeMap<String, u16> {
    let declared =
        |name: &str| merged.is_some_and(|merged| merged.ports.iter().any(|port| port == name));
    let prefix = (!before.has_several_checkouts())
        .then(|| before.checkouts.first())
        .flatten()
        .map(|checkout| checkout_prefix(&checkout.name));
    let mut ports = std::collections::BTreeMap::new();
    for (name, number) in &before.ports {
        if declared(name) {
            ports.insert(name.clone(), *number);
        } else if let Some(prefix) = &prefix {
            let moved = prefixed(prefix, name);
            if declared(&moved) && !before.ports.contains_key(&moved) {
                ports.insert(moved, *number);
            }
        }
    }
    ports
}
