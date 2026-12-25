//! The row of a workspace with the root it was made under, as `new` and
//! `show` print it, and the two words it shares with the other rows: which
//! manifest a workspace reads, and how its checkouts are made.

use std::collections::BTreeMap;
use std::fmt;

use crumbkit::Row;
use multiverse::{ManifestSource, Workspace, WorkspaceKind};
use schemars::JsonSchema;
use serde::Serialize;

use super::{CheckoutRow, WorkspaceRow};
use crate::environment::{Root, RootSource};

/// One workspace and the workspace root that the run used, as `new` and
/// `show` print it.
#[derive(Debug, Serialize, JsonSchema)]
pub(crate) struct PlacedRow {
    /// The workspace's name, which is also the name of its directory and of
    /// its checkouts' branch.
    name: String,
    /// The branch that the workspace's checkouts were created on.
    branch: String,
    /// The workspace's directory, which `mxv cd` prints. It comes from the
    /// workspace's record, so it stays where the workspace was created when
    /// the root changes later.
    path: String,
    /// The workspace root that the run used, in which `new` creates a
    /// workspace's directory.
    root: String,
    /// Where the root came from: `env` for `MXV_ROOT`, `config` for the
    /// config file's `root`, or `default` for
    /// `$XDG_DATA_HOME/mxv/workspaces`.
    root_source: RootSource,
    /// The top-level directory of each repository that the workspace checks
    /// out.
    repositories: Vec<String>,
    /// How the workspace's checkouts are made: `clone` for a clone with a
    /// `.git` of its own, or `worktree` for a git worktree of the
    /// repository, which mxv made before clones.
    kind: KindRow,
    /// Which manifest the workspace's commands read: `workspace` for the
    /// workspace manifest above the checkout, `repository` for the
    /// checkout's own `mxv.toml`, `merged` for the files of a workspace
    /// with several checkouts, or `none` for a bare workspace.
    pub(super) manifest: ManifestRow,
    /// The path of the manifest that the workspace's commands read, or
    /// null when they read none. For a merged manifest, it is the
    /// workspace manifest when it exists, or else the first checkout's
    /// `mxv.toml`.
    pub(super) manifest_path: Option<String>,
    /// Every file that the workspace's commands read: the one manifest of
    /// a workspace with one checkout, or the workspace manifest and each
    /// checkout's `mxv.toml` that exist in a workspace with several.
    pub(super) manifest_paths: Vec<String>,
    /// The workspace's checkouts, one for each repository.
    checkouts: Vec<CheckoutRow>,
    /// The host port that the workspace holds for each named port of its
    /// manifest, which the first `mxv up` allocates.
    ports: BTreeMap<String, u16>,
}

/// Which manifest a workspace's commands read.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ManifestRow {
    /// The workspace manifest, `<workspace>/mxv.toml`, above the checkout.
    Workspace,
    /// The checkout's own `mxv.toml`.
    Repository,
    /// The workspace manifest and each checkout's own `mxv.toml`, merged,
    /// in a workspace with several checkouts.
    Merged,
    /// Neither file, so the workspace is bare.
    None,
}

impl From<ManifestSource> for ManifestRow {
    fn from(source: ManifestSource) -> Self {
        match source {
            ManifestSource::Workspace => Self::Workspace,
            ManifestSource::Repository => Self::Repository,
            ManifestSource::Merged => Self::Merged,
            ManifestSource::None => Self::None,
        }
    }
}

impl fmt::Display for ManifestRow {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Workspace => "workspace",
            Self::Repository => "repository",
            Self::Merged => "merged",
            Self::None => "none",
        })
    }
}

/// How a workspace's checkouts are made.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum KindRow {
    /// A git worktree of the repository, which shares its `.git`.
    Worktree,
    /// A clone of a mirror of the repository's origin, with a `.git` of
    /// its own.
    Clone,
}

impl From<WorkspaceKind> for KindRow {
    fn from(kind: WorkspaceKind) -> Self {
        match kind {
            WorkspaceKind::Worktree => Self::Worktree,
            WorkspaceKind::Clone => Self::Clone,
        }
    }
}

impl Row for PlacedRow {
    const COLUMNS: &'static [&'static str] =
        &["name", "branch", "path", "root", "root_source", "ports"];
    const LONG_COLUMNS: &'static [&'static str] =
        &["kind", "manifest", "manifest_path", "repositories"];
    // A person copies the name into the next command.
    const UNCUT_COLUMNS: &'static [&'static str] = &["name"];
}

impl PlacedRow {
    /// Returns the row of `workspace` with `root`, the root that the run
    /// used.
    pub(crate) fn new(workspace: &Workspace, root: &Root) -> Self {
        let row = WorkspaceRow::from(workspace);
        Self {
            name: row.name,
            branch: row.branch,
            path: row.path,
            root: root.path.display().to_string(),
            root_source: root.source,
            repositories: row.repositories,
            kind: workspace.kind.into(),
            manifest: row.manifest.unwrap_or(ManifestRow::None),
            manifest_path: row.manifest_path,
            manifest_paths: row.manifest_paths,
            checkouts: row.checkouts,
            ports: row.ports,
        }
    }
}
