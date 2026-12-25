//! What one set of repositories waits for: the permissions and the secrets
//! that its units ask for and no person granted.

use std::collections::BTreeSet;
use std::path::PathBuf;

use multiverse::phase::{Growth, WorkspaceId};
use multiverse::{
    AskedSecret, Error, GrantRepository, Manifest, PermissionAsk, Runs, SecretAsk, Unit, Workspace,
};

/// The kinds of approval that a list or a question holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Asked {
    /// Permissions alone.
    Permissions,
    /// Secrets alone.
    Secrets,
    /// Both.
    Both,
}

impl Asked {
    /// Returns the kinds of `waits` together, or `None` when it is empty.
    pub(super) fn of<'a>(waits: impl IntoIterator<Item = &'a Waits>) -> Option<Self> {
        let kinds = waits.into_iter().map(Waits::asked);
        kinds.reduce(|one, other| if one == other { one } else { Self::Both })
    }

    /// Returns the words that name the kinds, such as `permissions and
    /// secrets`.
    pub(crate) const fn words(self) -> &'static str {
        match self {
            Self::Permissions => "permissions",
            Self::Secrets => "secrets",
            Self::Both => "permissions and secrets",
        }
    }
}

/// One set of repositories that waits, with the workspaces that wait on it.
/// It holds at least one permission or one secret.
#[derive(Debug)]
pub(crate) struct Waits {
    /// The repositories, whose grants the units share.
    repository: GrantRepository,
    /// The permissions that the units of every listed workspace ask for.
    permissions: Option<PermissionAsk>,
    /// The secrets that they ask for. An ask that names a unit from another
    /// checkout than the same unit here stands beside it, because one request
    /// names one checkout.
    secrets: Vec<SecretAsk>,
    /// The workspaces, in name order.
    pub(super) workspaces: Vec<String>,
    /// The units that would run outside the sandbox in one of the workspaces.
    outside: BTreeSet<String>,
}

/// What a grant that could not be written leaves of one [`Waits`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Left {
    /// All that it waits for.
    Everything,
    /// Its secrets, because its permissions were granted before.
    Secrets,
}

/// The grant that [`Waits::grant`] could not write.
#[derive(Debug)]
pub(crate) struct Unwritten {
    /// What is left to grant.
    pub(super) left: Left,
    /// Why.
    pub(crate) error: Error,
}

impl Waits {
    /// Returns what the units of `manifest`, which `workspace` with the stable
    /// id `id` reads, wait for: `permissions` and `secrets`, or `None` when
    /// both are.
    pub(crate) fn new(
        workspace: &Workspace,
        id: &WorkspaceId,
        manifest: &Manifest,
        permissions: Option<PermissionAsk>,
        secrets: Option<SecretAsk>,
    ) -> Option<Self> {
        if permissions.is_none() && secrets.is_none() {
            return None;
        }
        let growth = permissions.iter().flat_map(|ask| {
            let outside = ask.growth().unsandboxed_apps();
            outside.map(ToString::to_string)
        });
        let readers = secrets.iter().flat_map(SecretAsk::secrets);
        let readers = readers.filter(|asked| {
            // A unit whose permissions a person granted before still says that
            // it runs outside the sandbox when it asks for a secret.
            matches!(manifest.unit(&asked.unit), Some(Unit::Process(process)) if process.permissions.is_none())
        });
        let outside = growth
            .chain(readers.map(|asked| asked.unit.clone()))
            .collect();
        Some(Self {
            repository: GrantRepository::with_id(workspace, id),
            permissions,
            secrets: secrets.into_iter().collect(),
            workspaces: vec![workspace.name.to_string()],
            outside,
        })
    }

    /// Adds what `other` waits for when it is of the same repositories, and
    /// returns `other` when it is not.
    pub(super) fn merge(&mut self, other: Self) -> Option<Self> {
        if !self.repository.same_grant(&other.repository) {
            return Some(other);
        }
        match (&mut self.permissions, other.permissions) {
            (Some(mine), Some(theirs)) => {
                mine.merge(&theirs);
            }
            (mine @ None, theirs) => *mine = theirs,
            (Some(_), None) => {}
        }
        for ask in other.secrets {
            if !self.secrets.iter_mut().any(|mine| mine.merge(&ask)) {
                self.secrets.push(ask);
            }
        }
        self.workspaces.extend(other.workspaces);
        self.outside.extend(other.outside);
        None
    }

    /// Returns the repositories' name, such as `shop+billing`.
    pub(crate) fn repository(&self) -> &str {
        self.repository.repository()
    }

    /// Returns the source directories of the repositories, sorted.
    pub(super) fn paths(&self) -> &[PathBuf] {
        self.repository.paths()
    }

    /// Returns the permissions that the units ask for.
    pub(crate) const fn permissions(&self) -> Option<&PermissionAsk> {
        self.permissions.as_ref()
    }

    /// Returns what each unit asks for beyond its permission grant.
    pub(super) fn growth(&self) -> Option<&Growth> {
        self.permissions.as_ref().map(PermissionAsk::growth)
    }

    /// Returns each secret that the units ask for, in their start order.
    pub(super) fn secrets(&self) -> impl Iterator<Item = &AskedSecret> {
        self.secrets.iter().flat_map(SecretAsk::secrets)
    }

    /// Reports whether `unit` would run outside the sandbox.
    pub(super) fn runs_outside(&self, unit: &str) -> bool {
        self.outside.contains(unit)
    }

    /// Returns what the units ask for.
    pub(super) const fn asked(&self) -> Asked {
        match (&self.permissions, self.secrets.is_empty()) {
            (Some(_), true) => Asked::Permissions,
            (Some(_), false) => Asked::Both,
            (None, _) => Asked::Secrets,
        }
    }

    /// Writes the permission grant and then the secret grant of the
    /// repositories, with exactly what they hold, which the question printed.
    ///
    /// # Errors
    ///
    /// Returns the first grant that could not be written. The grants before
    /// it are written.
    pub(crate) fn grant(&self, runs: &Runs) -> Result<(), Unwritten> {
        if let Some(ask) = &self.permissions {
            runs.grant(ask).map_err(|error| Unwritten {
                left: Left::Everything,
                error,
            })?;
        }
        let left = match &self.permissions {
            Some(_) => Left::Secrets,
            None => Left::Everything,
        };
        for ask in &self.secrets {
            runs.grant_secrets(ask)
                .map_err(|error| Unwritten { left, error })?;
        }
        Ok(())
    }
}
