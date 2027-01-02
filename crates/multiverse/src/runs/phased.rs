//! The joins between a workspace and phase that every verb of its units
//! shares: the plan that `phase_plan` builds, workspace settling (stable id,
//! host ports, service secret, Redis directory), usage/logs/need-URL reads,
//! and phase's failures as mxv's errors. Each verb has a module below.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::ControlFlow;
use std::path::Path;
use std::time::Duration;

use phase::{
    AppName, Cancel, Handle, LineSink, LogLine, LogNote, LogRequest, Note, PhaseError, ProcessName,
    StatusRow, WorkspaceId,
};

use super::{Footprint, LEGACY_LOCK_FILE, ProcessNote, Runs, Unstoppable};
use crate::disk::service_data::ServiceData;
use crate::error::Error;
use crate::manifest::Manifest;
use crate::name::WorkspaceName;
use crate::needs::Met;
use crate::phase_plan::{self, Built, Inputs, LeftOut, MAIN, Unrunnable};
use crate::record::Workspace;
use crate::service::Backend;
use crate::store::Store;

/// How long `up` gives phase to build each selected checkout, and how long
/// [`Runs::build`] lets a command's `build` steps run. mxv's apps run from
/// their checkouts with no phase build, so phase itself does not wait for
/// the first of these.
pub(super) const BUILD_WAIT: Duration = Duration::from_secs(3600);

mod build;
mod databases;
mod down;
mod exec;
mod forget;
mod grants;
mod status;
mod task;
#[cfg(test)]
mod tests;
mod up;

pub use build::{
    Admission, Asked, BeforeBuilds, BuildEnd, BuildStop, BuildsPassed, Place, SecretAsk,
    SecretAsks, Starting, Unapproved,
};
pub(crate) use exec::AI_AGENT;
pub use exec::{AgentMarker, CommandEnd, Exec, ExecEnd, ExecTarget};
pub(crate) use forget::Forgotten;
pub use grants::GrantRepository;
use status::pid;
pub use task::{MiseListing, MiseTaskName, PreparedTask, TaskEnd, TaskServices, TaskStart};
pub(super) use up::LongWaits;

/// The plan of a manifest's services alone, and a note for each backend that
/// it leaves out and that does not run.
type PlannedServices = (Built, Vec<ProcessNote>);

/// What [`Runs::settled`] gives a workspace before its plan is built.
struct Settled {
    /// The workspace's stable id.
    id: WorkspaceId,
    /// The backends of the manifest that phase's run record says may run.
    running: BTreeSet<Backend>,
}

impl Settled {
    /// Returns those of `left` that do not run. A backend whose program went
    /// away after it started keeps running, so no command warns of it.
    fn stopped(&self, left: Vec<LeftOut>) -> impl Iterator<Item = LeftOut> {
        left.into_iter()
            .filter(|left| !self.running.contains(&left.backend))
    }
}

/// Where [`Runs::logs`] passes a log: each line's text to `pass`, which
/// ends the read when it breaks, and each note about the log to `noted`.
pub struct LogOutput<'a> {
    /// The closure that receives each line.
    pub pass: &'a mut dyn FnMut(String) -> ControlFlow<()>,
    /// The closure that receives each note, such as that the log's
    /// container is gone.
    pub noted: &'a mut dyn FnMut(LogNote),
    /// The most that the last lines of a host process's log may cost in all,
    /// as `cost` counts. When they cost more, only the newest that fit are
    /// passed, after the note [`LogNote::Shortened`].
    pub room: usize,
    /// The closure that returns what printing a line's text costs, which is
    /// at least its length and one more.
    pub cost: &'a dyn Fn(&str) -> usize,
}

impl std::fmt::Debug for LogOutput<'_> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("LogOutput").finish_non_exhaustive()
    }
}

impl LineSink for LogOutput<'_> {
    fn line(&mut self, line: &LogLine<'_>) -> ControlFlow<()> {
        (self.pass)(line.text.to_owned())
    }

    fn room(&self) -> Option<usize> {
        Some(self.room)
    }

    fn cost(&self, line: &LogLine<'_>) -> usize {
        (self.cost)(line.text)
    }

    fn note(&mut self, note: LogNote) {
        (self.noted)(note);
    }
}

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
/// holds none, `store` mints one and saves the record with it first.
fn id_of_record(store: &Store, mut record: Workspace) -> Result<WorkspaceId, Error> {
    if record.id.is_none() {
        store.update(&mut record)?;
    }
    record
        .id
        .ok_or_else(|| no_workspace_id("the workspace's record holds no stable id"))
}

/// Returns the failure of a workspace whose stable id mxv cannot read,
/// because of `reason`.
fn no_workspace_id(reason: &str) -> Error {
    Error::Phase {
        code: "phase::record::unreadable",
        message: format!("mxv cannot run the workspace, because {reason}"),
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
            | Note::PlanChanged { .. } => None,
            _ => None,
        })
        .unwrap_or_else(|| (row.and_then(pid).unwrap_or_default(), true));
    Unstoppable {
        process: name.to_owned(),
        pid,
        unverified,
    }
}

/// Returns `url` with the user name and password of its authority, if it
/// has either, printed as `<userinfo>`, such as
/// `https://<userinfo>@auth.example.com/` for
/// `https://someone:token@auth.example.com/`.
fn without_userinfo(url: &str) -> String {
    let Some((scheme, rest)) = url.split_once("://") else {
        return url.to_owned();
    };
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, tail) = rest.split_at(end);
    match authority.rfind('@') {
        Some(at) => format!(
            "{scheme}://<userinfo>@{}{tail}",
            authority.get(at + 1..).unwrap_or_default()
        ),
        None => url.to_owned(),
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

    /// Returns the manifest that `workspace` reads, or `None` when it has
    /// none or it cannot be read.
    fn manifest_of(&self, workspace: &Workspace) -> Option<Manifest> {
        workspace.manifest().ok().flatten()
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
            workspace_dir: Some(&workspace.path),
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
                let (served, _) = crate::proxy::served(&crate::store::Store::new(records.clone()));
                phase_plan::ProxyUrls::of(&workspace.name, &served, *https, crate::proxy::DOMAIN)
            })
    }

    /// Gives `workspace` a stable id and a host port for each named port,
    /// saves them in `store`, and returns the id and which backends run.
    fn settled(
        &self,
        store: &Store,
        workspace: &mut Workspace,
        manifest: &Manifest,
    ) -> Result<Settled, Error> {
        let id = saved_workspace_id(store, &workspace.name)?;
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
    fn prepared(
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
    fn prepared_services(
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

    /// Returns the host processes and containers of `workspace` that
    /// phase runs and that may run.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Runs::status`].
    pub fn footprint(&self, workspace: &Workspace) -> Result<Footprint, Error> {
        let manifest = self.manifest_of(workspace);
        let mut footprint = Footprint::default();
        for row in self.phase_rows(workspace, manifest.as_ref())?.values() {
            if !row.state.may_run() {
                continue;
            }
            if let Some(Handle::Pid { pid, .. }) = &row.handle {
                footprint.pids.push(*pid);
            }
        }
        Ok(footprint)
    }

    /// Returns the names of the processes of `workspace` that may run, in
    /// start order.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Runs::status`].
    pub fn running(&self, workspace: &Workspace) -> Result<Vec<String>, Error> {
        let mut running = Vec::new();
        let manifest = self.manifest_of(workspace);
        for (name, row) in self.phase_rows(workspace, manifest.as_ref())? {
            if row.state.may_run() && !running.contains(&name) {
                running.push(name);
            }
        }
        Ok(running)
    }

    /// Passes the last `lines` lines of the log of the process or container
    /// `process` of `workspace` to `output`, and with `follow` each later line
    /// until `output.pass` breaks, `cancel` is set or nothing can write to the log.
    /// It returns `false`, and passes nothing, when the workspace knows no process
    /// or container `process`. A note about the log, such as that its container is
    /// gone, goes to `output.noted`.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Runs::status`], [`Error::StateUnreadable`]
    /// when the log cannot be read, and the docker errors.
    pub fn logs(
        &self,
        workspace: &Workspace,
        manifest: Option<&Manifest>,
        process: &str,
        (lines, follow): (usize, bool),
        cancel: &Cancel,
        output: &mut LogOutput<'_>,
    ) -> Result<bool, Error> {
        let known = self.status(workspace, manifest)?;
        if !known.iter().any(|status| status.name == process) {
            return Ok(false);
        }
        let (Some(id), Some(app), Some(main)) = (&workspace.id, app(process), main_process())
        else {
            return Ok(true);
        };
        let mut request = LogRequest::new(app, main);
        (request.follow, request.lines) = (follow, Some(lines));
        request.cancel = Some(cancel.clone());
        match self.phase.logs(id, &request, output) {
            Ok(()) | Err(PhaseError::UnknownTarget { .. }) => Ok(true), // no log yet
            Err(_) if cancel.is_cancelled() => Ok(true),                // the read was stopped
            Err(error) => Err(self.phase_error(id, error)),
        }
    }

    /// Returns the URL that each provided variable of each unit of
    /// `workspace`'s `manifest` receives, by the unit's merged name and
    /// then the variable, or `None` when the plan cannot be built, such as
    /// before the first `up` gave the workspace its ports. A variable that
    /// a port of the workspace meets receives the route's URL when the
    /// proxy serves the port and `http://127.0.0.1:<port>` otherwise. A
    /// deployed provider's URL keeps its scheme, host and path, and
    /// prints its user name and password as `<userinfo>`. A variable that
    /// the plan leaves unset has no URL.
    #[must_use]
    pub fn need_urls(
        &self,
        workspace: &Workspace,
        manifest: &Manifest,
    ) -> Option<BTreeMap<(String, String), Option<String>>> {
        let built = self.plan(workspace, manifest)?;
        let urls = self.proxy_urls_of(workspace);
        let mut found = BTreeMap::new();
        for (unit, plan) in &built.needs.units {
            for variable in &plan.provided {
                let url = match &variable.met {
                    Met::Port { port, .. } => urls.url(port).map(str::to_owned).or_else(|| {
                        workspace
                            .ports
                            .get(port)
                            .map(|number| format!("http://127.0.0.1:{number}"))
                    }),
                    Met::Deployed { url, .. } => Some(without_userinfo(url)),
                    Met::Unset => None,
                };
                found.insert((unit.clone(), variable.variable.clone()), url);
            }
        }
        Some(found)
    }
}

/// Returns the error of an app that phase reported as errored with `code`
/// and `message`.
fn errored(code: &str, message: &str) -> Error {
    Error::Phase {
        code: phase_code(code),
        message: message.to_owned(),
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
        "phase::keeper::unstartable",
        "phase::process::unstartable",
        "phase::app::not_runnable",
        "phase::select::unknown",
        "phase::exec::not_running",
        "phase::exec::unstartable",
        "phase::record::unplanned",
    ];
    CODES
        .iter()
        .copied()
        .find(|known| *known == code)
        .unwrap_or("phase::failed")
}

#[cfg(test)]
mod need_url_tests {
    use super::without_userinfo;

    #[test]
    fn a_url_prints_its_user_name_and_password_as_userinfo() {
        assert_eq!(
            without_userinfo("https://someone:token@auth.example.com/v1?x=1"),
            "https://<userinfo>@auth.example.com/v1?x=1"
        );
        assert_eq!(
            without_userinfo("https://auth.example.com/a@b"),
            "https://auth.example.com/a@b"
        );
        assert_eq!(without_userinfo("not a url"), "not a url");
    }
}
