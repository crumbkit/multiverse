//! One recorded host process to stop and what its end means, and the stop of
//! the recorded containers of one app.

use std::time::Instant;

use crate::engine::containers::{ContainerStop, ContainerStopped};
use crate::engine::host::{HostStop, HostStopped};
use crate::engine::run::Engine;
use crate::engine::run::ports::{LookupFailed, PortHolder, port_holder};
use crate::error::PhaseError;
use crate::name::{AppName, ProcessName};
use crate::plan::restart::Stop;
use crate::record::run::{ContainerEntry, HostProcess, Listen, ObjectKey};
use crate::record::store::Journal;
use crate::report::Note;

/// A host process to stop: its keeper and itself as the record names them,
/// and how it stops.
#[derive(Clone, Debug)]
pub(in crate::engine::run) struct Target {
    /// The app.
    pub(in crate::engine::run) app: AppName,
    /// The process.
    pub(in crate::engine::run) process: ProcessName,
    /// The keeper, or `None` when it never started.
    pub(in crate::engine::run) keeper: Option<HostProcess>,
    /// The process, or `None` when it never started.
    pub(in crate::engine::run) host: Option<HostProcess>,
    /// How the process stops.
    pub(in crate::engine::run) stop: Stop,
    /// The port it listens on, or `None`.
    pub(in crate::engine::run) listen: Option<Listen>,
}

/// How a stop of one [`Target`] ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::engine::run) enum Stopped {
    /// Nothing of the keeper or the process is left.
    Stopped,
    /// phase left something that it could not stop or could not prove is
    /// its own, and the record keeps it.
    Left,
}

impl Target {
    /// Returns the keys of the target's keeper and process that `journal`'s
    /// record names.
    pub(super) fn keys(&self, journal: &Journal<'_>) -> Vec<ObjectKey> {
        [
            ObjectKey::Keeper(self.app.clone(), self.process.clone()),
            ObjectKey::Process(self.app.clone(), self.process.clone()),
        ]
        .into_iter()
        .filter(|key| {
            journal
                .record()
                .is_some_and(|record| record.state(key).is_some())
        })
        .collect()
    }

    /// Returns what the engine's host runner is asked to stop.
    pub(super) fn host_stop(&self, engine: &Engine<'_>) -> HostStop<'_> {
        HostStop {
            keeper: self.keeper.as_ref(),
            app: self.host.as_ref(),
            signal: self.stop.signal,
            grace: self.stop.grace,
            kill_wait: engine.settings.kill_wait,
        }
    }

    /// Returns what the end `how` of the target's stop leaves, and adds what
    /// it means for a person to `notes`. Once the process is gone, it checks
    /// the process's port, and notes a process that still holds it.
    pub(super) fn conclude(
        &self,
        engine: &Engine<'_>,
        how: HostStopped,
        notes: &mut Vec<Note>,
    ) -> Stopped {
        let process = self.process.clone();
        notes.push(match how {
            HostStopped::Stopped | HostStopped::AlreadyGone => {
                notes.extend(self.held_port(engine));
                return Stopped::Stopped;
            }
            HostStopped::NotOurs => Note::not_ours(process),
            HostStopped::GroupUnverified { group } => Note::group_unverified(process, group),
            HostStopped::Unstoppable { group } => Note::unstoppable(process, group),
        });
        Stopped::Left
    }

    /// Returns the note of a process that listens on the target's port, or
    /// of a lookup that failed, or `None` when the port is free.
    fn held_port(&self, engine: &Engine<'_>) -> Option<Note> {
        let listen = self.listen.as_ref()?;
        let group = self.host.as_ref().map_or(0, |host| host.group);
        let (process, port) = (self.process.clone(), listen.name.clone());
        match port_holder(engine.host, group, listen.port, LookupFailed::Report) {
            PortHolder::Free => None,
            PortHolder::Group(pid) | PortHolder::Other(pid) => Some(Note::detached_listener(
                process,
                port,
                pid.into_iter().collect(),
            )),
            PortHolder::Unknown(error) => {
                Some(Note::listener_unknown(process, port, error.to_string()))
            }
        }
    }
}

/// Stops the recorded `containers` of `app` through the engine's container
/// runner, in reverse of their order in the record, which is dependency
/// order, records each one that is gone, and reports whether all are. A
/// container that Docker may still be creating stays recorded as stopping.
///
/// # Errors
///
/// Returns the container runner's first failure, after it records each
/// container that is gone, and the errors of writing the record. Without
/// such a failure, it returns [`PhaseError::Creating`] for the first
/// container that Docker may still be creating.
pub(in crate::engine::run) fn stop_containers(
    engine: &Engine<'_>,
    journal: &mut Journal<'_>,
    app: &AppName,
    containers: &[ContainerEntry],
    deadline: Instant,
) -> Result<bool, PhaseError> {
    let workspace = containers
        .first()
        .and_then(|_| journal.record().map(|record| record.workspace.clone()));
    let Some(workspace) = workspace else {
        return Ok(true);
    };
    let creating: Vec<ProcessName> = containers
        .iter()
        .filter(|entry| journal.may_be_creating(entry))
        .map(|entry| entry.process.clone())
        .collect();
    let keys: Vec<ObjectKey> = containers
        .iter()
        .map(|entry| ObjectKey::Container(app.clone(), entry.process.clone()))
        .collect();
    journal.stopping_all(&keys)?;
    let stopped = engine.containers.stop(&ContainerStop {
        workspace: &workspace,
        app,
        containers,
        creating: &creating,
        deadline,
    });
    let mut all = true;
    let mut gone = Vec::new();
    let mut failure = None;
    let mut still_creating = None;
    for (process, how) in stopped {
        match how {
            Ok(ContainerStopped::Stopped | ContainerStopped::AlreadyGone) => {
                gone.push(ObjectKey::Container(app.clone(), process));
            }
            Ok(ContainerStopped::Unstoppable) => all = false,
            Ok(ContainerStopped::Creating) => {
                still_creating.get_or_insert(PhaseError::Creating {
                    app: app.clone(),
                    process,
                });
            }
            Err(error) => {
                all = false;
                failure.get_or_insert(error);
            }
        }
    }
    journal.stopped_all(&gone)?;
    match failure.or(still_creating) {
        Some(error) => Err(error),
        None => Ok(all),
    }
}
