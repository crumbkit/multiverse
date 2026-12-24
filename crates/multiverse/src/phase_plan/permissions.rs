//! The permissions of a host process's app, which phase's sandbox
//! applies.

use std::path::Path;

use super::{Unrunnable, UnrunnableKind, app_name, lexical, port_name};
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
/// than the one the process runs in, or a port or unit name is not one
/// that phase accepts.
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
    for unit in &permissions.connect {
        granted.connect.insert(app_name(unit)?.to_string());
    }
    Ok(granted)
}
