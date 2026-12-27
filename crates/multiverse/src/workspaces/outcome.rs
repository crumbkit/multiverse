//! What [`Workspaces::create`] and [`Workspaces::add`] report.
//!
//! [`Workspaces::create`]: crate::Workspaces::create
//! [`Workspaces::add`]: crate::Workspaces::add

use std::path::PathBuf;

use crate::manifest::ManifestError;
use crate::record::Workspace;
use crate::workspaces::StartRefusal;

/// The outcome of [`Workspaces::create`].
///
/// [`Workspaces::create`]: crate::Workspaces::create
#[derive(Debug)]
pub enum NewOutcome {
    /// The workspace was created.
    Created(Workspace),
    /// A dry run found nothing in the way, and the workspace is what a run
    /// would create. Its checkout has no commit, because a dry run does not
    /// fetch.
    Planned(Workspace),
    /// A workspace with the name already exists.
    NameTaken(Workspace),
    /// The workspace's directory already exists, although no record names
    /// it.
    PathTaken(PathBuf),
    /// A checkout's folder in a workspace of several repositories is not a
    /// folder name, as [`AddOutcome::BadFolder`] describes.
    BadFolder {
        /// The place of the refused repository in the repositories that the
        /// caller gave, counted from 0.
        index: usize,
        /// The folder's name.
        folder: String,
        /// The repository whose checkout would take it.
        repository: PathBuf,
        /// Why the folder is not a folder name, in a sentence.
        reason: String,
    },
    /// The merged manifest that the new workspace of several repositories
    /// would read with the given workspace manifest fails, checked against
    /// the new clones, so the run deleted the workspace.
    ManifestRefused(ManifestError),
    /// A checkout cannot start on the branch that the caller named, and the
    /// run made nothing.
    StartRefused(StartRefusal),
    /// The repository already has a local branch with the workspace's name.
    BranchTaken {
        /// The repository's top-level directory.
        repository: PathBuf,
        /// The branch's name.
        branch: String,
    },
    /// Two repositories would have checkouts in the same folder, compared
    /// without case, or a checkout's folder would take the name of a file
    /// that mxv writes in the workspace's directory.
    FolderTaken {
        /// The place of the refused repository in the repositories that the
        /// caller gave, counted from 0.
        index: usize,
        /// The folder's name.
        folder: String,
        /// The repository whose checkout would take it.
        repository: PathBuf,
    },
}

/// The outcome of [`Workspaces::add`].
///
/// [`Workspaces::add`]: crate::Workspaces::add
#[derive(Debug)]
pub enum AddOutcome {
    /// The checkout was added, and the workspace's record holds it.
    Added(Workspace),
    /// The checkout was added, and the workspace's record holds it. Its
    /// `AGENTS.md` does not list it: mxv did not find the text that it wrote
    /// there, or found it more than once, and left the file as it is.
    AddedUnlisted(Workspace),
    /// A dry run found nothing in the way, and the workspace is what a run
    /// would make it. The new checkout has no commit.
    Planned(Workspace),
    /// No workspace has the name.
    NotFound,
    /// `mxv new` has not finished the workspace, so its record names
    /// checkouts that may be missing or partial. `mxv remove` removes it.
    Creating(Workspace),
    /// The workspace's checkouts are git worktrees, which mxv made before
    /// clones, and mxv adds no checkout to such a workspace.
    Worktrees(Workspace),
    /// The new checkout's folder is taken, as [`NewOutcome::FolderTaken`]
    /// describes.
    FolderTaken {
        /// The workspace's record.
        workspace: Workspace,
        /// The folder's name.
        folder: String,
        /// The repository whose checkout would take it.
        repository: PathBuf,
    },
    /// A checkout cannot start on the branch that the caller named, and the
    /// run made nothing.
    StartRefused(StartRefusal),
    /// The repository already has a local branch with the workspace's name.
    BranchTaken {
        /// The repository's top-level directory.
        repository: PathBuf,
        /// The branch's name.
        branch: String,
    },
    /// The new checkout's folder is not a folder name, as [`folder_name`]
    /// describes. A folder that the repository's name gives is checked as
    /// one that `--as` gives, because its prefix names units.
    ///
    /// [`folder_name`]: crate::folder_name
    BadFolder {
        /// The folder's name.
        folder: String,
        /// The repository whose checkout would take it.
        repository: PathBuf,
        /// Why the folder is not a folder name, in a sentence.
        reason: String,
    },
    /// The folder of the workspace's one checkout gives a prefix that does
    /// not start with an ASCII letter or digit, such as the folder
    /// `_infra`, so it cannot become the prefix of that checkout's names. `mxv new` with one repository accepts any
    /// repository's name, and a checkout's folder cannot be renamed.
    ExistingFolderInvalid {
        /// The workspace's record.
        workspace: Workspace,
        /// The folder of the workspace's one checkout.
        folder: String,
        /// Why the folder's prefix cannot start names, in a sentence.
        reason: String,
    },
    /// The workspace has one checkout and a workspace manifest, and the
    /// caller gave no manifest. That manifest's paths are relative to the
    /// checkout, and once the workspace has two checkouts they would be
    /// relative to the workspace's directory, so the caller must give the
    /// workspace manifest that the workspace reads afterwards.
    ManifestNeeded {
        /// The workspace's record.
        workspace: Workspace,
        /// The workspace manifest.
        manifest: PathBuf,
        /// The folder of the workspace's one checkout.
        folder: String,
    },
    /// The merged manifest that the workspace would read with the new
    /// checkout fails, so the run deleted the new clone and changed
    /// nothing else.
    ManifestRefused(ManifestError),
    /// An earlier `add` stopped before it finished the checkout in
    /// `folder`, and this run adds another checkout. Only the same `add`
    /// resumes it.
    Incomplete {
        /// The workspace's record.
        workspace: Workspace,
        /// The folder of the unfinished checkout.
        folder: String,
        /// The repository of the unfinished checkout.
        repository: PathBuf,
    },
    /// The run resumes an unfinished checkout whose directory holds
    /// something that mxv does not delete, such as commits that origin
    /// lacks or files outside a clone.
    ResumeBlocked {
        /// The workspace's record.
        workspace: Workspace,
        /// The directory of the unfinished checkout.
        path: PathBuf,
        /// What the directory holds, in a sentence.
        reason: String,
    },
}
