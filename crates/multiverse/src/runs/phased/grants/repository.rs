//! The repositories whose units share one grant, as a revoke and a list name
//! them.

use std::path::PathBuf;

use phase::{GrantScope, WorkspaceId};

use super::{checkouts_scope, grant_scope};
use crate::record::Workspace;

/// The repositories whose units share one grant, as a person knows them,
/// which [`Runs::revoke`](crate::Runs::revoke) removes the grants of.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GrantRepository {
    /// The repositories whose grant the units share.
    pub(super) scope: GrantScope,
    /// The scope of the same repositories without their checkouts' folders,
    /// under which an mxv before checkout folders wrote the grant of a
    /// workspace of several checkouts, or `None` when the scope names no
    /// checkout. Only a revoke reads it.
    before_folders: Option<GrantScope>,
    /// The repository's name as a person knows it, such as its folder.
    repository: String,
}

impl GrantRepository {
    /// Returns the repositories of `workspace`, which every workspace of
    /// the same repositories shares, or `None` for a workspace without a
    /// checkout whose record holds no stable id yet, which no grant can
    /// name.
    #[must_use]
    pub fn of(workspace: &Workspace) -> Option<Self> {
        let named = match &workspace.id {
            Some(id) => grant_scope(workspace, id),
            None => checkouts_scope(workspace)?,
        };
        Some(Self::named(named))
    }

    /// Returns the repositories of `workspace`, whose stable id is `id`, as
    /// [`GrantRepository::of`] does.
    #[must_use]
    pub fn with_id(workspace: &Workspace, id: &WorkspaceId) -> Self {
        Self::named(grant_scope(workspace, id))
    }

    /// Returns the repositories of `scope`, whose name is `repository`.
    pub(super) fn named((scope, repository): (GrantScope, String)) -> Self {
        let before_folders = (!scope.checkouts().is_empty())
            .then(|| GrantScope::new(scope.label(), scope.paths().iter().cloned()));
        Self {
            scope,
            before_folders,
            repository,
        }
    }

    /// Returns the scopes whose grants a revoke removes: the scope, then
    /// the scope without its checkouts' folders when it names any.
    pub(super) fn scopes(&self) -> impl Iterator<Item = &GrantScope> {
        std::iter::once(&self.scope).chain(&self.before_folders)
    }

    /// Reports whether `other` names the same grant, so a revoke of the
    /// two removes one.
    #[must_use]
    pub fn same_grant(&self, other: &Self) -> bool {
        self.scope == other.scope
    }

    /// Returns the repository's name, as [`PermissionAsk::repository`](super::PermissionAsk::repository)
    /// does.
    #[must_use]
    pub fn repository(&self) -> &str {
        &self.repository
    }

    /// Returns the source directories of the repositories, sorted.
    #[must_use]
    pub fn paths(&self) -> &[PathBuf] {
        self.scope.paths()
    }
}
