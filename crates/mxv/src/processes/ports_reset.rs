//! `mxv ports reset`, which gives a stopped workspace new host ports.

use multiverse::SyncMode;

use super::manifest::required_manifest;
use super::{context, sync_proxy};
use crate::cli::PortsResetArgs;
use crate::environment::Environment;
use crate::failures::MxvFailure;
use crate::proxy::Served;
use crate::rows::PortRow;
use crate::run_failures::RunFailure;

/// Gives the workspace that `args` names new host ports for the ports that
/// it names, or for every port, while none of its processes runs.
pub(crate) fn ports_reset(
    environment: &Environment,
    args: &PortsResetArgs,
    served: &mut Served,
) -> Result<Vec<PortRow>, crumbkit::Error> {
    let mut context = context(environment, args.workspace.as_ref(), &[])?;
    let manifest = required_manifest(&context)?;
    let lock = context.lock_live()?;
    let running = context
        .runs
        .running(&context.workspace)
        .map_err(MxvFailure::from)?;
    if !running.is_empty() {
        return Err(RunFailure::Running {
            workspace: context.workspace.name.to_string(),
            processes: running,
        }
        .into());
    }
    let reset = context
        .runs
        .reset_ports(
            &lock,
            &context.store,
            &mut context.workspace,
            &manifest,
            &args.ports,
        )
        .map_err(MxvFailure::from)?;
    if let Err(port) = reset {
        return Err(RunFailure::UnknownPort {
            workspace: context.workspace.name.to_string(),
            port,
        }
        .into());
    }
    sync_proxy(environment, &context, SyncMode::IfRunning, served);
    Ok(manifest
        .ports
        .iter()
        .filter_map(|name| {
            context
                .workspace
                .ports
                .get(name)
                .map(|port| PortRow::new(name.clone(), *port))
        })
        .collect())
}
