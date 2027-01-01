//! Makes what a new workspace consists of, once the store holds its record:
//! its directory, its checkouts, its `AGENTS.md` and its marker.

use std::fs;
use std::path::{Path, PathBuf};

use super::Workspaces;
use super::manifest_source::write_manifest;
use super::start::Fetch;
use super::undo::MadeSoFar;
use crate::backend::Backend;
use crate::error::Error;
use crate::manifest::{ManifestCopy, ManifestError};
use crate::record::{Workspace, WorkspaceState};
use crate::repo_url::GitRemote;
use crate::store;

/// What an `AGENTS.md` names as the origin of a checkout that has none.
const NO_ORIGIN: &str = "(none)";

/// How [`Workspaces::make`] ended without an error.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Making {
    /// The workspace is complete.
    Done,
    /// Another process created a checkout's branch after
    /// [`Workspaces::create`] checked for it, so the run left that branch
    /// alone and stopped.
    BranchTaken {
        /// The checkout's repository.
        repository: PathBuf,
        /// The branch.
        branch: String,
    },
}

impl<B: Backend> Workspaces<B> {
    /// Makes the directory, the clones and the `AGENTS.md` of `workspace`,
    /// whose record the store already holds, and writes the record again
    /// with each checkout's commit. It notes in `made` each thing it
    /// creates. It fetches different mirrors at the same time and then makes
    /// the clones one after another, and a failed fetch ends the run when the
    /// loop reaches its checkout, so `made` counts the clones before it. For a
    /// workspace of several checkouts, it reads the merged
    /// manifest with `manifest` from the new clones before it writes
    /// `manifest`, and returns the merged manifest's error when it fails,
    /// because the names that `manifest` refers to are those of the clones
    /// as origin holds them.
    pub(super) fn make_clones(
        &self,
        root: &Path,
        workspace: &mut Workspace,
        urls: &[Fetch],
        manifest: Option<&ManifestCopy>,
        made: &mut MadeSoFar,
    ) -> Result<Result<(), ManifestError>, Error> {
        make_root(root, workspace, made)?;
        let fetched = self.fetch_together(&workspace.checkouts, urls);
        let checkouts = workspace.checkouts.iter_mut().zip(urls);
        for ((checkout, url), fetched) in checkouts.zip(fetched) {
            let mut url = url.clone();
            if let Some(fetched) = fetched {
                fetched?;
                url.done = true;
            }
            self.make_clone(checkout, &url, &mut made.clones)?;
        }
        if workspace.has_several_checkouts()
            && let Some(copy) = manifest
            && let Err(refused) = workspace.merged_manifest_with(copy.text())
        {
            return Ok(Err(refused));
        }
        made.agents = true;
        self.write_agents(workspace)?;
        self.write_marker(workspace, made)?;
        write_manifest(workspace, manifest, made)?;
        self.store.advance(workspace, WorkspaceState::Live)?;
        Ok(Ok(()))
    }

    /// Writes the marker `.deadband-workspace` in the directory of
    /// `workspace`, which the run made, and notes it in `made`, so
    /// [`Workspaces::undo`] deletes it with the directory.
    pub(crate) fn write_marker(
        &self,
        workspace: &Workspace,
        made: &mut MadeSoFar,
    ) -> Result<(), Error> {
        made.marker = true;
        crate::marker::ensure(&workspace.path)?;
        (self.checkpoint)("marker")
    }

    /// Writes the `AGENTS.md` of `workspace`, which names the origin of each
    /// checkout as the checkout's own `origin` holds it, without a user
    /// name or password.
    pub(crate) fn write_agents(&self, workspace: &Workspace) -> Result<(), Error> {
        store::replace_file(
            &workspace.agents_file(),
            self.generated_agents(workspace)?.as_bytes(),
        )
    }

    /// Returns the text of the `AGENTS.md` that mxv writes for `workspace`,
    /// from each checkout's origin as it is now.
    pub(super) fn generated_agents(&self, workspace: &Workspace) -> Result<String, Error> {
        Ok(crate::record::agents_text(
            workspace,
            &self.shown_origins(workspace)?,
        ))
    }

    /// Returns every text that this release or an earlier one writes as the
    /// `AGENTS.md` of `workspace`, from each checkout's origin as it is now,
    /// so an archive takes a file that an earlier release wrote for mxv's.
    pub(crate) fn written_agents(&self, workspace: &Workspace) -> Result<Vec<String>, Error> {
        Ok(crate::record::written_agents_texts(
            workspace,
            &self.shown_origins(workspace)?,
        ))
    }

    /// Returns the texts of [`Workspaces::written_agents`] for `stopped`, the
    /// record that an `add` that stopped left. `origin` stands for the origin
    /// of its last checkout, the unfinished one, when that clone names none.
    pub(super) fn written_agents_from(
        &self,
        stopped: &Workspace,
        origin: &GitRemote,
    ) -> Result<Vec<String>, Error> {
        let mut origins = self.shown_origins(stopped)?;
        if let Some(last) = origins.last_mut().filter(|last| *last == NO_ORIGIN) {
            *last = origin.url().to_string();
        }
        Ok(crate::record::written_agents_texts(stopped, &origins))
    }

    /// Returns the origin of each checkout of `workspace` as its `AGENTS.md`
    /// names it. A checkout without an origin, or one that is gone, is named
    /// as having none.
    fn shown_origins(&self, workspace: &Workspace) -> Result<Vec<String>, Error> {
        workspace
            .checkouts
            .iter()
            .map(|checkout| match self.backend.origin_url(&checkout.path) {
                Ok(url) => Ok(url.url().to_string()),
                Err(Error::NoOrigin { .. }) => Ok(NO_ORIGIN.to_owned()),
                Err(Error::OriginRefused { .. }) => Ok("(not shown)".to_owned()),
                Err(error) => Err(error),
            })
            .collect()
    }

    /// Makes the directory, the checkouts and the `AGENTS.md` of
    /// `workspace`, whose record the store already holds, and writes the
    /// record again with each checkout's commit. It creates each branch in
    /// one step that fails when the branch exists, and then adds the
    /// checkout on it. It notes in `made` each thing it creates.
    pub(super) fn make(
        &self,
        root: &Path,
        workspace: &mut Workspace,
        manifest: Option<&ManifestCopy>,
        made: &mut MadeSoFar,
    ) -> Result<Making, Error> {
        make_root(root, workspace, made)?;
        for checkout in &mut workspace.checkouts {
            let Some(start) =
                self.backend
                    .create_branch(&checkout.source, &checkout.branch, &checkout.base)?
            else {
                return Ok(Making::BranchTaken {
                    repository: checkout.source.clone(),
                    branch: checkout.branch.clone(),
                });
            };
            made.branches.push(Some(start));
            let commit =
                self.backend
                    .add_checkout(&checkout.source, &checkout.path, &checkout.branch)?;
            checkout.commit = Some(commit);
        }
        made.agents = true;
        self.write_agents(workspace)?;
        self.write_marker(workspace, made)?;
        write_manifest(workspace, manifest, made)?;
        self.store.advance(workspace, WorkspaceState::Live)?;
        Ok(Making::Done)
    }
}

/// Makes the directory of `workspace`, which must not exist yet, below
/// `root`, which it also makes when it is missing, and notes the
/// workspace's directory in `made`.
///
/// # Errors
///
/// Returns [`Error::Unwritable`] for the directory that it cannot make.
fn make_root(root: &Path, workspace: &Workspace, made: &mut MadeSoFar) -> Result<(), Error> {
    let unwritable = |path: &Path| {
        let path = path.to_path_buf();
        move |source| Error::Unwritable { path, source }
    };
    fs::create_dir_all(root).map_err(unwritable(root))?;
    fs::create_dir(&workspace.path).map_err(unwritable(&workspace.path))?;
    made.directory = true;
    Ok(())
}
