//! The last step of each plan: phase's plan of the apps, which a
//! sandboxed app may use only its own checkout of, with the values of the
//! apps' variables.

use std::collections::BTreeMap;

use phase::{AppName, AppPlan, Plan};

use super::{Built, Inputs, ManifestEnvironment, Unrunnable, UnrunnableKind};
use crate::needs;
use crate::redacted::Redacted;
use crate::runs::ProcessNote;

/// Returns the plan of `apps`, whose variables' values `values` holds,
/// with the notes `notes`, the dependency plan `dependencies` and the
/// warnings about the extensions of the host's PostgreSQL.
pub(super) fn finish(
    inputs: &Inputs<'_>,
    apps: Vec<AppPlan>,
    values: BTreeMap<AppName, Vec<(String, Redacted)>>,
    notes: BTreeMap<String, Vec<ProcessNote>>,
    dependencies: needs::Plan,
) -> Result<Built, Unrunnable> {
    let mut plan =
        Plan::new(inputs.workspace.clone(), inputs.id.clone(), apps).map_err(|error| {
            Unrunnable {
                kind: UnrunnableKind::Plan,
                unit: None,
                message: format!("phase cannot run the manifest: {error}"),
            }
        })?;
    // A sandboxed app may use only its own checkout of the workspace, and
    // never the workspace manifest or `AGENTS.md`, which lie in the
    // workspace's own directory.
    if let Some((dir, manifest_file)) = inputs.workspace_dir {
        plan = plan.with_workspace_dir(
            dir.to_path_buf(),
            vec![
                dir.join(manifest_file),
                dir.join(crate::record::AGENTS_FILE),
            ],
        );
    }
    Ok(Built {
        plan,
        environment: ManifestEnvironment { values },
        notes,
        extension_notes: inputs.native.extension_notes(),
        needs: Box::new(dependencies),
    })
}
