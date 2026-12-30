//! The fake process table and the fake Docker of the tests.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::time::Duration;

use rustix::process::Signal;

use super::workspace;
use crate::engine::container::{ContainerState, Identity as WorkspaceIdentity};
use crate::engine::host::{Holder, HostRunner, HostStop, HostStopping};
use crate::engine::keeper::{BeforeGo, Failed, Kept, Launch};
use crate::engine::probe::FollowedLog;
use crate::error::PhaseError;
use crate::record::docker::{
    Docker, DockerError, DockerId, DockerKind, DockerObject, SeenContainer,
};
use crate::record::process::{self, Identity, Processes, Start};
use crate::record::run::HostProcess;

/// A process of the fake process table.
#[derive(Clone, Debug)]
pub(crate) struct FakeProcess {
    /// What the table holds at its pid.
    pub(crate) start: Start,
    /// The signal that ends it, or `None` for a process that no signal
    /// ends. `KILL` ends a process that `TERM` ends.
    pub(crate) ends_on: Option<Signal>,
    /// For a group leader, whether it leaves members in its group when it
    /// ends, and the signal to the group that ends them, as in
    /// [`FakeProcesses::leaderless`].
    pub(crate) leaves: Option<Option<Signal>>,
}

/// A fake process table.
#[derive(Debug, Default)]
pub(crate) struct FakeProcesses {
    /// The processes by pid.
    pub(crate) processes: RefCell<BTreeMap<u32, FakeProcess>>,
    /// The id of the current boot.
    pub(crate) boot_id: Option<String>,
    /// Each pid that was signalled, with the signal, in order.
    pub(crate) signals: RefCell<Vec<(u32, Signal)>>,
    /// The groups whose leader has ended and that still have members, by
    /// id, with the signal that ends the members, or `None` when no signal
    /// does.
    pub(crate) leaderless: RefCell<BTreeMap<u32, Option<Signal>>>,
}

impl FakeProcesses {
    /// Adds the process `pid`, whose table entry is `start`, which `ends_on`
    /// ends.
    pub(crate) fn with(self, pid: u32, start: Start, ends_on: Option<Signal>) -> Self {
        self.processes.borrow_mut().insert(
            pid,
            FakeProcess {
                start,
                ends_on,
                leaves: None,
            },
        );
        self
    }

    /// Adds the group leader `pid`, as [`FakeProcesses::with`] does, which
    /// leaves members in its group when it ends, and `KILL` to the group
    /// ends them.
    pub(crate) fn with_leaving(self, pid: u32, start: Start, ends_on: Signal) -> Self {
        self.processes.borrow_mut().insert(
            pid,
            FakeProcess {
                start,
                ends_on: Some(ends_on),
                leaves: Some(Some(Signal::KILL)),
            },
        );
        self
    }

    /// Adds the group `group`, whose leader has ended and whose members
    /// `ends_on` ends.
    pub(crate) fn with_leaderless(self, group: u32, ends_on: Option<Signal>) -> Self {
        self.leaderless.borrow_mut().insert(group, ends_on);
        self
    }
}

impl Processes for FakeProcesses {
    fn start_time(&self, pid: u32) -> Result<Start, PhaseError> {
        Ok(self
            .processes
            .borrow()
            .get(&pid)
            .map_or(Start::Absent, |found| found.start))
    }

    fn boot_id(&self) -> Result<Option<String>, PhaseError> {
        Ok(self.boot_id.clone())
    }

    fn group_exists(&self, group: u32) -> bool {
        self.processes.borrow().contains_key(&group)
            || self.leaderless.borrow().contains_key(&group)
    }

    fn reap(&self, _pid: u32) {}

    fn signal(&self, host: &HostProcess, signal: Signal) -> Result<(), PhaseError> {
        self.signals.borrow_mut().push((host.pid, signal));
        let mut processes = self.processes.borrow_mut();
        let ends = processes.get(&host.pid).is_some_and(|found| {
            found.ends_on == Some(signal) || (signal == Signal::KILL && found.ends_on.is_some())
        });
        if ends && let Some(ended) = processes.remove(&host.pid) {
            if let Some(members) = ended.leaves {
                self.leaderless.borrow_mut().insert(host.pid, members);
            }
            return Ok(());
        }
        let mut leaderless = self.leaderless.borrow_mut();
        let members_end = leaderless
            .get(&host.group)
            .is_some_and(|ends_on| *ends_on == Some(signal));
        if host.group == host.pid && members_end {
            leaderless.remove(&host.group);
        }
        Ok(())
    }
}

/// The fake process table stops and identifies processes as the system
/// runner does, and starts, follows and finds nothing.
impl HostRunner for FakeProcesses {
    fn launch(&self, launch: &Launch<'_>, _before_go: BeforeGo<'_>) -> Result<Kept, Failed> {
        Err(PhaseError::KeeperUnstartable {
            app: launch.args.app().clone(),
            process: launch.args.process().clone(),
            reason: "the fake process table starts nothing".to_owned(),
        }
        .into())
    }

    fn begin_stop<'a>(
        &'a self,
        stop: HostStop<'a>,
        deadline: std::time::Instant,
    ) -> Result<Box<dyn HostStopping + 'a>, PhaseError> {
        process::begin_stop(self, stop, deadline)
    }

    fn identity(&self, host: &HostProcess) -> Result<Identity, PhaseError> {
        process::identify(self, host)
    }

    fn follow_log(&self, _: &std::path::Path, _: u64) -> Result<FollowedLog, PhaseError> {
        Err(PhaseError::ProcessTable {
            message: "the fake process table follows no log".to_owned(),
        })
    }

    fn port_in_use(&self, _port: u16) -> Result<bool, PhaseError> {
        Ok(false)
    }

    fn listener(&self, _group: u32, _port: u16) -> Result<Option<Holder>, PhaseError> {
        Ok(None)
    }
}

/// A Docker object of the fake Docker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FakeObject {
    /// The kind.
    pub(crate) kind: DockerKind,
    /// The name.
    pub(crate) name: String,
    /// The id.
    pub(crate) id: String,
    /// The value of phase's workspace label, or `None` for an object
    /// without it.
    pub(crate) workspace: Option<String>,
    /// The value of phase's run-record label, or `None` for an object
    /// that matches any run record.
    pub(crate) run_record: Option<String>,
    /// The state of a container, running unless a test says otherwise.
    pub(crate) state: ContainerState,
    /// When Docker last started a container, as Docker prints it, which
    /// is a fixed time unless a test says otherwise. `None` stands for a
    /// time that phase cannot read.
    pub(crate) started_at: Option<String>,
}

/// A fake Docker that holds objects in memory.
#[derive(Debug, Default)]
pub(crate) struct FakeDocker {
    /// The objects that exist.
    pub(crate) objects: RefCell<Vec<FakeObject>>,
    /// When true, every call fails, as when the daemon does not answer.
    pub(crate) down: bool,
    /// When true, `remove` succeeds and leaves the object, as a daemon
    /// that fails to remove it does.
    pub(crate) stubborn: bool,
    /// When true, `remove` fails as a daemon that refuses it does.
    pub(crate) refuses: bool,
    /// The ids that `remove` was called with.
    pub(crate) removed: RefCell<Vec<String>>,
    /// The workspace ids and run-record paths whose volume-owner helpers
    /// `remove_volume_helpers` was asked to remove.
    pub(crate) helpers_removed: RefCell<Vec<(String, String)>>,
}

impl FakeDocker {
    /// Adds the object of `kind` named `name` with the id `id`, labelled
    /// with the tests' workspace.
    pub(crate) fn with(self, kind: DockerKind, name: &str, id: &str) -> Self {
        self.labelled(kind, name, id, Some(workspace().as_str()))
    }

    /// Adds the object of `kind` named `name` with the id `id`, whose
    /// workspace label is `label`.
    pub(crate) fn labelled(
        self,
        kind: DockerKind,
        name: &str,
        id: &str,
        label: Option<&str>,
    ) -> Self {
        self.objects.borrow_mut().push(FakeObject {
            kind,
            name: name.to_owned(),
            id: id.to_owned(),
            workspace: label.map(str::to_owned),
            run_record: None,
            state: ContainerState::Running,
            started_at: Some("2026-11-05T10:00:00Z".to_owned()),
        });
        self
    }

    /// Gives the object whose id is `id` the run-record label `run_record`.
    pub(crate) fn run_record(self, id: &str, run_record: &str) -> Self {
        for object in self.objects.borrow_mut().iter_mut() {
            if object.id == id {
                object.run_record = Some(run_record.to_owned());
            }
        }
        self
    }

    /// Sets when Docker last started the container whose id is `id`.
    pub(crate) fn started_at(self, id: &str, started_at: Option<&str>) -> Self {
        for object in self.objects.borrow_mut().iter_mut() {
            if object.id == id {
                object.started_at = started_at.map(str::to_owned);
            }
        }
        self
    }

    /// Sets the state of the container whose id is `id`.
    pub(crate) fn in_state(self, id: &str, state: ContainerState) -> Self {
        for object in self.objects.borrow_mut().iter_mut() {
            if object.id == id {
                object.state = state;
            }
        }
        self
    }

    /// Returns the failure of a daemon that does not answer.
    fn failure() -> DockerError {
        DockerError::unavailable("Cannot connect to the Docker daemon".to_owned())
    }

    /// Returns the object that [`Docker::find`] matches `object` with.
    fn matching(&self, object: &DockerObject<'_>) -> Result<Option<FakeObject>, DockerError> {
        if self.down {
            return Err(Self::failure());
        }
        let label = object.identity.id.as_str();
        let run_record = object.identity.run_record.to_string_lossy();
        Ok(self
            .objects
            .borrow()
            .iter()
            .find(|found| {
                found.kind == object.kind
                    && found
                        .run_record
                        .as_deref()
                        .is_none_or(|labelled| labelled == run_record)
                    && object.id.map_or(
                        found.name == object.name.as_str()
                            && found.workspace.as_deref() == Some(label),
                        |id| found.id == id.as_str(),
                    )
            })
            .cloned())
    }
}

impl Docker for FakeDocker {
    fn find(&self, object: &DockerObject<'_>) -> Result<Option<DockerId>, DockerError> {
        let found = self.matching(object)?;
        Ok(found.map(|found| DockerId::printed(found.kind, &found.id)))
    }

    fn name_taken(&self, object: &DockerObject<'_>) -> Result<bool, DockerError> {
        if self.down {
            return Err(Self::failure());
        }
        Ok(self
            .objects
            .borrow()
            .iter()
            .any(|found| found.kind == object.kind && found.name == object.name.as_str()))
    }

    fn container_seen(
        &self,
        object: &DockerObject<'_>,
    ) -> Result<Option<SeenContainer>, DockerError> {
        Ok(self
            .matching(object)?
            .map(|found| SeenContainer::new(found.state, Some(0), found.started_at.clone())))
    }

    fn remove(&self, id: &DockerId, _wait: Duration) -> Result<(), DockerError> {
        let text = id.as_str();
        if self.down {
            return Err(Self::failure());
        }
        if self.refuses {
            return Err(DockerError::refused(format!("container {text} is in use")));
        }
        self.removed.borrow_mut().push(text.to_owned());
        if !self.stubborn {
            self.objects
                .borrow_mut()
                .retain(|found| DockerId::printed(found.kind, &found.id) != *id);
        }
        Ok(())
    }

    fn remove_volume_helpers(&self, identity: &WorkspaceIdentity) -> Result<(), DockerError> {
        if self.down {
            return Err(Self::failure());
        }
        self.helpers_removed.borrow_mut().push((
            identity.id.as_str().to_owned(),
            identity.run_record.to_string_lossy().into_owned(),
        ));
        Ok(())
    }
}

/// A Docker whose every call fails, so a record that names a Docker object
/// makes `sweep` fail, and `sweep` never reports such an object as gone.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Unreachable;

impl Unreachable {
    /// Returns the failure of every call.
    fn failure() -> DockerError {
        DockerError::unavailable("the test's Docker does not answer".to_owned())
    }
}

impl Docker for Unreachable {
    fn find(&self, _object: &DockerObject<'_>) -> Result<Option<DockerId>, DockerError> {
        Err(Self::failure())
    }

    fn name_taken(&self, _object: &DockerObject<'_>) -> Result<bool, DockerError> {
        Err(Self::failure())
    }

    fn container_seen(
        &self,
        _object: &DockerObject<'_>,
    ) -> Result<Option<SeenContainer>, DockerError> {
        Err(Self::failure())
    }

    fn remove(&self, _id: &DockerId, _wait: Duration) -> Result<(), DockerError> {
        Err(Self::failure())
    }

    fn remove_volume_helpers(&self, _identity: &WorkspaceIdentity) -> Result<(), DockerError> {
        Err(Self::failure())
    }
}
