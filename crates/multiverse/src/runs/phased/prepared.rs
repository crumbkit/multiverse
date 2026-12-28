//! What a workspace needs before its plan is built: its stable id, its host
//! ports, its services' secret, Redis's directory and, with a `floci-aws` on
//! PATH, Floci's directories. All of them come from the whole manifest, so a
//! plan that leaves a service out changes none.

use std::collections::BTreeSet;

use phase::WorkspaceId;

use crate::error::Error;
use crate::host_binary::{self, HostServer};
use crate::manifest::Manifest;
use crate::phase_plan::{self, Built, LeftOut, Unrunnable};
use crate::record::Workspace;
use crate::runs::{ProcessNote, Runs};
use crate::service::Backend;
use crate::store::Store;

/// The plan of a manifest's services alone, and a note for each backend that
/// it leaves out and that does not run.
pub(super) type PlannedServices = (Built, Vec<ProcessNote>);

/// What [`Runs::settled`] gives a workspace before its plan is built.
pub(super) struct Settled {
    /// The workspace's stable id.
    pub(super) id: WorkspaceId,
    /// The backends of the manifest that phase's run record says may run.
    running: BTreeSet<Backend>,
}

impl Settled {
    /// Returns those of `left` that do not run. A backend whose program went
    /// away after it started keeps running, so no command warns of it.
    pub(super) fn stopped(&self, left: Vec<LeftOut>) -> impl Iterator<Item = LeftOut> {
        left.into_iter()
            .filter(|left| !self.running.contains(&left.backend))
    }
}

impl Runs {
    /// Gives `workspace` a stable id and a host port for each named port,
    /// saves them in `store`, and returns the id and which backends run.
    pub(super) fn settled(
        &self,
        store: &Store,
        workspace: &mut Workspace,
        manifest: &Manifest,
    ) -> Result<Settled, Error> {
        let id = super::saved_workspace_id(store, &workspace.name)?;
        workspace.id = Some(id.clone());
        let rows = self.phase_rows(workspace, None)?;
        let held = rows.values().any(|row| row.state.may_run());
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
        // Floci needs its state and temporary directories before it starts,
        // and Rustack needs none.
        let floci = HostServer::Floci.program();
        if manifest.backends().contains(&Backend::Rustack)
            && host_binary::find_program(&self.caller.path_dirs(), floci).is_some()
            && let Some(data) = self.service_data(&id)
        {
            data.ensure_aws()?;
        }
        let running = manifest.backends().into_iter().filter(|backend| {
            rows.get(backend.app())
                .is_some_and(|row| row.state.may_run())
        });
        Ok(Settled {
            running: running.collect(),
            id,
        })
    }

    /// Does what [`Runs::settled`] does, and returns the id and the plan of
    /// `manifest`, which fails when phase cannot run it.
    pub(super) fn prepared(
        &self,
        store: &Store,
        workspace: &mut Workspace,
        manifest: &Manifest,
    ) -> Result<(WorkspaceId, Result<Built, Unrunnable>), Error> {
        let Settled { id, .. } = self.settled(store, workspace, manifest)?;
        let built = phase_plan::build(&self.inputs(workspace, &id, manifest));
        Ok((id, built))
    }

    /// Does what [`Runs::prepared`] does for the plan of the services of
    /// `manifest` alone. The plan leaves out each backend that this machine
    /// cannot start and that is not in `needed`, and comes with a note for
    /// each one that does not run.
    pub(super) fn prepared_services(
        &self,
        store: &Store,
        workspace: &mut Workspace,
        manifest: &Manifest,
        needed: &BTreeSet<Backend>,
    ) -> Result<(WorkspaceId, Result<PlannedServices, Unrunnable>), Error> {
        let settled = self.settled(store, workspace, manifest)?;
        let inputs = self.inputs(workspace, &settled.id, manifest);
        let built = phase_plan::build_services(&inputs, needed).map(|(built, left)| {
            let notes = settled
                .stopped(left)
                .map(|left| ProcessNote::ServiceLeftOut {
                    message: left.message(),
                });
            (built, notes.collect())
        });
        Ok((settled.id, built))
    }
}
