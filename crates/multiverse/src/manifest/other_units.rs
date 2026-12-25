//! The units of another checkout of the workspace that a unit's
//! `depends_on`, and a process's `permissions.connect`, name as
//! `<checkout>/<unit>`, and the `oneshot` key of a process.
//!
//! A checkout's `depends_on` and `permissions.connect` may name a unit of
//! another checkout of the workspace as `<checkout>/<unit>`, where the
//! checkout is its folder, such as `depends_on = ["auth/api"]`. That is
//! the spelling that a provided bind uses. The parse keeps each such name
//! in [`OtherUnit`], apart from `depends_on`, so the checks of a file's
//! own names stay as they are. The merged manifest of the workspace turns
//! each into the unit's prefixed name, `auth-api`, as `crate::lookup`
//! describes, and a folder that the workspace manifest marks deployed
//! adds nothing. `connect` stays a subset of `depends_on`: a connection to
//! `<checkout>/<unit>` needs the same name in `depends_on`.
//!
//! A process with `oneshot = true` runs to completion. It starts once its
//! `depends_on` are ready, and counts as ready when it exits with status 0.
//! It takes no `listen`, `hosts` or `ready` table.

use std::collections::BTreeSet;
use std::fmt;
use std::path::Path;

use phase::AppName;
use toml::Spanned;

use super::deployed::{consumer_shown, is_folder};
use super::permissions::Granted;
use super::raw::RawProcess;
use super::{Errors, ManifestError};
use crate::name::{is_unit_name, quoted, quoted_path};

#[cfg(test)]
mod tests;

/// A unit of another checkout of the workspace, which a unit's
/// `depends_on` names as `<checkout>/<unit>`.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct OtherUnit {
    /// The checkout's folder in the workspace, such as `auth`.
    pub checkout: String,
    /// The unit, by the name that the checkout's own manifest gives it,
    /// such as `api`.
    pub unit: String,
    /// Whether the process's `permissions.connect` names the unit too.
    pub connect: bool,
    /// The line of the manifest that names it, counted from 1, when it is
    /// known.
    pub line: Option<usize>,
}

impl OtherUnit {
    /// Returns the name as the manifest writes it, `<checkout>/<unit>`.
    #[must_use]
    pub fn reference(&self) -> String {
        format!("{}/{}", self.checkout, self.unit)
    }
}

/// The dependencies of a unit: its own manifest's units, and the units of
/// other checkouts.
pub(super) struct Dependencies {
    /// The units of the manifest and of the manifests it joins.
    pub(super) own: Vec<String>,
    /// The units of other checkouts.
    pub(super) other: Vec<OtherUnit>,
}

/// Returns the app name of the unit that a manifest names `name`, or
/// `None` when phase runs no app of that name. mxv refuses such a unit
/// where it is declared: the parse of a file refuses the file's own, with
/// [`super::ManifestProblem::UnitName`] once every other check has passed,
/// and the workspace's merged manifest refuses one of another checkout,
/// such as one whose merged name is too long.
pub(super) fn app(name: &str) -> Option<AppName> {
    name.parse().ok()
}

/// Returns the app name of each of `names`, as [`app`] does.
pub(super) fn apps(names: &[String]) -> Vec<AppName> {
    names.iter().filter_map(|name| app(name)).collect()
}

/// Returns the checkout and unit of `value` when it is
/// `<checkout>/<unit>`, `Ok(None)` when it holds no `/`, and an error on
/// the line of `value` when it holds a `/` and is not two valid names.
fn other_unit(
    errors: &Errors<'_>,
    unit: &str,
    value: &Spanned<String>,
) -> Result<Option<(String, String)>, ManifestError> {
    let Some((checkout, name)) = value.get_ref().split_once('/') else {
        return Ok(None);
    };
    if !is_folder(checkout) || !is_unit_name(name) {
        return Err(errors.invalid(
            &value.span(),
            format!(
                "{unit_q} names {}, which is not `<checkout>/<unit>` with two valid names",
                quoted_path(Path::new(value.get_ref())),
                unit_q = quoted(unit)
            ),
        ));
    }
    Ok(Some((checkout.to_owned(), name.to_owned())))
}

/// Checks that each of the `dependencies` of `unit` names a process or
/// container of `names`, or is `<checkout>/<unit>`, and returns them.
pub(super) fn check_dependencies(
    errors: &Errors<'_>,
    unit: &str,
    dependencies: &[Spanned<String>],
    names: &BTreeSet<&str>,
) -> Result<Dependencies, ManifestError> {
    let mut found = Dependencies {
        own: Vec::new(),
        other: Vec::new(),
    };
    for dependency in dependencies {
        if let Some((checkout, name)) = other_unit(errors, unit, dependency)? {
            found.other.push(OtherUnit {
                checkout,
                unit: name,
                connect: false,
                line: Some(errors.line(&dependency.span())),
            });
            continue;
        }
        if !names.contains(dependency.get_ref().as_str()) {
            return Err(errors.invalid(
                &dependency.span(),
                format!(
                    "{unit_q} depends on {}, which the manifest does not declare",
                    quoted(dependency.get_ref()),
                    unit_q = quoted(unit)
                ),
            ));
        }
        found.own.push(dependency.get_ref().clone());
    }
    Ok(found)
}

/// Checks the connection `unit` of the permissions of `process` against
/// `granted`, and returns the unit's app name, as [`app`] does, when it
/// is a unit of the manifest or of the manifests it joins, or `None` when
/// it is `<checkout>/<unit>`, which [`mark_connected`] records.
pub(super) fn check_connect(
    errors: &Errors<'_>,
    process: &str,
    unit: &Spanned<String>,
    granted: &Granted<'_>,
) -> Result<Option<AppName>, ManifestError> {
    let name = unit.get_ref();
    let process_q = quoted(process);
    let name_q = consumer_shown(name);
    let depends = match other_unit(errors, process, unit)? {
        Some((checkout, other)) => granted
            .other_units
            .iter()
            .any(|known| known.checkout == checkout && known.unit == other),
        None => {
            if !granted.names.contains(name.as_str()) {
                return Err(errors.invalid(
                    &unit.span(),
                    format!(
                        "the permissions of {process_q} let it connect to {name_q}, which the manifest does not declare as a unit; a sandboxed process cannot reach an external host until phase's allowlist proxy is built",
                    ),
                ));
            }
            granted.depends_on.contains(name)
        }
    };
    if !depends {
        return Err(errors.invalid(
            &unit.span(),
            format!(
                "the permissions of {process_q} let it connect to {name_q}, which it does not depend on; add {name_q} to its `depends_on`, because a sandboxed process may connect only to units it depends on",
            ),
        ));
    }
    Ok(app(name).filter(|_| !name.contains('/')))
}

/// Marks each of `other` that the checked permissions of `raw` connect to.
pub(super) fn mark_connected(other: &mut [OtherUnit], raw: &RawProcess) {
    let Some(permissions) = &raw.permissions else {
        return;
    };
    for unit in &permissions.get_ref().connect {
        if let Some((checkout, name)) = unit.get_ref().split_once('/') {
            for known in other.iter_mut() {
                if known.checkout == checkout && known.unit == name {
                    known.connect = true;
                }
            }
        }
    }
}

/// Returns whether the process `process` is a oneshot, or an error when
/// it is one and takes `listen`, `hosts` or a `ready` table.
pub(super) fn check_oneshot(
    errors: &Errors<'_>,
    process: &str,
    raw: &RawProcess,
) -> Result<bool, ManifestError> {
    let Some(oneshot) = &raw.oneshot else {
        return Ok(false);
    };
    if *oneshot.get_ref() && (raw.listen.is_some() || raw.ready.is_some() || !raw.hosts.is_empty())
    {
        return Err(errors.invalid(
            &oneshot.span(),
            format!(
                "the oneshot {process_q} may not take `listen`, `hosts` or a `ready` table, because it is ready when it exits with status 0",
                process_q = quoted(process)
            ),
        ));
    }
    Ok(*oneshot.get_ref())
}

/// Writes the sentence of [`super::ManifestProblem::NoCheckout`]: the unit
/// `unit` of the file and line `place` names `<checkout>/<name>`, and the
/// workspace has no checkout of the folder and does not mark it deployed.
pub(super) fn fmt_no_checkout(
    formatter: &mut fmt::Formatter<'_>,
    place: &str,
    unit: &str,
    checkout: &str,
    name: &str,
) -> fmt::Result {
    write!(
        formatter,
        "{place}: {} depends on {}, and the workspace has no checkout {} and marks it deployed in no `[deployed.*]` table",
        quoted(unit),
        consumer_shown(&format!("{checkout}/{name}")),
        quoted(checkout)
    )
}
