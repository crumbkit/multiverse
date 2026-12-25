//! Checks a `[processes.<name>.permissions]` table: what a sandboxed
//! process may write, listen on and connect to.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path};

use toml::Spanned;

use super::raw::{RawManifest, RawPermissions};
use super::unit::STATE;
use super::{Errors, Joined, ManifestError, OtherUnit, Permissions, other_units};
use crate::name::{quoted, quoted_path};

/// What a process's permissions are checked against.
pub(super) struct Granted<'a> {
    /// The ports that the manifest declares or joins.
    pub(super) ports: &'a [String],
    /// The process's listen port, or `None`.
    pub(super) listen: Option<&'a String>,
    /// Reports whether the process receives a port.
    pub(super) receives: &'a dyn Fn(&String) -> bool,
    /// The processes and containers of the manifest and of the manifests
    /// it joins.
    pub(super) names: &'a BTreeSet<&'a str>,
    /// The units that the process depends on.
    pub(super) depends_on: &'a [String],
    /// The units of other checkouts that the process depends on.
    pub(super) other_units: &'a [OtherUnit],
    /// The folders of the workspace's checkouts, for a workspace manifest
    /// of several checkouts, or empty.
    pub(super) checkouts: &'a [String],
}

/// Checks the permissions `raw` of the process `process` against what
/// `granted` says of it, and returns them: each write path is `$STATE` or
/// a relative path inside the checkout, each listen port is a port that
/// the process listens on or receives, its own listen port is among them,
/// and each connection names a unit that the process depends on.
pub(super) fn check_permissions(
    errors: &Errors<'_>,
    process: &str,
    raw: &Spanned<RawPermissions>,
    granted: &Granted<'_>,
) -> Result<Permissions, ManifestError> {
    let mut permissions = Permissions::default();
    for path in &raw.get_ref().write {
        if let Some(reason) = write_problem(path.get_ref(), granted.checkouts) {
            let rule = if granted.checkouts.is_empty() {
                "a path relative to the checkout, such as `target`".to_owned()
            } else {
                format!(
                    "a path relative to the workspace's directory inside one of its checkouts, such as {}",
                    crate::printable::inside_first(granted.checkouts, "target")
                )
            };
            return Err(errors.invalid(
                &path.span(),
                format!(
                    "the write path {} of {process_q} {reason}; a write path is `$STATE` or {rule}",
                    quoted_path(Path::new(path.get_ref())),
                    process_q = quoted(process)
                ),
            ));
        }
        permissions.write.insert(path.get_ref().clone());
    }
    for port in &raw.get_ref().listen {
        let name = port.get_ref();
        if !granted.ports.contains(name) {
            return Err(errors.invalid(
                &port.span(),
                format!(
                    "the permissions of {process_q} let it listen on {name_q}, which `ports` does not declare",
                process_q = quoted(process), name_q = quoted(name)
                ),
            ));
        }
        if granted.listen != Some(name) && !(granted.receives)(name) {
            return Err(errors.invalid(
                &port.span(),
                format!(
                    "the permissions of {process_q} let it listen on {name_q}, which it neither listens on nor receives; add a variable for it to `ports`",
                process_q = quoted(process), name_q = quoted(name)
                ),
            ));
        }
        permissions.listen.insert(name.clone());
    }
    if let Some(listen) = granted.listen
        && !permissions.listen.contains(listen)
    {
        return Err(errors.invalid(
            &raw.span(),
            format!(
                "the process {process_q} listens on {listen_q}, which its permissions do not let it listen on; add `listen = [\"{listen}\"]` to its permissions",
            process_q = quoted(process), listen_q = quoted(listen)
            ),
        ));
    }
    for unit in &raw.get_ref().connect {
        permissions
            .connect
            .extend(other_units::check_connect(errors, process, unit, granted)?);
    }
    Ok(permissions)
}

/// Checks that no process's permissions let it listen on a port that
/// another unit listens on or publishes, as `listeners` and `joined` name
/// them by port, so a sandboxed process cannot take a dependency's port.
pub(super) fn check_listen_grants(
    errors: &Errors<'_>,
    raw: &RawManifest,
    listeners: &BTreeMap<String, String>,
    joined: &Joined,
) -> Result<(), ManifestError> {
    for (name, process) in &raw.processes {
        let Some(permissions) = &process.permissions else {
            continue;
        };
        for port in &permissions.get_ref().listen {
            let other = listeners.get(port.get_ref()).or_else(|| {
                joined
                    .listened
                    .iter()
                    .find(|(listened, _)| listened == port.get_ref())
                    .map(|(_, unit)| unit)
            });
            if let Some(other) = other
                && other != name.get_ref()
            {
                return Err(errors.invalid(
                    &port.span(),
                    format!(
                        "the permissions of {} let it listen on {}, which {other_q} listens on or publishes; a process may listen only on its own ports",
                        quoted(name.get_ref()),
                        quoted(port.get_ref()), other_q = quoted(other)
                    ),
                ));
            }
        }
    }
    Ok(())
}

/// Returns why `path` cannot be a write path of a process's permissions,
/// or `None` when it can: it is `$STATE`, or a relative path that names a
/// directory inside the checkout without `..`, outside its `.git`, and
/// holds no quote, backslash or control character, which phase's sandbox
/// profile cannot hold. When `checkouts` names the folders of a
/// workspace's checkouts, the path is relative to the workspace's
/// directory, and it must lie inside one of them without naming the whole
/// checkout.
fn write_problem(path: &str, checkouts: &[String]) -> Option<String> {
    if path == STATE {
        return None;
    }
    if path.is_empty() {
        return Some("is empty".to_owned());
    }
    if path.starts_with('$') {
        return Some("starts with `$`, which only `$STATE` may".to_owned());
    }
    if path.contains('\\') {
        return Some("holds a backslash".to_owned());
    }
    if path
        .chars()
        .any(|character| character == '"' || character.is_control())
    {
        return Some("holds a quote or a control character".to_owned());
    }
    let path = Path::new(path);
    if path.is_absolute() {
        return Some("is absolute".to_owned());
    }
    let mut names = Vec::new();
    for component in path.components() {
        match component {
            Component::Normal(name) => names.push(name.to_string_lossy()),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Some("holds `..`".to_owned());
            }
        }
    }
    let (in_checkout, checkout) = match names.split_first() {
        Some((first, rest)) if !checkouts.is_empty() => {
            if !checkouts.iter().any(|folder| folder == first.as_ref()) {
                return Some(format!(
                    "lies in none of the workspace's checkouts, {}",
                    checkouts
                        .iter()
                        .map(crate::printable::in_quotes)
                        .collect::<Vec<_>>()
                        .join(", ")
                ));
            }
            (rest, Some(first))
        }
        _ => (names.as_slice(), None),
    };
    let Some(top) = in_checkout.first() else {
        return Some(match checkout {
            Some(folder) => format!(
                "names the whole checkout {folder_q}, whose `.git` a sandboxed process may only read",
                folder_q = quoted(folder)
            ),
            None => "names the whole checkout, whose `.git` a sandboxed process may only read"
                .to_owned(),
        });
    };
    if top.eq_ignore_ascii_case(".git") {
        return Some(
            "lies in the checkout's `.git`, which a sandboxed process may only read".to_owned(),
        );
    }
    None
}
