//! Which units run outside the sandbox, by the grant entry that covers them.
//!
//! An approval covers each unit of its entry: the unit's name and the file that
//! [`phase::GrantScope::entry_place`] says the entry names. So a unit of
//! another workspace, or of another file, can be one that a yes covers.

use std::collections::BTreeSet;

use phase::{Asked, Grant, GrantPlace};

use super::{AskedWrite, GrantRepository, PermissionAsk, WriteReason, place_of};
use crate::manifest::Manifest;
use crate::record::Workspace;
use crate::runs::Runs;

/// The entries of one set of repositories of which a unit is known to run
/// outside the sandbox, by the unit's name and the file that the entry names.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Outside(BTreeSet<(String, Option<GrantPlace>)>);

impl Outside {
    /// Reports whether a unit that the entry of `unit` and `from` covers runs
    /// outside the sandbox. `from` is the place as an entry names it.
    #[must_use]
    pub fn covers(&self, unit: &str, from: Option<&GrantPlace>) -> bool {
        let mut entries = self.0.iter();
        entries.any(|(name, place)| name == unit && place.as_ref() == from)
    }

    /// Adds the entries of `other`, of the same repositories.
    pub fn extend(&mut self, other: Self) {
        self.0.extend(other.0);
    }
}

/// One unit that a [`PermissionAsk`] asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct AskedUnit {
    /// The unit.
    pub unit: String,
    /// The file that its grant entry names.
    pub from: Option<GrantPlace>,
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
    /// Returns the repositories whose grant a yes widens.
    #[must_use]
    pub fn grant_repository(&self) -> GrantRepository {
        GrantRepository::named((self.scope.clone(), self.repository.clone()))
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
                from: self.scope.entry_place(self.growth.place(app).cloned()),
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
    /// Returns the entries of `repository` of which `workspace`'s `manifest`
    /// runs a unit outside the sandbox, whether or not the unit reads a secret,
    /// and those that the permission grant on disk lets run there. It reads no
    /// secret and writes nothing. A grant file that cannot be read adds none
    /// here, because [`Runs::granting`] reports it.
    #[must_use]
    pub fn outside(
        &self,
        repository: &GrantRepository,
        workspace: &Workspace,
        manifest: &Manifest,
    ) -> Outside {
        let scope = &repository.scope;
        let processes = manifest.processes.iter();
        let outside = processes.filter(|(_, process)| process.permissions.is_none());
        let mut entries: BTreeSet<_> = outside
            .map(|(name, _)| {
                let from = place_of(workspace, manifest, name.as_str());
                (name.to_string(), scope.entry_place(from))
            })
            .collect();
        let granted = self.phase.granted(scope).ok().flatten();
        entries.extend(granted.iter().flat_map(|granted| {
            let apps = granted.unsandboxed_apps();
            apps.map(|(app, from)| (app.to_string(), from.cloned()))
        }));
        Outside(entries)
    }
}
