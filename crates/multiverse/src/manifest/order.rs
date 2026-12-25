//! The order in which a manifest's units start, and the cycles of their
//! dependencies.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use phase::AppName;
use toml::Spanned;

use super::raw::RawManifest;
use super::{Errors, Manifest, ManifestError, ManifestProblem};
use crate::name::quoted;
use crate::printable::in_quotes;

#[cfg(test)]
mod tests;

/// A name that a caller gave and that the manifest declares nothing for.
/// It holds the name as it was typed, which need not follow the rule of a
/// unit's name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnknownUnit(String);

impl UnknownUnit {
    /// Returns the failure for the name `name`.
    pub(crate) fn new(name: &str) -> Self {
        Self(name.to_owned())
    }

    /// Returns the name as it was typed.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.0
    }

    /// Returns the name as it was typed.
    #[must_use]
    pub fn into_name(self) -> String {
        self.0
    }
}

impl fmt::Display for UnknownUnit {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "the manifest declares nothing named {}",
            in_quotes(&self.0)
        )
    }
}

impl std::error::Error for UnknownUnit {}

impl Manifest {
    /// Returns every process and container in the order that `mxv up`
    /// starts them: each one after its dependencies, and those that do not
    /// depend on each other in name order.
    #[must_use]
    pub fn units_in_order(&self) -> Vec<AppName> {
        let names: BTreeSet<&AppName> = self
            .processes
            .keys()
            .chain(self.containers.keys())
            .collect();
        let mut order = Vec::new();
        for name in names {
            self.visit(name, &mut order, &mut Vec::new());
        }
        order
    }

    /// Returns the processes and containers that `mxv up` starts for
    /// `names`, as [`Manifest::units_in_order`] orders them, with their
    /// dependencies. Empty `names` select every process and container.
    ///
    /// # Errors
    ///
    /// Returns the first name that the manifest declares no process or
    /// container for.
    pub fn start_order(&self, names: &[String]) -> Result<Vec<AppName>, UnknownUnit> {
        if names.is_empty() {
            return Ok(self.units_in_order());
        }
        let mut order = Vec::new();
        for name in names {
            let declared = self
                .processes
                .get_key_value(name.as_str())
                .map(|(declared, _)| declared)
                .or_else(|| {
                    self.containers
                        .get_key_value(name.as_str())
                        .map(|(declared, _)| declared)
                })
                .ok_or_else(|| UnknownUnit::new(name))?;
            self.visit(declared, &mut order, &mut Vec::new());
        }
        Ok(order)
    }

    /// Adds `name` to `order` after its dependencies, unless it is already
    /// there. `path` holds the units being visited, so a cycle, which
    /// `parse` refuses, cannot recurse for ever.
    fn visit<'a>(
        &'a self,
        name: &'a AppName,
        order: &mut Vec<AppName>,
        path: &mut Vec<&'a AppName>,
    ) {
        if order.contains(name) || path.contains(&name) {
            return;
        }
        path.push(name);
        if let Some(unit) = self.unit(name.as_str()) {
            for dependency in unit.depends_on() {
                self.visit(dependency, order, path);
            }
        }
        path.pop();
        order.push(name.clone());
    }

    /// Returns a unit that depends on itself, directly or through other
    /// units, or `None`.
    pub(crate) fn cycle(&self) -> Option<&str> {
        let processes = self
            .processes
            .iter()
            .map(|(name, process)| (name, &process.depends_on));
        let containers = self
            .containers
            .iter()
            .map(|(name, container)| (name, &container.depends_on));
        let units = processes
            .chain(containers)
            .map(|(name, needs)| (name.as_str(), needs.iter().map(AppName::as_str).collect()))
            .collect();
        first_cycle(&units)
    }
}

/// Checks that no unit of `raw` depends on itself through a cycle.
pub(super) fn check_cycle(errors: &Errors<'_>, raw: &RawManifest) -> Result<(), ManifestError> {
    let Some(name) = raw_cycle(raw) else {
        return Ok(());
    };
    let span = raw
        .processes
        .keys()
        .chain(raw.containers.keys())
        .find(|key| key.get_ref() == name)
        .map(Spanned::span);
    Err(errors.at(
        span.as_ref(),
        ManifestProblem::Invalid {
            message: format!(
                "{name_q} depends on itself through a dependency cycle",
                name_q = quoted(name)
            ),
        },
    ))
}

/// Returns a unit of `raw` that depends on itself, directly or through
/// other units of the file, or `None`. It reads the names as the file
/// writes them, before the check that phase accepts each one, because a
/// cycle is reported first.
fn raw_cycle(raw: &RawManifest) -> Option<&str> {
    let processes = raw
        .processes
        .iter()
        .map(|(name, process)| (name, &process.depends_on));
    let containers = raw
        .containers
        .iter()
        .map(|(name, container)| (name, &container.depends_on));
    let units = processes
        .chain(containers)
        .map(|(name, needs)| {
            let needs = needs.iter().map(|need| need.get_ref().as_str());
            (Spanned::get_ref(name).as_str(), needs.collect())
        })
        .collect();
    first_cycle(&units)
}

/// Returns the first of `units`, each with the units it depends on, that
/// depends on itself, in name order.
fn first_cycle<'a>(units: &BTreeMap<&'a str, Vec<&'a str>>) -> Option<&'a str> {
    units
        .keys()
        .copied()
        .find(|name| reaches(units, name, name, &mut BTreeSet::new()))
}

/// Reports whether `target` is a dependency of `from`, directly or
/// through other units.
fn reaches<'a>(
    units: &BTreeMap<&'a str, Vec<&'a str>>,
    from: &str,
    target: &str,
    seen: &mut BTreeSet<&'a str>,
) -> bool {
    units.get(from).into_iter().flatten().any(|dependency| {
        *dependency == target
            || (seen.insert(dependency) && reaches(units, dependency, target, seen))
    })
}
