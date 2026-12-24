//! The units of other checkouts that a manifest's units name as
//! `<checkout>/<unit>`, which the workspace's manifest turns into merged
//! names.
//!
//! A unit of a checkout of the workspace takes its merged name, such as
//! `auth-api` for `auth/api`, and joins the `depends_on` of the unit that
//! names it, and the `permissions.connect` of a process whose `connect`
//! names it too. That gives phase the start order and the sandbox's
//! loopback grant. A folder that the workspace manifest marks deployed
//! with `[deployed.<folder>]` adds nothing. Any other folder, and every
//! folder in a workspace of one checkout, is refused with
//! [`ManifestProblem::NoCheckout`].

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use phase::AppName;

use super::own_file::OwnFile;
use super::{checkout_prefix, prefixed};
use crate::manifest::deployed::consumer_shown;
use crate::manifest::{Manifest, ManifestError, ManifestProblem, OtherUnit};
use crate::name::quoted;

#[cfg(test)]
mod tests;

/// What the units of other checkouts are resolved against.
pub(super) struct Others<'a> {
    /// The folders of the workspace's checkouts, each with the merged
    /// names of the units that its own file declares, when the workspace
    /// has several checkouts, or none for a workspace of one checkout.
    pub(super) checkouts: &'a BTreeMap<String, BTreeSet<String>>,
    /// The folders that the workspace manifest marks deployed.
    pub(super) deployed: BTreeSet<String>,
}

/// Returns each of `folders`, the folders of the workspace's checkouts,
/// with the merged names of the processes and containers that its own
/// file declares, from `read`, each checkout's file.
pub(super) fn own_units(
    folders: &[String],
    read: &[OwnFile<'_>],
) -> BTreeMap<String, BTreeSet<String>> {
    let mut own: BTreeMap<String, BTreeSet<String>> = folders
        .iter()
        .map(|folder| (folder.clone(), BTreeSet::new()))
        .collect();
    for file in read {
        if let Some(folder) = file.checkout.path.file_name() {
            let manifest = &file.manifest;
            own.entry(folder.to_string_lossy().into_owned())
                .or_default()
                .extend(
                    manifest
                        .processes
                        .keys()
                        .chain(manifest.containers.keys())
                        .map(|unit| file.merged(unit.as_str())),
                );
        }
    }
    own
}

/// Checks each unit of another checkout that a unit of `manifest`, read
/// from `path`, names. The units of `manifest` have the names that the file
/// gives them, which the errors show.
///
/// # Errors
///
/// Returns [`ManifestProblem::NoCheckout`] for a folder that the workspace
/// has no checkout of and does not mark deployed, and
/// [`ManifestProblem::Invalid`] for a unit that the checkout does not
/// declare.
pub(super) fn check(
    manifest: &Manifest,
    path: &Path,
    others: &Others<'_>,
) -> Result<(), ManifestError> {
    let processes = manifest
        .processes
        .iter()
        .map(|(name, process)| (name, &process.other_units));
    let containers = manifest
        .containers
        .iter()
        .map(|(name, container)| (name, &container.other_units));
    for (name, named) in processes.chain(containers) {
        for other in named {
            check_other(name.as_str(), other, path, others)?;
        }
    }
    Ok(())
}

/// Resolves the units of other checkouts that the units of `manifest`
/// name, which [`check`] has passed, and empties each unit's
/// `other_units`. A unit whose merged name phase cannot run is left out,
/// because the merge refuses the file that declares it.
pub(super) fn resolve(manifest: &mut Manifest, others: &Others<'_>) {
    let merged = |other: &OtherUnit| -> Option<AppName> {
        if others.deployed.contains(&other.checkout) {
            return None;
        }
        prefixed(&checkout_prefix(&other.checkout), &other.unit)
            .parse()
            .ok()
    };
    for process in manifest.processes.values_mut() {
        for other in std::mem::take(&mut process.other_units) {
            let Some(merged) = merged(&other) else {
                continue;
            };
            if other.connect
                && let Some(permissions) = &mut process.permissions
            {
                permissions.connect.insert(merged.clone());
            }
            if !process.depends_on.contains(&merged) {
                process.depends_on.push(merged);
            }
        }
    }
    for container in manifest.containers.values_mut() {
        for other in std::mem::take(&mut container.other_units) {
            if let Some(merged) = merged(&other)
                && !container.depends_on.contains(&merged)
            {
                container.depends_on.push(merged);
            }
        }
    }
}

/// Checks `other`, which the unit `unit` of the file `path` names: its
/// folder is deployed, or a checkout that declares the unit.
fn check_other(
    unit: &str,
    other: &OtherUnit,
    path: &Path,
    others: &Others<'_>,
) -> Result<(), ManifestError> {
    let failure = |problem| ManifestError {
        path: path.to_path_buf(),
        line: other.line,
        problem,
    };
    if others.deployed.contains(&other.checkout) {
        return Ok(());
    }
    let Some(own) = others.checkouts.get(&other.checkout) else {
        return Err(failure(ManifestProblem::NoCheckout {
            unit: unit.to_owned(),
            checkout: other.checkout.clone(),
            name: other.unit.clone(),
        }));
    };
    // The checkout's own units decide, because another checkout's folder
    // and unit can make the same merged name: `a/b-c` and `a-b/c` are
    // both `a-b-c`, and so are `a.b/c` and `a-b/c`.
    let merged = prefixed(&checkout_prefix(&other.checkout), &other.unit);
    if !own.contains(&merged) {
        return Err(failure(ManifestProblem::Invalid {
            message: format!(
                "{} depends on {}, and the checkout {} declares no unit {}",
                quoted(unit),
                consumer_shown(&other.reference()),
                quoted(&other.checkout),
                quoted(&other.unit)
            ),
        }));
    }
    Ok(())
}

/// Returns an error when a unit of the merged manifest `manifest` depends
/// on itself through the units of other checkouts.
pub(super) fn check_cycle(manifest: &Manifest, path: &Path) -> Result<(), ManifestError> {
    match manifest.cycle() {
        Some(name) => Err(ManifestError {
            path: path.to_path_buf(),
            line: None,
            problem: ManifestProblem::Invalid {
                message: format!(
                    "{name_q} depends on itself through a dependency cycle of the workspace's checkouts",
                    name_q = quoted(name)
                ),
            },
        }),
        None => Ok(()),
    }
}
