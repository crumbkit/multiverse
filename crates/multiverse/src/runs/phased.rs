//! The joins between a workspace and phase that every verb of its units
//! shares: the plan that `phase_plan` builds, the workspace's stable id, and
//! phase's failures as mxv's errors. Each verb has a module below.

use std::path::Path;
use std::time::Duration;

use phase::{AppName, Note, PhaseError, ProcessName, StatusRow, WorkspaceId};

use super::{LEGACY_LOCK_FILE, Runs, Unstoppable};
use crate::archive::MintHeld;
use crate::disk::service_data::ServiceData;
use crate::error::{Error, STOP_CREATING};
use crate::manifest::Manifest;
use crate::name::WorkspaceName;
use crate::phase_plan::{self, Built, Inputs, MAIN};
use crate::record::Workspace;
use crate::store::Store;

/// How long `up` gives phase to build each selected checkout, and how long
/// [`Runs::build`] lets a command's `build` steps run. mxv's apps run from
/// their checkouts with no phase build, so phase itself does not wait for
/// the first of these.
pub(super) const BUILD_WAIT: Duration = Duration::from_secs(3600);

mod build;
mod databases;
mod dependants;
mod down;
mod exec;
mod forget;
mod grants;
mod long_waits;
mod needs_met;
mod not_started;
mod prepared;
mod rollback;
mod selection;
mod start_problem;
mod status;
mod task;
#[cfg(test)]
mod tests;
mod up;
mod usage;
mod volumes;

pub use build::{
    Admission, Asked, BeforeBuilds, BuildEnd, BuildStop, BuildsPassed, Place, SecretAsk,
    SecretAsks, Starting, Unapproved,
};
pub(crate) use exec::AI_AGENT;
pub use exec::{AgentMarker, CommandEnd, Exec, ExecEnd, ExecTarget};
pub(crate) use forget::Forgotten;
pub use grants::{
    Access, AskedUnit, AskedWrite, GrantRepository, Granting, Outside, PermissionAsk, Routine,
    WriteReason,
};
pub(super) use long_waits::LongWaits;
use status::pid;
pub use task::{MiseListing, MiseTaskName, PreparedTask, TaskEnd, TaskServices, TaskStart};
pub use usage::LogOutput;
pub use volumes::Volumes;

/// Returns the checkout that holds `workspace`'s manifest. A workspace
/// holds one checkout for now.
fn checkout(workspace: &Workspace) -> &Path {
    workspace
        .checkouts
        .first()
        .map_or(workspace.path.as_path(), |checkout| checkout.path.as_path())
}

/// Returns the app of the unit `name`, or `None` for a name that is no
/// app's, which no plan holds.
fn app(name: &str) -> Option<AppName> {
    phase_plan::app_name(name).ok()
}

/// Returns the process name of each unit's one process.
fn main_process() -> Option<ProcessName> {
    ProcessName::try_from(MAIN.to_owned()).ok()
}

/// Returns the stable id that the record of the workspace `name` holds on
/// disk, as [`id_of_record`] does.
pub(super) fn saved_workspace_id(
    store: &Store,
    name: &WorkspaceName,
) -> Result<WorkspaceId, Error> {
    let record = store
        .read(name)?
        .ok_or_else(|| no_workspace_id("the workspace has no record"))?;
    id_of_record(store, record)
}

/// Returns the stable id that `record`, read from `store`, holds. When it
/// holds none, `store` mints one and saves the record with it first,
/// unless an archive record of the name holds the mint, and then it
/// returns [`Error::ArchiveUnfinished`] before anything starts.
fn id_of_record(store: &Store, mut record: Workspace) -> Result<WorkspaceId, Error> {
    if record.id.is_none() {
        if let Some(held) = store.mint_held(&record.name) {
            return Err(Error::ArchiveUnfinished {
                name: record.name.clone(),
                readable: held == MintHeld::OlderRetiring,
            });
        }
        store.update(&mut record)?;
    }
    record
        .id
        .ok_or_else(|| no_workspace_id("the workspace's record holds no stable id"))
}

/// Returns the failure of a workspace whose containers mxv cannot name, because of `reason`.
fn no_workspace_id(reason: &str) -> Error {
    Error::DockerFailed {
        operation: "workspace id".to_owned(),
        container: None,
        message: format!("mxv cannot name the workspace's containers, because {reason}"),
        docker_line: None,
    }
}

/// Returns the process group that phase left of the unit `name`, whose
/// app phase reported as `app` with the outcome `Left`, and whose status
/// row was `row`. The app's notes name the group, and say whether phase
/// could not stop it or could not prove it its own. Without a note, the
/// group is the row's, and counts as unproven.
fn left(name: &str, app: &phase::AppReport, row: Option<&StatusRow>) -> Unstoppable {
    let (pid, unverified) = app
        .notes
        .iter()
        .find_map(|note| match note {
            Note::Unstoppable { group, .. } => Some((*group, false)),
            Note::GroupUnverified { group, .. } => Some((*group, true)),
            Note::ListenerUnknown { .. }
            | Note::DetachedListener { .. }
            | Note::NotOurs { .. }
            | Note::SecretsRewritten { .. }
            | Note::SecretsKept { .. }
            | Note::PlanChanged { .. }
            | Note::VolumeOwnerUnchecked { .. }
            | Note::Sandboxed { .. } => None,
            _ => None,
        })
        .unwrap_or_else(|| (row.and_then(pid).unwrap_or_default(), true));
    Unstoppable {
        process: name.to_owned(),
        pid,
        unverified,
    }
}

impl Runs {
    /// Returns the failure of `error`, which phase reported for the
    /// workspace whose stable id is `id`.
    fn phase_error(&self, id: &WorkspaceId, error: PhaseError) -> Error {
        Error::of_phase(error, self.phase.run_record(id))
    }

    /// Returns the plan of `workspace`'s `manifest`, or `None` when the
    /// workspace has no stable id yet or the plan cannot be built, such as
    /// before its first `up` gave it ports.
    fn plan(&self, workspace: &Workspace, manifest: &Manifest) -> Option<Built> {
        let id = workspace.id.as_ref()?;
        phase_plan::build(&self.inputs(workspace, id, manifest)).ok()
    }

    /// Returns the manifest that `workspace` reads under these runs' host,
    /// or `None` when it has none or it cannot be read.
    fn manifest_of(&self, workspace: &Workspace) -> Option<Manifest> {
        workspace
            .clone()
            .with_host(&self.host)
            .manifest()
            .ok()
            .flatten()
    }

    /// Returns what the plan of `workspace`'s `manifest` is built from. It
    /// runs the version command of a service's program only when no earlier
    /// plan of these runs found the program.
    fn inputs<'a>(
        &'a self,
        workspace: &'a Workspace,
        id: &'a WorkspaceId,
        manifest: &'a Manifest,
    ) -> Inputs<'a> {
        Inputs {
            manifest,
            workspace: &workspace.name,
            id,
            checkout: checkout(workspace),
            roots: phase_plan::roots(workspace),
            workspace_dir: Some((&workspace.path, self.host.manifest_file())),
            ports: &workspace.ports,
            grace: self.grace,
            caller: &self.caller,
            own_command: self.own_command.clone(),
            urls: self.proxy_urls_of(workspace),
            read_starmaps: true,
            origins: phase_plan::origins(workspace, self.mirrors.as_deref()),
            native: self.looked_up.native(
                manifest,
                &self.caller,
                checkout(workspace),
                self.service_data(id),
            ),
        }
    }

    /// Returns the service data of the workspace whose stable id is `id`,
    /// or `None` when these runs were not told where it lives.
    pub(crate) fn service_data(&self, id: &WorkspaceId) -> Option<ServiceData> {
        self.services
            .as_ref()
            .map(|services| ServiceData::at(services.join(id.as_str())))
    }

    /// Returns the proxy's names for `workspace`, or none when these runs
    /// were not told where the records are.
    fn proxy_urls_of(&self, workspace: &Workspace) -> phase_plan::ProxyUrls {
        self.proxy_urls
            .as_ref()
            .map_or_else(phase_plan::ProxyUrls::default, |(records, https)| {
                // The sentences about records left out are for `mxv up`, which
                // prints them after the proxy syncs; a unit's variables need
                // only the routes.
                let (served, _) =
                    crate::proxy::served(&crate::store::Store::new(records.clone()), &self.host);
                phase_plan::ProxyUrls::of(
                    &workspace.name,
                    &served,
                    *https,
                    self.host.proxy_domain(),
                )
            })
    }
}

/// Returns the error of the app `unit`, which phase reported as errored with
/// `code`, `message`, and for a Docker failure its `cause` and `context`:
/// the docker failure that they describe, and [`Error::Phase`] otherwise.
fn errored(
    unit: &str,
    code: &str,
    message: &str,
    cause: Option<phase::DockerCause>,
    context: Option<&phase::DockerContext>,
) -> Error {
    if code == STOP_CREATING {
        return Error::still_creating(unit);
    }
    match (cause, context) {
        (Some(cause), Some(context)) => {
            Error::of_docker(phase_code(code), cause, context, message).naming(unit)
        }
        _ => Error::Phase {
            code: phase_code(code),
            message: message.to_owned(),
        },
    }
}

/// Returns phase's code `code` as a static string when it is one of
/// phase's codes, and `phase::failed` otherwise.
fn phase_code(code: &str) -> &'static str {
    const CODES: &[&str] = &[
        "phase::not_built",
        "phase::environment",
        "phase::lock::busy",
        "phase::record::unreadable",
        "phase::record::newer",
        "phase::state::unwritable",
        "phase::log::unreadable",
        "phase::process_table",
        "phase::docker::refused",
        "phase::docker::unavailable",
        "phase::keeper::unstartable",
        "phase::process::unstartable",
        "phase::app::not_runnable",
        "phase::select::unknown",
        "phase::exec::not_running",
        "phase::exec::unstartable",
        "phase::exec::sandboxed_terminal",
        "phase::record::unplanned",
        STOP_CREATING,
    ];
    CODES
        .iter()
        .copied()
        .find(|known| *known == code)
        .unwrap_or("phase::failed")
}
