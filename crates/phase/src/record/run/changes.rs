//! The changes that an operation makes to the run record once it is planned:
//! each launch, start, restart, readiness, stop and end of an object.

use super::{
    Ended, EntryState, Exit, HostEntry, HostProcess, Listen, NetworkId, ObjectKey, OneshotLaunch,
    PlanHash, Ready, RunRecord, ValuesDigest, VolumeOwner,
};
use crate::name::{AppName, ProcessName};
use crate::plan::restart::{Restart, Stop};
use crate::record::ContainerId;
use crate::record::open::Creation;
use crate::sandbox::Sandboxing;

/// What phase writes into a host process's entry before it launches the
/// process: the plan it starts from, how the process stops, and its port.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Launching {
    /// The hash of the plan.
    pub(crate) plan_hash: PlanHash,
    /// The hash of the process's own part of the plan.
    pub(crate) part_hash: PlanHash,
    /// The keyed digest of the compared values that the process starts
    /// with, or `None` when phase compares none.
    pub(crate) values: Option<ValuesDigest>,
    /// How the process stops.
    pub(crate) stop: Stop,
    /// The port that the process listens on, or `None`.
    pub(crate) listen: Option<Listen>,
    /// The restart policy that its keeper follows.
    pub(crate) restart: Restart,
    /// How the process runs: under which sandbox, or unsandboxed and why.
    /// It is `None` for a container.
    pub(crate) sandbox: Option<Sandboxing>,
    /// What a oneshot is launched from, or `None` for a process that is
    /// not a oneshot.
    pub(crate) oneshot: Option<OneshotLaunch>,
    /// How many bytes the process's log holds before the launch.
    pub(crate) log_start: u64,
}

/// What phase learned when an object started.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Started {
    /// A keeper or host process.
    Host(HostProcess),
    /// A container, by its id, with the hash of its part of the plan.
    Container(ContainerId, PlanHash),
    /// A network, by its id.
    Network(NetworkId),
    /// A volume, which its name identifies, with the owner that phase
    /// gave its root directory, or `None` when phase did not set it.
    Volume(Option<VolumeOwner>),
}

/// The record has no object with the key, or `Started` describes another
/// kind of object.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Unplanned(pub(crate) ObjectKey);

impl RunRecord {
    /// Records that the object `key` started, as `started` describes.
    ///
    /// # Errors
    ///
    /// Returns [`Unplanned`] when the record does not name `key`, or
    /// `started` describes another kind of object.
    pub(crate) fn mark_started(
        &mut self,
        key: &ObjectKey,
        started: Started,
    ) -> Result<(), Unplanned> {
        let unplanned = || Unplanned(key.clone());
        match (key, started) {
            (ObjectKey::Keeper(app, process), Started::Host(host)) => {
                let entry = find_host_mut(&mut self.keepers, app, process).ok_or_else(unplanned)?;
                entry.host = Some(host);
                entry.state = EntryState::Running;
            }
            (ObjectKey::Process(app, process), Started::Host(host)) => {
                let entry =
                    find_host_mut(&mut self.processes, app, process).ok_or_else(unplanned)?;
                entry.host = Some(host);
                entry.state = EntryState::Running;
                entry.restarts = 0;
                entry.ended = None;
                entry.ready = None;
            }
            (ObjectKey::Container(app, process), Started::Container(id, plan_hash)) => {
                let entry = self
                    .containers
                    .iter_mut()
                    .find(|entry| &entry.app == app && &entry.process == process)
                    .ok_or_else(unplanned)?;
                entry.id = Some(id);
                entry.plan_hash = Some(plan_hash);
                entry.state = EntryState::Running;
                entry.ready = None;
            }
            (ObjectKey::Network(name), Started::Network(id)) => {
                let entry = self
                    .networks
                    .iter_mut()
                    .find(|entry| &entry.name == name)
                    .ok_or_else(unplanned)?;
                entry.id = Some(id);
                entry.state = EntryState::Running;
            }
            (ObjectKey::Volume(name), Started::Volume(owner)) => {
                let entry = self
                    .volumes
                    .iter_mut()
                    .find(|entry| &entry.name == name)
                    .ok_or_else(unplanned)?;
                entry.state = EntryState::Running;
                entry.owner = owner;
            }
            _ => return Err(unplanned()),
        }
        Ok(())
    }

    /// Records that the keeper restarted the host process `key` as `host`,
    /// after `restarts` restarts in all, when its log held `log_start`
    /// bytes. Nothing has observed the restarted process ready yet, so it
    /// clears the readiness.
    ///
    /// # Errors
    ///
    /// Returns [`Unplanned`] when the record does not name `key` as a host
    /// process.
    pub(crate) fn mark_restarted(
        &mut self,
        key: &ObjectKey,
        host: HostProcess,
        restarts: u32,
        log_start: u64,
    ) -> Result<(), Unplanned> {
        let ObjectKey::Process(app, process) = key else {
            return Err(Unplanned(key.clone()));
        };
        let entry = find_host_mut(&mut self.processes, app, process)
            .ok_or_else(|| Unplanned(key.clone()))?;
        entry.host = Some(host);
        entry.state = EntryState::Running;
        entry.restarts = restarts;
        entry.ready = None;
        entry.log_start = Some(log_start);
        Ok(())
    }

    /// Records that phase observed the host process or container `key`
    /// ready, as `ready` says.
    ///
    /// # Errors
    ///
    /// Returns [`Unplanned`] when the record does not name `key` as a host
    /// process or a container.
    pub(crate) fn mark_ready(&mut self, key: &ObjectKey, ready: Ready) -> Result<(), Unplanned> {
        let slot = match key {
            ObjectKey::Process(app, process) => {
                find_host_mut(&mut self.processes, app, process).map(|entry| &mut entry.ready)
            }
            ObjectKey::Container(app, process) => self
                .containers
                .iter_mut()
                .find(|entry| &entry.app == app && &entry.process == process)
                .map(|entry| &mut entry.ready),
            ObjectKey::Keeper(..) | ObjectKey::Network(_) | ObjectKey::Volume(_) => None,
        };
        *slot.ok_or_else(|| Unplanned(key.clone()))? = Some(ready);
        Ok(())
    }

    /// Writes the keeper and the entry of `process` of `app` back to
    /// planned with no process, before phase launches the process again,
    /// and gives the process's entry what `launching` holds.
    ///
    /// # Errors
    ///
    /// Returns [`Unplanned`] when the record names neither entry.
    pub(crate) fn mark_launching(
        &mut self,
        app: &AppName,
        process: &ProcessName,
        launching: &Launching,
    ) -> Result<(), Unplanned> {
        let keeper = find_host_mut(&mut self.keepers, app, process)
            .ok_or_else(|| Unplanned(ObjectKey::Keeper(app.clone(), process.clone())))?;
        keeper.state = EntryState::Planned;
        keeper.host = None;
        keeper.restarts = 0;
        let entry = find_host_mut(&mut self.processes, app, process)
            .ok_or_else(|| Unplanned(ObjectKey::Process(app.clone(), process.clone())))?;
        entry.state = EntryState::Planned;
        entry.host = None;
        entry.restarts = 0;
        entry.ended = None;
        entry.ready = None;
        entry.restart = Some(launching.restart.clone());
        entry.stop = Some(launching.stop);
        entry.listen.clone_from(&launching.listen);
        entry.plan_hash = Some(launching.plan_hash.clone());
        entry.part_hash = Some(launching.part_hash.clone());
        entry.values.clone_from(&launching.values);
        entry.sandbox.clone_from(&launching.sandbox);
        entry.oneshot.clone_from(&launching.oneshot);
        entry.log_start = Some(launching.log_start);
        entry.completed = None;
        Ok(())
    }

    /// Forgets the completion of the oneshot `key`, and the end that it
    /// recorded, so `status` shows it as stopped and the next `up` runs it
    /// again. It reports whether the entry held a completion.
    ///
    /// # Errors
    ///
    /// Returns [`Unplanned`] when the record does not name `key` as a host
    /// process.
    pub(crate) fn clear_completion(&mut self, key: &ObjectKey) -> Result<bool, Unplanned> {
        let ObjectKey::Process(app, process) = key else {
            return Err(Unplanned(key.clone()));
        };
        let entry = find_host_mut(&mut self.processes, app, process)
            .ok_or_else(|| Unplanned(key.clone()))?;
        if entry.completed.take().is_none() {
            return Ok(false);
        }
        entry.ended = None;
        Ok(true)
    }

    /// Removes the keeper and the entry of each host process of `apps`
    /// that is planned and names no process, and the containers of `apps`
    /// that are planned and that phase never asked Docker for. An entry
    /// that an earlier `up` asked for stays, because Docker may still be
    /// creating its container. An app with no entry left is removed too.
    pub(crate) fn forget_unstarted(&mut self, apps: &[AppName]) {
        let unstarted = |entry: &HostEntry| {
            apps.contains(&entry.app) && entry.state == EntryState::Planned && entry.host.is_none()
        };
        let both: Vec<(AppName, ProcessName)> = self
            .host_pairs()
            .into_iter()
            .filter(|(keeper, process)| {
                keeper.is_none_or(unstarted) && process.is_none_or(unstarted)
            })
            .filter_map(|(keeper, process)| {
                keeper
                    .or(process)
                    .map(|entry| (entry.app.clone(), entry.process.clone()))
            })
            .collect();
        let named = |entry: &HostEntry| {
            both.iter()
                .any(|(app, process)| &entry.app == app && &entry.process == process)
        };
        self.keepers.retain(|entry| !named(entry));
        self.processes.retain(|entry| !named(entry));
        self.containers.retain(|entry| {
            !(apps.contains(&entry.app)
                && entry.state == EntryState::Planned
                && entry.creation() == Creation::NeverAsked)
        });
        let (keepers, processes, containers) = (&self.keepers, &self.processes, &self.containers);
        self.apps.retain(|app| {
            !apps.contains(&app.name)
                || keepers.iter().any(|entry| entry.app == app.name)
                || processes.iter().any(|entry| entry.app == app.name)
                || containers.iter().any(|entry| entry.app == app.name)
        });
    }

    /// Reports whether a process or a container of `app` other than those of
    /// `except` may be running.
    pub(super) fn may_run(&self, app: &AppName, except: &[&ProcessName]) -> bool {
        let hosts = self.keepers.iter().chain(&self.processes);
        let containers = self.containers.iter();
        hosts
            .map(|entry| (&entry.app, &entry.process, entry.state))
            .chain(containers.map(|entry| (&entry.app, &entry.process, entry.state)))
            .any(|(of, process, state)| {
                of == app && !except.contains(&process) && state != EntryState::Stopped
            })
    }

    /// Records that `app` depends on `depends` and on nothing else, once an
    /// `up` has started each of `reached`, its processes, or left it running
    /// from the current plan. While another process of the app may be
    /// running, the app keeps the dependencies that it has.
    pub(crate) fn replace_depends(
        &mut self,
        app: &AppName,
        depends: &[AppName],
        reached: &[&ProcessName],
    ) {
        if self.may_run(app, reached) {
            return;
        }
        if let Some(entry) = self.apps.iter_mut().find(|entry| &entry.name == app) {
            entry.depends = depends.to_vec();
        }
    }

    /// Sets the state of the object `key` to `state`.
    ///
    /// # Errors
    ///
    /// Returns [`Unplanned`] when the record does not name `key`.
    pub(crate) fn set_state(
        &mut self,
        key: &ObjectKey,
        state: EntryState,
    ) -> Result<(), Unplanned> {
        let slot = match key {
            ObjectKey::Keeper(app, process) => {
                find_host_mut(&mut self.keepers, app, process).map(|entry| &mut entry.state)
            }
            ObjectKey::Process(app, process) => {
                find_host_mut(&mut self.processes, app, process).map(|entry| &mut entry.state)
            }
            ObjectKey::Container(app, process) => self
                .containers
                .iter_mut()
                .find(|entry| &entry.app == app && &entry.process == process)
                .map(|entry| &mut entry.state),
            ObjectKey::Network(name) => self
                .networks
                .iter_mut()
                .find(|entry| &entry.name == name)
                .map(|entry| &mut entry.state),
            ObjectKey::Volume(name) => self
                .volumes
                .iter_mut()
                .find(|entry| &entry.name == name)
                .map(|entry| &mut entry.state),
        };
        *slot.ok_or_else(|| Unplanned(key.clone()))? = state;
        Ok(())
    }

    /// Records that phase begins to stop the host process `key`, so a stop
    /// request causes its end: it records the end as requested with no
    /// exit. An entry that is already `stopping` or `stopped` with an end
    /// that no stop request caused keeps that end, because the process had
    /// ended by itself before phase stopped it, as after a failed start.
    /// The end of an earlier crash that a running entry keeps is replaced.
    ///
    /// # Errors
    ///
    /// Returns [`Unplanned`] when the record does not name `key` as a host
    /// process.
    pub(crate) fn mark_stop_requested(&mut self, key: &ObjectKey) -> Result<(), Unplanned> {
        let ObjectKey::Process(app, process) = key else {
            return Err(Unplanned(key.clone()));
        };
        let entry = find_host_mut(&mut self.processes, app, process)
            .ok_or_else(|| Unplanned(key.clone()))?;
        let ended_by_itself = entry.ended.is_some_and(|ended| !ended.requested)
            && matches!(entry.state, EntryState::Stopping | EntryState::Stopped);
        if !ended_by_itself {
            entry.ended = Some(Ended::requested(None));
        }
        Ok(())
    }

    /// Records `ended` as how the host process `key` last ended.
    ///
    /// # Errors
    ///
    /// Returns [`Unplanned`] when the record does not name `key` as a host
    /// process.
    pub(crate) fn set_ended(&mut self, key: &ObjectKey, ended: Ended) -> Result<(), Unplanned> {
        let ObjectKey::Process(app, process) = key else {
            return Err(Unplanned(key.clone()));
        };
        let entry = find_host_mut(&mut self.processes, app, process)
            .ok_or_else(|| Unplanned(key.clone()))?;
        entry.ended = Some(ended);
        // A oneshot that exited with status 0 by itself has completed,
        // whether `up` or its keeper records the end.
        if !ended.requested
            && ended.exit == Some(Exit::Code(0))
            && let Some(launch) = &entry.oneshot
        {
            entry.completed = Some(launch.plan_hash.clone());
        }
        Ok(())
    }
}

/// Returns the entry of `process` of `app` in `list`, to change.
fn find_host_mut<'r>(
    list: &'r mut [HostEntry],
    app: &AppName,
    process: &ProcessName,
) -> Option<&'r mut HostEntry> {
    list.iter_mut()
        .find(|entry| &entry.app == app && &entry.process == process)
}
