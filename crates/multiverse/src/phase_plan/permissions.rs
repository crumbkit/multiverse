//! The permissions of a host process's app, which phase's sandbox
//! applies, and what each host process of a start asks the sandbox for.

use std::collections::BTreeMap;
use std::path::Path;

use phase::AppName;

use super::services::service_connects;
use super::{
    Inputs, RefusedBind, Unrunnable, UnrunnableKind, lexical, placed, port_name, provided, secrets,
};
use crate::manifest::Process;
use crate::printable::{in_quotes, path_in_quotes};

/// Returns the permissions of the app of the process `name`, whose source
/// directory is `source`: its write paths, its listen ports as phase's port
/// names and the units it connects to as app names. A process of a merged
/// manifest holds each write path other than `$STATE` as an absolute path,
/// which becomes relative to `source`.
///
/// # Errors
///
/// Returns [`Unrunnable`] when a write path is absolute and lies outside
/// `source`, such as a workspace manifest's path into another checkout
/// than the one the process runs in, or a port name is not one that phase
/// accepts.
pub(super) fn app_permissions(
    name: &str,
    permissions: &crate::manifest::Permissions,
    source: &Path,
) -> Result<phase::Permissions, Unrunnable> {
    let mut granted = phase::Permissions::default();
    for path in &permissions.write {
        let written = Path::new(path);
        if !written.is_absolute() {
            granted.write.insert(path.clone());
            continue;
        }
        let written = lexical(written);
        let Ok(rest) = written.strip_prefix(lexical(source)) else {
            return Err(Unrunnable {
                kind: UnrunnableKind::Plan,
                unit: Some(name.to_owned()),
                message: format!(
                    "the process `{name}` may write {}, which is outside {}, the checkout it runs in",
                    in_quotes(path),
                    path_in_quotes(source)
                ),
            });
        };
        if rest.as_os_str().is_empty() {
            return Err(Unrunnable {
                kind: UnrunnableKind::Plan,
                unit: Some(name.to_owned()),
                message: format!(
                    "the process `{name}` may write {}, which is the whole checkout it runs in, whose `.git` a sandboxed process may only read",
                    in_quotes(path)
                ),
            });
        }
        granted.write.insert(rest.display().to_string());
    }
    for port in &permissions.listen {
        granted.listen.insert(port_name(name, port)?);
    }
    granted
        .connect
        .extend(permissions.connect.iter().map(ToString::to_string));
    Ok(granted)
}

/// Returns what each host process of `units`, unit names of
/// `inputs.manifest`, asks the sandbox for: its permissions as [`build`]
/// puts them in the plan, or that it runs outside the sandbox when it
/// declares none. It needs no ports, so it runs before `up` gives the
/// workspace any. Containers are left out, because the permissions table
/// applies to host processes alone, and so are mxv's own apps, such as
/// `mxv-provision`, which mxv writes itself.
///
/// # Errors
///
/// Returns [`Unrunnable`] of [`UnrunnableKind::StarmapInvalid`] for the
/// first starmap file that cannot be read or does not parse, alone. Once
/// every unit's file is read, it returns one
/// [`UnrunnableKind::ProvidedUnknown`] that lists the wrong binds of every
/// unit. Only when no bind is wrong does it return [`Unrunnable`] as
/// [`build`] does for the first unit whose name, `cwd` or permissions
/// phase cannot run, so a wrong bind is reported first, as it was when the
/// check stopped at the first unit with one.
///
/// [`build`]: super::build
pub(crate) fn permissions(
    inputs: &Inputs<'_>,
    units: &[AppName],
) -> Result<BTreeMap<AppName, phase::Grant>, Unrunnable> {
    let mut requested = BTreeMap::new();
    let mut refused = Vec::new();
    let mut unrunnable = None;
    for name in units {
        let Some(process) = inputs.manifest.processes.get(name) else {
            continue;
        };
        // A wrong bind in the process's starmap file fails after the
        // loop, before any build runs or any port is given, together with
        // the wrong binds of every other process.
        match permission(inputs, name, process, &mut refused) {
            Ok((app, grant)) => {
                requested.insert(app, grant);
            }
            Err(Held::Invalid(failure)) => return Err(failure),
            Err(Held::Unrunnable(failure)) => {
                unrunnable.get_or_insert(failure);
            }
        }
    }
    if let Some(failure) = provided::refusal(refused).or(unrunnable) {
        return Err(failure);
    }
    Ok(requested)
}

/// A failure of one unit in [`permissions`]: a starmap file that cannot be
/// read or does not parse, which the check returns at once, or another
/// problem, which waits until the check has read every unit's binds.
enum Held {
    /// A starmap file that cannot be read or does not parse.
    Invalid(Unrunnable),
    /// A unit whose name, `cwd` or permissions phase cannot run.
    Unrunnable(Unrunnable),
}

/// Returns the app name and grant of the process `app`, after adding the
/// wrong binds of its starmap file to `refused`.
///
/// # Errors
///
/// Returns [`Held::Invalid`] for a starmap file that cannot be read or
/// does not parse, and [`Held::Unrunnable`] for a `cwd` or permissions
/// that phase cannot run.
fn permission(
    inputs: &Inputs<'_>,
    app: &AppName,
    process: &Process,
    refused: &mut Vec<RefusedBind>,
) -> Result<(AppName, phase::Grant), Held> {
    let name = app.as_str();
    let (source, _) = placed(inputs, name, process).map_err(Held::Unrunnable)?;
    refused.extend(provided::check(inputs, name, process).map_err(|failure| {
        if matches!(failure.kind, UnrunnableKind::StarmapInvalid { .. }) {
            Held::Invalid(failure)
        } else {
            Held::Unrunnable(failure)
        }
    })?);
    let secret_names = secrets::names(inputs, name, process).map_err(|failure| {
        if matches!(failure.kind, UnrunnableKind::StarmapInvalid { .. }) {
            Held::Invalid(failure)
        } else {
            Held::Unrunnable(failure)
        }
    })?;
    let permissions = process
        .permissions
        .as_ref()
        .map(|permissions| {
            let mut granted = app_permissions(name, permissions, &source)?;
            granted
                .connect
                .extend(service_connects(inputs.manifest, process));
            granted.secrets.extend(secret_names);
            Ok(granted)
        })
        .transpose()
        .map_err(Held::Unrunnable)?;
    Ok((app.clone(), phase::Grant::of(permissions.as_ref())))
}
