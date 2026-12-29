//! The repository, or the workspace itself, whose units share one grant, as a
//! question, a revoke and a list name it.

use std::path::{Path, PathBuf};

use phase::{GrantScope, WorkspaceId};

use crate::record::Workspace;

/// A repository whose units share one grant in every workspace that contains
/// it, or a workspace whose own units belong to no repository. A repository is
/// the source of its checkouts, so a fork and a second clone each have a grant
/// of their own.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GrantRepository {
    /// The scope that names the grant files.
    scope: GrantScope,
    /// The name as a person knows it: the repository's folder, or the
    /// workspace's name.
    name: String,
    /// Whether it is a workspace.
    workspace: bool,
}

/// Returns the name of the repository at `source`, its folder.
pub(super) fn name_of(source: &Path) -> String {
    source.file_name().map_or_else(
        || source.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    )
}

impl GrantRepository {
    /// Returns each repository of `workspace` once, in name order, and then the
    /// workspace itself when its record holds a stable id. Without one, no grant
    /// can name the workspace.
    #[must_use]
    pub fn of(workspace: &Workspace) -> Vec<Self> {
        let mut all: Vec<Self> = Vec::new();
        for checkout in &workspace.checkouts {
            let repository = Self::of_source(&checkout.source);
            if !all.iter().any(|known| known.same_grant(&repository)) {
                all.push(repository);
            }
        }
        all.sort_by(|left, right| left.order().cmp(&right.order()));
        let id = workspace.id.as_ref();
        all.extend(id.map(|id| Self::of_workspace(workspace, id)));
        all
    }

    /// Returns the repository at `source`.
    pub(super) fn of_source(source: &Path) -> Self {
        let name = name_of(source);
        Self {
            scope: GrantScope::new(&name, [source.to_path_buf()]),
            name,
            workspace: false,
        }
    }

    /// Returns `workspace` itself, whose stable id is `id`.
    pub(super) fn of_workspace(workspace: &Workspace, id: &WorkspaceId) -> Self {
        let name = workspace.name.as_str().to_owned();
        Self {
            scope: GrantScope::new(&name, [PathBuf::from(id.as_str())]),
            name,
            workspace: true,
        }
    }

    /// Returns the scope that names the grant files.
    pub(in crate::runs::phased) const fn scope(&self) -> &GrantScope {
        &self.scope
    }

    /// Reports whether `other` names the same grant, so a revoke of the
    /// two removes one.
    #[must_use]
    pub fn same_grant(&self, other: &Self) -> bool {
        self.scope == other.scope
    }

    /// Returns the repository's name, such as its folder name, or the
    /// workspace's name.
    #[must_use]
    pub fn repository(&self) -> &str {
        &self.name
    }

    /// Reports whether this is a workspace, whose grant no other workspace
    /// shares.
    #[must_use]
    pub const fn is_workspace(&self) -> bool {
        self.workspace
    }

    /// Returns the source directory of the repository, or the stable id of the
    /// workspace.
    #[must_use]
    pub fn paths(&self) -> &[PathBuf] {
        self.scope.paths()
    }

    /// Returns what lists and questions order repositories by: the name, and
    /// then the path, with the workspaces after every repository.
    #[must_use]
    pub fn order(&self) -> (bool, &str, &[PathBuf]) {
        (self.workspace, &self.name, self.paths())
    }
}
