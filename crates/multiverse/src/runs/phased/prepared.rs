//! What a workspace needs before its plan is built: its stable id, its host
//! ports, its services' secret and Redis's directory. All of them come from
//! the whole manifest, so a plan that leaves a service out changes none.

use std::collections::BTreeSet;

use phase::WorkspaceId;

use crate::error::Error;
use crate::manifest::Manifest;
use crate::phase_plan::{self, Built, Unrunnable};
use crate::record::Workspace;
use crate::runs::Runs;
use crate::service::Backend;
use crate::store::Store;

impl Runs {
    /// Gives `workspace` a stable id and a host port for each named port,
    /// saves them in `store`, and returns the id.
    pub(super) fn settled(
        &self,
        store: &Store,
        workspace: &mut Workspace,
        manifest: &Manifest,
    ) -> Result<WorkspaceId, Error> {
        let id = super::saved_workspace_id(store, &workspace.name)?;
        workspace.id = Some(id.clone());
        let held = self
            .phase_rows(workspace, None)?
            .values()
            .any(|row| row.state.may_run());
        self.assign_ports(store, workspace, manifest, &BTreeSet::new(), held)?;
        // The secret exists before the plan reads it, so the provisioning
        // and every process derive their passwords from one secret.
        if manifest.backends().iter().any(Backend::has_secret)
            && let Some(data) = self.service_data(&id)
        {
            data.ensure_secret()?;
        }
        // Redis needs its working directory before it starts.
        if manifest.backends().contains(&Backend::Redis)
            && let Some(data) = self.service_data(&id)
        {
            data.ensure_redis()?;
        }
        Ok(id)
    }

    /// Does what [`Runs::settled`] does, and returns the id and the plan of
    /// `manifest`, or of its services alone when `alone` is set, which
    /// fails when phase cannot run it.
    pub(super) fn prepared(
        &self,
        store: &Store,
        workspace: &mut Workspace,
        manifest: &Manifest,
        alone: bool,
    ) -> Result<(WorkspaceId, Result<Built, Unrunnable>), Error> {
        let id = self.settled(store, workspace, manifest)?;
        let inputs = self.inputs(workspace, &id, manifest);
        let built = if alone {
            phase_plan::build_services(&inputs)
        } else {
            phase_plan::build(&inputs)
        };
        Ok((id, built))
    }
}
