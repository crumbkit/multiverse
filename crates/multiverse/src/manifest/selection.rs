//! The units and services that a command line's names select, which
//! `mxv up` starts: [`Manifest::selection`].
//!
//! A name selects the process or container of that name, with its
//! dependencies. A name that the manifest declares no unit for selects the
//! manifest's services when it is one of mxv's own apps that
//! [`Manifest::service_apps`] returns, such as `mxv-postgres` or
//! `mxv-provision`, or the key of a `[service.<name>]` table. Such a name
//! selects every service app, because the provisioning depends on every
//! backend.

use phase::AppName;

use super::{Manifest, UnknownUnit};
use crate::service::PROVISION_APP;

#[cfg(test)]
mod tests;

/// What a command line's names select.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Selected {
    /// The processes and containers, in the order they start, with their
    /// dependencies. Empty means no unit.
    pub units: Vec<AppName>,
    /// Whether the apps of the manifest's services are selected. It is
    /// false for a manifest without services.
    pub services: bool,
}

impl Selected {
    /// Reports whether the selection holds the services and no process or
    /// container.
    #[must_use]
    pub const fn services_alone(&self) -> bool {
        self.services && self.units.is_empty()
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

    /// Returns what `names` select, as the module docs say. Empty `names`
    /// select every process and container and the services. A process or
    /// container wins over a service of the same name.
    ///
    /// # Errors
    ///
    /// Returns the first name that is no process, container, service app
    /// or service of the manifest.
    pub fn selection(&self, names: &[String]) -> Result<Selected, UnknownUnit> {
        let apps = self.service_apps();
        if names.is_empty() {
            return Ok(Selected {
                units: self.units_in_order(),
                services: !apps.is_empty(),
            });
        }
        let mut units = Vec::new();
        let mut services = false;
        for name in names {
            if self.unit(name).is_some() {
                units.push(name.clone());
            } else if apps.contains(name) || self.services.contains_key(name) {
                services = true;
            } else {
                return Err(UnknownUnit::new(name));
            }
        }
        let units = if units.is_empty() {
            Vec::new()
        } else {
            self.start_order(&units)?
        };
        Ok(Selected { units, services })
    }
}
