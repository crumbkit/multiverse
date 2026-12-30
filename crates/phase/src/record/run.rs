//! The run record `phase/run/v8`: what one workspace's run planned and
//! started, and the state of each object. It names processes by pid, start
//! time and process group, and Docker objects by id or name. It holds no
//! environment value. This file holds the record, how a plan adds objects to
//! it, and the reads of it.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::name::{AppName, ProcessName, WorkspaceId};
use crate::plan::restart::Stop;
use crate::record::{BadHex, DockerName, hex_id};

mod changes;
mod container_entry;
mod host_entry;
mod object_key;
mod schema;
mod values_digest;

pub(crate) use changes::{Launching, Started, Unplanned};
pub(crate) use container_entry::{
    ContainerEntry, NetworkEntry, NetworkId, UNCHANGED_ID, VolumeEntry, VolumeLifetime, VolumeOwner,
};
pub(crate) use host_entry::{
    DependencyRun, Ended, Exit, HostEntry, HostProcess, Listen, OneshotLaunch, Ready,
};
pub(crate) use object_key::ObjectKey;
pub(crate) use schema::{RUN_VERSION, RunSchema};
pub(crate) use values_digest::ValuesDigest;

/// The run record of one workspace.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RunRecord {
    /// The record's version.
    pub(crate) schema: RunSchema,
    /// The workspace's stable id, which names the record's file.
    pub(crate) workspace: WorkspaceId,
    /// The hash of the plan that the run started from.
    pub(crate) plan_hash: PlanHash,
    /// The keeper of each host process.
    pub(crate) keepers: Vec<HostEntry>,
    /// Each host process.
    pub(crate) processes: Vec<HostEntry>,
    /// Each container process.
    pub(crate) containers: Vec<ContainerEntry>,
    /// Each Docker network.
    pub(crate) networks: Vec<NetworkEntry>,
    /// Each Docker volume.
    pub(crate) volumes: Vec<VolumeEntry>,
    /// Each app that a run planned, in the order phase starts apps, with
    /// the apps it depends on, so `down` stops them in the reverse order. A
    /// record that lacks it reads as empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) apps: Vec<AppEntry>,
}

/// An app of a run, and the apps it depends on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct AppEntry {
    /// The app.
    pub(crate) name: AppName,
    /// The apps that it depends on.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) depends: Vec<AppName>,
}

/// Where an object is in its life. phase writes each state before the
/// step that the next state describes, so a crash leaves a record that
/// names everything that may be running.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum EntryState {
    /// phase is about to create the object, and it may exist.
    Planned,
    /// phase created the object.
    Running,
    /// phase is about to stop or remove the object, and it may still exist.
    Stopping,
    /// phase checked that the object is gone.
    Stopped,
}

/// The hash of a plan: 64 lowercase hexadecimal digits of a 32-byte
/// digest.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub(crate) struct PlanHash(String);

impl PlanHash {
    /// Returns the hash whose bytes are `digest`.
    pub(crate) fn new(digest: [u8; 32]) -> Self {
        Self(digest.iter().map(|byte| format!("{byte:02x}")).collect())
    }
}

impl TryFrom<String> for PlanHash {
    type Error = BadHex;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        hex_id(text).map(Self)
    }
}

impl From<PlanHash> for String {
    fn from(hash: PlanHash) -> Self {
        hash.0
    }
}

impl RunRecord {
    /// Returns the record of a run of `workspace` from the plan whose hash
    /// is `plan_hash`, with no objects.
    pub(crate) const fn new(workspace: WorkspaceId, plan_hash: PlanHash) -> Self {
        Self {
            schema: RunSchema::CURRENT,
            workspace,
            plan_hash,
            keepers: Vec::new(),
            processes: Vec::new(),
            containers: Vec::new(),
            networks: Vec::new(),
            volumes: Vec::new(),
            apps: Vec::new(),
        }
    }

    /// Adds the keeper of `process` of `app`, and the process, as planned.
    #[cfg(test)]
    #[must_use]
    pub(crate) fn host_process(self, app: &AppName, process: &ProcessName) -> Self {
        self.planned_host_process(app, process, None, None)
    }

    /// Adds the keeper of `process` of `app`, and the process, which stops
    /// as `stop` says and listens on `listen`, as planned.
    #[must_use]
    pub(crate) fn planned_host_process(
        mut self,
        app: &AppName,
        process: &ProcessName,
        stop: Option<Stop>,
        listen: Option<Listen>,
    ) -> Self {
        let entry = |stop, listen| HostEntry {
            app: app.clone(),
            process: process.clone(),
            state: EntryState::Planned,
            host: None,
            restarts: 0,
            stop,
            listen,
            plan_hash: None,
            part_hash: None,
            values: None,
            ended: None,
            restart: None,
            ready: None,
            log_start: None,
            sandbox: None,
            oneshot: None,
            completed: None,
        };
        self.keepers.push(entry(None, None));
        self.processes.push(entry(stop, listen));
        self
    }

    /// Adds the app `name`, which depends on `depends`.
    #[must_use]
    pub(crate) fn app(mut self, name: &AppName, depends: &[AppName]) -> Self {
        self.apps.push(AppEntry {
            name: name.clone(),
            depends: depends.to_vec(),
        });
        self
    }

    /// Adds the container of `process` of `app`, named `name`, as planned.
    #[must_use]
    pub(crate) fn container(
        mut self,
        app: &AppName,
        process: &ProcessName,
        name: DockerName,
    ) -> Self {
        self.containers.push(ContainerEntry {
            app: app.clone(),
            process: process.clone(),
            name,
            state: EntryState::Planned,
            id: None,
            plan_hash: None,
            ready: None,
        });
        self
    }

    /// Adds the network `name` as planned.
    #[must_use]
    pub(crate) fn network(mut self, name: DockerName) -> Self {
        self.networks.push(NetworkEntry {
            name,
            state: EntryState::Planned,
            id: None,
        });
        self
    }

    /// Adds the volume `name`, which lives for `lifetime`, as planned.
    #[must_use]
    pub(crate) fn volume(mut self, name: DockerName, lifetime: VolumeLifetime) -> Self {
        self.volumes.push(VolumeEntry {
            name,
            lifetime,
            state: EntryState::Planned,
            owner: None,
        });
        self
    }

    /// Adds each object of `planned` that this record does not name, as
    /// planned, and takes the plan hash of `planned` as the plan of the
    /// latest operation. An object that this record already names keeps
    /// its state, its stop, its port and the plan it started from, which
    /// change only when phase starts it again, and an object that
    /// `planned` does not name stays, because it may still be running.
    ///
    /// The process of an app that may still be running uses what the app
    /// depended on when it started, so such an app keeps those dependencies
    /// and gains the ones of `planned`, until [`RunRecord::replace_depends`]
    /// leaves only the latter. Any other app takes the ones of `planned`.
    pub(crate) fn merge(&mut self, planned: Self) {
        self.plan_hash = planned.plan_hash;
        let live: Vec<bool> = planned
            .apps
            .iter()
            .map(|app| self.may_run(&app.name, &[]))
            .collect();
        let host = |a: &HostEntry, b: &HostEntry| a.app == b.app && a.process == b.process;
        Self::add_missing(&mut self.keepers, planned.keepers, host);
        Self::add_missing(&mut self.processes, planned.processes, host);
        Self::add_missing(&mut self.containers, planned.containers, |a, b| {
            a.app == b.app && a.process == b.process
        });
        Self::add_missing(&mut self.networks, planned.networks, |a, b| {
            a.name == b.name
        });
        Self::add_missing(&mut self.volumes, planned.volumes, |a, b| a.name == b.name);
        for (app, live) in planned.apps.into_iter().zip(live) {
            match self.apps.iter_mut().find(|known| known.name == app.name) {
                Some(known) if live => {
                    for depend in app.depends {
                        if !known.depends.contains(&depend) {
                            known.depends.push(depend);
                        }
                    }
                }
                Some(known) => known.depends = app.depends,
                None => self.apps.push(app),
            }
        }
    }

    /// Appends each entry of `planned` that no entry of `list` matches.
    fn add_missing<T>(list: &mut Vec<T>, planned: Vec<T>, same: impl Fn(&T, &T) -> bool) {
        for entry in planned {
            if !list.iter().any(|known| same(known, &entry)) {
                list.push(entry);
            }
        }
    }

    /// Returns the keeper and the process of each host process that the
    /// record names, either of which may be missing, in the record's order
    /// of keepers and then of the processes that no keeper names.
    pub(crate) fn host_pairs(&self) -> Vec<(Option<&HostEntry>, Option<&HostEntry>)> {
        let same = |a: &HostEntry, b: &HostEntry| a.app == b.app && a.process == b.process;
        let mut pairs: Vec<_> = self
            .keepers
            .iter()
            .map(|keeper| {
                let process = self.processes.iter().find(|process| same(keeper, process));
                (Some(keeper), process)
            })
            .collect();
        pairs.extend(
            self.processes
                .iter()
                .filter(|process| !self.keepers.iter().any(|keeper| same(keeper, process)))
                .map(|process| (None, Some(process))),
        );
        pairs
    }

    /// Returns the keeper and the entry of `process` of `app`, either of
    /// which may be missing.
    pub(crate) fn host_pair(
        &self,
        app: &AppName,
        process: &ProcessName,
    ) -> (Option<&HostEntry>, Option<&HostEntry>) {
        let same = |entry: &&HostEntry| &entry.app == app && &entry.process == process;
        (
            self.keepers.iter().find(same),
            self.processes.iter().find(same),
        )
    }

    /// Returns the state of the object `key`, or `None` when the record
    /// does not name it.
    pub(crate) fn state(&self, key: &ObjectKey) -> Option<EntryState> {
        match key {
            ObjectKey::Keeper(app, process) | ObjectKey::Process(app, process) => {
                let list = if matches!(key, ObjectKey::Keeper(..)) {
                    &self.keepers
                } else {
                    &self.processes
                };
                list.iter()
                    .find(|entry| &entry.app == app && &entry.process == process)
                    .map(|entry| entry.state)
            }
            ObjectKey::Container(app, process) => self
                .containers
                .iter()
                .find(|entry| &entry.app == app && &entry.process == process)
                .map(|entry| entry.state),
            ObjectKey::Network(name) => self
                .networks
                .iter()
                .find(|entry| &entry.name == name)
                .map(|entry| entry.state),
            ObjectKey::Volume(name) => self
                .volumes
                .iter()
                .find(|entry| &entry.name == name)
                .map(|entry| entry.state),
        }
    }

    /// Reports whether a host process's entry records an end that no stop
    /// request caused, which `status` shows as exited.
    pub(crate) fn holds_an_exit(&self) -> bool {
        self.processes
            .iter()
            .any(|entry| entry.ended.is_some_and(|ended| !ended.requested))
    }

    /// Reports whether a host process that `wanted` does not select holds
    /// an end that no stop request caused. `wanted` maps each selected app
    /// to its selected processes, or to `None` for all of them. A `down` or
    /// a sweep that leaves everything stopped removes the record, unless the
    /// `down` did not select a process that holds such an end, so `status`
    /// still shows that process as exited.
    pub(crate) fn holds_an_exit_outside(
        &self,
        wanted: &BTreeMap<&AppName, Option<BTreeSet<&ProcessName>>>,
    ) -> bool {
        self.processes.iter().any(|entry| {
            entry.ended.is_some_and(|ended| !ended.requested)
                && match wanted.get(&entry.app) {
                    None => true,
                    Some(None) => false,
                    Some(Some(only)) => !only.contains(&entry.process),
                }
        })
    }

    /// Reports whether every object is stopped, apart from volumes that
    /// outlive the run.
    pub(crate) fn all_stopped(&self) -> bool {
        let stopped = |state: EntryState| state == EntryState::Stopped;
        self.keepers.iter().all(|entry| stopped(entry.state))
            && self.processes.iter().all(|entry| stopped(entry.state))
            && self.containers.iter().all(|entry| stopped(entry.state))
            && self.networks.iter().all(|entry| stopped(entry.state))
            && self
                .volumes
                .iter()
                .all(|entry| entry.lifetime == VolumeLifetime::Workspace || stopped(entry.state))
    }
}
