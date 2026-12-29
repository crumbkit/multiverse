//! Which units run outside the sandbox, by the grant entry that covers them.
//!
//! An approval covers each unit of its entry, which is the unit's name in its
//! repository. So a unit of another workspace, or of another file, can be one
//! that a yes covers.

use std::collections::BTreeSet;

use phase::{Asked, Grant, WorkspaceId};

use super::{AskedWrite, GrantRepository, Granted, Holding, PermissionAsk, WriteReason};
use crate::manifest::Manifest;
use crate::record::Workspace;
use crate::runs::Runs;

/// The entries of one repository of which a unit is known to run outside the
/// sandbox, by the name that the repository gives the unit.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Outside(BTreeSet<String>);

impl Outside {
    /// Reports whether a unit that the entry of `unit` covers runs outside the
    /// sandbox.
    #[must_use]
    pub fn covers(&self, unit: &str) -> bool {
        self.0.contains(unit)
    }

    /// Adds the entries of `other`, of the same repository.
    pub fn extend(&mut self, other: Self) {
        self.0.extend(other.0);
    }
}

/// One unit that a [`PermissionAsk`] asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct AskedUnit {
    /// The unit, by the name that its repository gives it.
    pub unit: String,
    /// Whether it has no grant yet.
    pub new: bool,
    /// Whether a yes lets it run outside the sandbox.
    pub outside: bool,
    /// The paths that a yes lets it write, in order, none of them routine.
    pub writes: Vec<AskedWrite>,
    /// The names of the secrets that a yes lets it receive, in order. Where a
    /// secret comes from is what [`SecretAsk`](crate::SecretAsk) names.
    pub receives: Vec<String>,
}

impl PermissionAsk {
    /// Returns the repository whose grant a yes widens.
    #[must_use]
    pub const fn grant_repository(&self) -> &GrantRepository {
        &self.repository
    }

    /// Returns each unit that asks for a permission, in name order, with
    /// everything that a yes lets it do.
    #[must_use]
    pub fn units(&self) -> Vec<AskedUnit> {
        let outside: BTreeSet<_> = self.growth.unsandboxed_apps().collect();
        let units = self.growth.apps().map(|(app, asked)| {
            let more = match asked {
                Asked::New(Grant::Sandboxed(more)) | Asked::More(more) => Some(more),
                Asked::New(_) | Asked::Unsandboxed | _ => None,
            };
            let writes = more.into_iter().flat_map(|more| &more.write);
            let writes = writes.map(|path| AskedWrite {
                path: path.clone(),
                // Each path has a reason. One without would be a path that
                // nothing checked.
                reason: self
                    .reasons
                    .get(&(app.clone(), path.clone()))
                    .copied()
                    .unwrap_or(WriteReason::Unchecked),
            });
            let receives = more.into_iter().flat_map(|more| &more.secrets);
            AskedUnit {
                unit: app.to_string(),
                new: matches!(asked, Asked::New(_)),
                outside: outside.contains(app),
                writes: writes.collect(),
                receives: receives.cloned().collect(),
            }
        });
        units.collect()
    }
}

impl Runs {
    /// Returns, for each repository of `workspace` that has one, the entries of
    /// which `workspace`'s `manifest` runs a unit outside the sandbox, whether or
    /// not the unit reads a secret, and those that a permission grant on disk lets
    /// run there. `id` is the workspace's stable id, and without one a unit that
    /// belongs to the workspace itself is left out. It reads no secret and writes
    /// nothing. A grant file that cannot be read adds none here, because
    /// [`Runs::granting`] reports it.
    #[must_use]
    pub fn outside(
        &self,
        workspace: &Workspace,
        id: Option<&WorkspaceId>,
        manifest: &Manifest,
    ) -> Vec<(GrantRepository, Outside)> {
        let mut found: Vec<(GrantRepository, Outside)> = Vec::new();
        let mut add = |repository: &GrantRepository, entries: BTreeSet<String>| {
            let mut listed = found.iter_mut();
            if let Some((_, known)) = listed.find(|(known, _)| known.same_grant(repository)) {
                known.extend(Outside(entries));
            } else if !entries.is_empty() {
                found.push((repository.clone(), Outside(entries)));
            }
        };
        let mut granted = Granted::new(self);
        for (name, process) in &manifest.processes {
            let Some(holding) = Holding::of_known_unit(workspace, id, manifest, name) else {
                continue;
            };
            let mut entries = BTreeSet::new();
            if process.permissions.is_none() {
                entries.insert(holding.entry.to_string());
            }
            if let Ok(granted) = granted.permissions(&holding) {
                let apps = granted.unsandboxed_apps();
                entries.extend(apps.map(|(app, _)| app.to_string()));
            }
            add(&holding.repository, entries);
        }
        found
    }
}
