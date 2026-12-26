//! Which host processes the plan of a task leaves out: those whose starmap
//! file, or a bind in it, is refused, such as a bind to a repository that the
//! workspace has no checkout of. A task starts no process and receives nothing
//! of a starmap file but the secrets that it lists, which
//! `phase_plan::secrets` reads on its own.
//!
//! The processes are left out of the plan's apps alone. The workspace's ports,
//! and what the binds of other processes may name, still come from the whole
//! manifest. A process that runs keeps running, because phase stops nothing
//! that a plan lacks.

use phase::{AppName, AppPlan};

use crate::needs;
use crate::phase_plan::UnrunnableKind;
use crate::runs::ProcessNote;

#[cfg(test)]
mod tests;

impl UnrunnableKind {
    /// Reports whether the problem is a host process's starmap file or a
    /// provided variable's bind in it. A command that neither starts nor
    /// enters the process still works.
    pub(in crate::phase_plan) const fn is_of_a_starmap_file(&self) -> bool {
        matches!(
            self,
            Self::ProvidedUnknown(_) | Self::ProvidedUnassigned(_) | Self::StarmapInvalid { .. }
        )
    }
}

/// Returns the note about the process `app` that a plan leaves out. It names
/// the command that prints the refusal, and holds nothing of the refusal.
pub(in crate::phase_plan) fn note(app: &AppName) -> ProcessNote {
    ProcessNote::ProcessLeftOut {
        message: format!(
            "left out of this command, because its variables cannot be resolved; `mxv up {app}` says why"
        ),
    }
}

/// Removes from `apps` and `dependencies` each dependency on a process of
/// `left`, so the units that start after one stay in the plan, and every other
/// check of them still runs. A `connect` of the sandbox names only apps that
/// the unit depends on, so it goes with the dependency. No app of the plan
/// starts, so neither changes what a process may do.
pub(in crate::phase_plan) fn forget(
    left: &[AppName],
    apps: &mut [AppPlan],
    dependencies: &mut needs::Plan,
) {
    let is_left = |name: &str| left.iter().any(|gone| gone.as_str() == name);
    for app in apps {
        app.depends.retain(|depends| !left.contains(depends));
        if let Some(permissions) = &mut app.permissions {
            permissions.connect.retain(|connect| !is_left(connect));
        }
    }
    for unit in dependencies.units.values_mut() {
        unit.after.retain(|after| !is_left(after));
    }
}
