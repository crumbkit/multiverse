//! Which backends and host processes a plan leaves out: backends that this
//! machine cannot start when the command needs none of their services, and
//! (for a task plan) host processes whose starmap file or binds are refused.
//!
//! Left-out backends and processes are omitted from the plan's apps alone;
//! workspace ports and task variables still come from the whole manifest.

use std::borrow::Cow;
use std::collections::BTreeSet;

use phase::{AppName, AppPlan};

use super::services::backend_app;
use super::{Inputs, Unrunnable, UnrunnableKind};
use crate::manifest::Manifest;
use crate::needs;
use crate::runs::ProcessNote;
use crate::service::Backend;

#[cfg(test)]
#[path = "left_out/processes/tests.rs"]
mod processes_tests;
#[cfg(test)]
mod tests;

/// A backend that a plan leaves out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LeftOut {
    /// The backend.
    pub(crate) backend: Backend,
    /// Why this machine cannot start it.
    pub(crate) why: Unrunnable,
}

impl LeftOut {
    /// Returns the sentence of the warning about it, without the full stop.
    pub(crate) fn message(&self) -> String {
        format!(
            "{} is left out, because this machine cannot start it: {}",
            self.backend.app(),
            self.why.message
        )
    }
}

impl UnrunnableKind {
    /// Reports whether the problem is that this machine cannot start one of
    /// the workspace's services, such as when its program is missing or its
    /// data directory cannot be read. A command that needs no such service
    /// still works. Any other problem means that the manifest or mxv is
    /// wrong.
    #[must_use]
    pub const fn is_of_a_service(&self) -> bool {
        match self {
            Self::HostBinary { .. }
            | Self::ClusterVersion
            | Self::ClusterUnreadable
            | Self::ExtensionMissing
            | Self::MysqlSocketPath
            | Self::MysqlDataUnreadable => true,
            Self::Plan
            | Self::ProvidedUnknown(_)
            | Self::ProvidedUnassigned(_)
            | Self::StarmapInvalid { .. }
            | Self::TaskSecret { .. }
            | Self::Check(_) => false,
        }
    }
    /// Reports whether the problem is a host process's starmap file or a
    /// provided variable's bind in it. A command that neither starts nor
    /// enters the process still works.
    pub(super) const fn is_of_a_starmap_file(&self) -> bool {
        matches!(
            self,
            Self::ProvidedUnknown(_) | Self::ProvidedUnassigned(_) | Self::StarmapInvalid { .. }
        )
    }
}

/// Returns the note about the process `app` that a task plan leaves out. It
/// names the command that prints the refusal, and holds nothing of the refusal.
pub(super) fn process_note(app: &AppName) -> ProcessNote {
    ProcessNote::ProcessLeftOut {
        message: format!(
            "left out of this command, because its variables cannot be resolved; `mxv up {app}` says why"
        ),
    }
}

/// Removes from `apps` and `dependencies` each dependency on a process of
/// `left`, so the units that start after one stay in the plan, and every other
/// check of them still runs.
pub(super) fn forget_processes(
    left: &[AppName],
    apps: &mut [AppPlan],
    dependencies: &mut needs::Plan,
) {
    let is_left = |name: &str| left.iter().any(|gone| gone.as_str() == name);
    for app in apps {
        app.depends.retain(|depends| !left.contains(depends));
    }
    for unit in dependencies.units.values_mut() {
        unit.after.retain(|after| !is_left(after));
    }
}

/// Returns the backends of `inputs.manifest` that this machine cannot start,
/// in order, none of which is in `needed`.
///
/// # Errors
///
/// Returns the first refusal of a backend in `needed`, and the first one of
/// any backend that [`UnrunnableKind::is_of_a_service`] does not cover.
pub(super) fn left_out(
    inputs: &Inputs<'_>,
    needed: &BTreeSet<Backend>,
) -> Result<Vec<LeftOut>, Unrunnable> {
    let mut left = Vec::new();
    for backend in inputs.manifest.backends() {
        match backend_app(inputs, backend) {
            Ok(_) => {}
            Err(why) if why.kind.is_of_a_service() && !needed.contains(&backend) => {
                left.push(LeftOut { backend, why });
            }
            Err(why) => return Err(why),
        }
    }
    Ok(left)
}

/// Returns `manifest` without the services of the backends in `left`.
pub(super) fn narrowed<'a>(manifest: &'a Manifest, left: &[LeftOut]) -> Cow<'a, Manifest> {
    if left.is_empty() {
        return Cow::Borrowed(manifest);
    }
    let backends = left.iter().map(|left| left.backend).collect();
    Cow::Owned(manifest.without_backends(&backends))
}
