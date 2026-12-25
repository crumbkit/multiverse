//! The units and services that a command line's names select, which
//! `mxv up` starts: [`Manifest::selection`].
//!
//! A name selects the process or container of that name, with its
//! dependencies. A name that the manifest declares no unit for selects the
//! manifest's services when it is one of mxv's own apps that
//! [`Manifest::service_apps`] returns, such as `mxv-postgres` or
//! `mxv-provision`, or the key of a `[service.<name>]` table. The name of a
//! backend or a service selects that backend, and `mxv-provision` selects
//! every backend, because it creates the resources of every service. `mxv up`
//! starts the other backends with a selected one, except those that this
//! machine cannot start.

use std::collections::BTreeSet;

use phase::AppName;

use super::{Manifest, UnknownUnit};
use crate::service::{Backend, PROVISION_APP};

#[cfg(test)]
mod tests;

/// What a command line's names select.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Selected {
    /// The processes and containers, in the order they start, with their
    /// dependencies. Empty means no unit.
    pub units: Vec<AppName>,
    /// The backends of the manifest's services that the names select. It is
    /// empty when they select no service.
    pub backends: BTreeSet<Backend>,
}

impl Selected {
    /// Reports whether the selection holds the services and no process or
    /// container.
    #[must_use]
    pub fn services_alone(&self) -> bool {
        !self.backends.is_empty() && self.units.is_empty()
    }
}

impl Manifest {
    /// Returns the names of the apps that mxv adds for the manifest's
    /// services, in the order they start: each backend, then
    /// [`PROVISION_APP`]. A manifest without services adds none.
    #[must_use]
    pub fn service_apps(&self) -> Vec<String> {
        let mut apps: Vec<String> = self
            .backends()
            .into_iter()
            .map(|backend| backend.app().to_owned())
            .collect();
        if !apps.is_empty() {
            apps.push(PROVISION_APP.to_owned());
        }
        apps
    }

    /// Returns a copy of the manifest without the services that `backends`
    /// serve. A unit that needs one of them still names it, and
    /// [`Manifest::needed`] leaves it out. The copy lacks the ports of those
    /// services, so a workspace's ports never come from it.
    #[must_use]
    pub(crate) fn without_backends(&self, backends: &BTreeSet<Backend>) -> Self {
        let mut narrowed = self.clone();
        narrowed
            .services
            .retain(|_, service| !backends.contains(&service.kind.backend()));
        narrowed
    }

    /// Returns what `names` select, as the module docs say. Empty `names`
    /// select every process and container and the services. A process or
    /// container wins over a service of the same name.
    ///
    /// # Errors
    ///
    /// Returns the first name that is no process, container, service app
    /// or service of the manifest.
    pub fn selection(&self, names: &[String]) -> Result<Selected, UnknownUnit> {
        let declared = self.backends();
        if names.is_empty() {
            return Ok(Selected {
                units: self.units_in_order(),
                backends: declared,
            });
        }
        let mut units = Vec::new();
        let mut backends = BTreeSet::new();
        for name in names {
            if self.unit(name).is_some() {
                units.push(name.clone());
            } else if let Some(service) = self.services.get(name) {
                backends.insert(service.kind.backend());
            } else if let Some(backend) = declared.iter().find(|backend| backend.app() == name) {
                backends.insert(*backend);
            } else if name == PROVISION_APP && !declared.is_empty() {
                backends.extend(&declared);
            } else {
                return Err(UnknownUnit::new(name));
            }
        }
        let units = if units.is_empty() {
            Vec::new()
        } else {
            self.start_order(&units)?
        };
        Ok(Selected { units, backends })
    }
}
