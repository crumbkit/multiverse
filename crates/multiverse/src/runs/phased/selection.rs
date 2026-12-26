//! The units that a verb hands to phase, and which of them a missing secret
//! leaves out.

use std::collections::BTreeMap;

use phase::{AppName, Selection, Target};

use crate::manifest::Manifest;
use crate::phase_plan;
use crate::phase_plan::secrets::SecretFailure;

#[cfg(test)]
mod tests;

/// Returns the selection of the units `names`, or of every unit when
/// `names` is empty.
pub(super) fn selection(names: &[AppName]) -> Selection {
    if names.is_empty() {
        return Selection::All;
    }
    let targets = names.iter().cloned();
    Selection::only(targets.map(|app| Target { app, process: None }).collect())
}

/// Returns the app of each of `names`. It leaves none out, because
/// [`selection`] of no unit is one of every unit.
///
/// # Errors
///
/// Returns the first name that is no app's.
pub(super) fn apps<'a>(names: impl Iterator<Item = &'a String>) -> Result<Vec<AppName>, String> {
    names
        .map(|name| phase_plan::app_name(name).map_err(|_| name.clone()))
        .collect()
}

/// Returns each unit of `order` that does not start because a unit it
/// depends on, directly or through others, is one of `withheld`, with the
/// withheld unit it needs. A unit of `withheld` is never in the result.
/// `order` is a start order, so a unit comes after the units it depends on.
pub(super) fn blocked(
    manifest: &Manifest,
    order: &[AppName],
    withheld: &[SecretFailure],
) -> BTreeMap<AppName, AppName> {
    let lacks = |unit: &AppName| {
        withheld
            .iter()
            .any(|failure| failure.consumer.is_unit(unit.as_str()))
    };
    let mut blocked: BTreeMap<AppName, AppName> = BTreeMap::new();
    for name in order {
        // A unit that lacks a secret of its own fails as itself.
        let Some(unit) = manifest.unit(name.as_str()).filter(|_| !lacks(name)) else {
            continue;
        };
        let needs = unit.depends_on().iter().find_map(|dependency| {
            if lacks(dependency) {
                Some(dependency.clone())
            } else {
                blocked.get(dependency).cloned()
            }
        });
        if let Some(needs) = needs {
            blocked.insert(name.clone(), needs);
        }
    }
    blocked
}

/// Returns the units that a command builds and starts, in the order of
/// `order`, the start order of the units `names` and their dependencies: each
/// selected unit that is not one of `withheld` and depends on none, with its
/// dependencies. Empty `names` select every unit, so only a withheld unit and
/// what depends on it are left out. With names, a dependency that only units
/// left out need is left out too.
pub(super) fn startable(
    manifest: &Manifest,
    names: &[String],
    order: &[AppName],
    withheld: &[SecretFailure],
) -> Vec<AppName> {
    let blocked = blocked(manifest, order, withheld);
    let selected: Vec<String> = order
        .iter()
        .filter(|unit| names.is_empty() || names.iter().any(|name| name == unit.as_str()))
        .filter(|unit| !blocked.contains_key(*unit))
        .filter(|unit| {
            !withheld
                .iter()
                .any(|failure| failure.consumer.is_unit(unit.as_str()))
        })
        .map(ToString::to_string)
        .collect();
    // An empty list of names would select every unit.
    if selected.is_empty() {
        return Vec::new();
    }
    let needed = manifest.start_order(&selected).unwrap_or_default();
    order
        .iter()
        .filter(|unit| needed.contains(unit))
        .cloned()
        .collect()
}
