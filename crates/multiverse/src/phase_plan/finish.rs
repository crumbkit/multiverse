//! The last step of each plan: phase's plan of the apps with the values of
//! the apps' variables.

use std::collections::BTreeMap;

use phase::{AppPlan, Plan};

use super::{Built, Inputs, ManifestEnvironment, Unrunnable, UnrunnableKind};
use crate::needs;
use crate::runs::ProcessNote;

/// Returns the plan of `apps`, whose variables' values `environment` holds,
/// with the notes `notes`, the dependency plan `dependencies` and the
/// warnings about the extensions of the host's PostgreSQL.
pub(super) fn finish(
    inputs: &Inputs<'_>,
    apps: Vec<AppPlan>,
    environment: ManifestEnvironment,
    notes: BTreeMap<String, Vec<ProcessNote>>,
    dependencies: needs::Plan,
) -> Result<Built, Unrunnable> {
    let plan = Plan::new(inputs.workspace.clone(), inputs.id.clone(), apps).map_err(|error| {
        Unrunnable {
            kind: UnrunnableKind::Plan,
            unit: None,
            message: format!("phase cannot run the manifest: {error}"),
        }
    })?;
    Ok(Built {
        plan,
        environment,
        notes,
        extension_notes: inputs.native.extension_notes(),
        needs: Box::new(dependencies),
    })
}
