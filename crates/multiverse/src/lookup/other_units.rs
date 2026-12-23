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
use std::path::{Path, PathBuf};

use super::{checkout_prefix, prefixed};
use crate::manifest::deployed::consumer_shown;
use crate::manifest::{Manifest, ManifestError, ManifestProblem, OtherUnit};
use crate::name::quoted;
use crate::record::Checkout;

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
/// file declares, from `read`, each checkout's file, the checkout and its
/// renamed manifest.
pub(super) fn own_units(
    folders: &[String],
    read: &[(PathBuf, &Checkout, Manifest)],
) -> BTreeMap<String, BTreeSet<String>> {
    let mut own: BTreeMap<String, BTreeSet<String>> = folders
        .iter()
        .map(|folder| (folder.clone(), BTreeSet::new()))
        .collect();
    for (_, checkout, manifest) in read {
        if let Some(folder) = checkout.path.file_name() {
            own.entry(folder.to_string_lossy().into_owned())
                .or_default()
                .extend(
                    manifest
                        .processes
                        .keys()
                        .chain(manifest.containers.keys())
                        .cloned(),
                );
        }
    }
    own
}

/// Resolves the units of other checkouts that the units of `manifest`,
/// read from `path`, name, and empties each unit's `other_units`. `own` is
/// the prefix of the checkout whose file it is, which the merged names of
/// its units carry, or `None` for the workspace manifest.
///
/// # Errors
///
/// Returns [`ManifestProblem::NoCheckout`] for a folder that the workspace
/// has no checkout of and does not mark deployed, and
/// [`ManifestProblem::Invalid`] for a unit that the checkout does not
/// declare.
pub(super) fn resolve(
    manifest: &mut Manifest,
    path: &Path,
    own: Option<&str>,
    others: &Others<'_>,
) -> Result<(), ManifestError> {
    let shown = |name: &str| {
        own.and_then(|prefix| name.strip_prefix(&format!("{prefix}-")))
            .unwrap_or(name)
            .to_owned()
    };
    for (name, process) in &mut manifest.processes {
        for other in std::mem::take(&mut process.other_units) {
            let Some(merged) = merged_name(&shown(name), &other, path, others)? else {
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
    for (name, container) in &mut manifest.containers {
        for other in std::mem::take(&mut container.other_units) {
            if let Some(merged) = merged_name(&shown(name), &other, path, others)?
                && !container.depends_on.contains(&merged)
            {
                container.depends_on.push(merged);
            }
        }
    }
    Ok(())
}

/// Returns the merged name of `other`, which the unit `unit` of the file
/// `path` names, or `None` when its folder is deployed.
fn merged_name(
    unit: &str,
    other: &OtherUnit,
    path: &Path,
    others: &Others<'_>,
) -> Result<Option<String>, ManifestError> {
    let failure = |problem| ManifestError {
        path: path.to_path_buf(),
        line: other.line,
        problem,
    };
    if others.deployed.contains(&other.checkout) {
        return Ok(None);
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
    Ok(Some(merged))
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
                    name_q = quoted(&name)
                ),
            },
        }),
        None => Ok(()),
    }
}
