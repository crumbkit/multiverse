//! Stops one recorded host process or the recorded containers of one app, and
//! records each step.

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

/// Stops `target` through the engine's host runner, giving up its first
/// wait at `deadline`, records each step in `journal`, and adds what it
/// found to `notes`.
///
/// A record that cannot be written does not keep phase from stopping the
/// process. The record still names the process as running, which is safe,
/// and `stop_target` returns the first write error after the stop.
///
/// # Errors
///
/// Returns the first error of writing the record, and
/// [`PhaseError::ProcessTable`] when the process table cannot be read or a
/// signal cannot be sent.
pub(in crate::engine::run) fn stop_target(
    engine: &Engine<'_>,
    journal: &mut Journal<'_>,
    target: &Target,
    deadline: Instant,
    notes: &mut Vec<Note>,
) -> Result<Stopped, PhaseError> {
    let keys = [
        ObjectKey::Keeper(target.app.clone(), target.process.clone()),
        ObjectKey::Process(target.app.clone(), target.process.clone()),
    ];
    let named: Vec<&ObjectKey> = keys
        .iter()
        .filter(|key| {
            journal
                .record()
                .is_some_and(|record| record.state(key).is_some())
        })
        .collect();
    let mut first_error = None;
    for key in &named {
        if let Err(error) = journal.stopping(key) {
            first_error.get_or_insert(error);
        }
    }
    let stopped = stop_host(engine, journal, target, deadline, notes, &named);
    match (first_error, stopped) {
        (Some(error), _) | (None, Err(error)) => Err(error),
        (None, Ok(stopped)) => Ok(stopped),
    }
}

/// Stops `target` through the engine's host runner, and records the
/// entries `named` as stopped once it is gone.
fn stop_host(
    engine: &Engine<'_>,
    journal: &mut Journal<'_>,
    target: &Target,
    deadline: Instant,
    notes: &mut Vec<Note>,
    named: &[&ObjectKey],
) -> Result<Stopped, PhaseError> {
    let stop = HostStop {
        keeper: target.keeper.as_ref(),
        app: target.host.as_ref(),
        signal: target.stop.signal,
        grace: target.stop.grace,
        kill_wait: engine.settings.kill_wait,
    };
    match engine.host.stop(&stop, deadline)? {
        HostStopped::Stopped | HostStopped::AlreadyGone => {
            for key in named {
                journal.stopped(key)?;
            }
            if let Some(listen) = &target.listen {
                let group = target.host.as_ref().map_or(0, |host| host.group);
                match port_holder(engine.host, group, listen.port, LookupFailed::Report) {
                    PortHolder::Free => {}
                    PortHolder::Group(pid) | PortHolder::Other(pid) => {
                        notes.push(Note::detached_listener(
                            target.process.clone(),
                            listen.name.clone(),
                            pid.into_iter().collect(),
                        ));
                    }
                    PortHolder::Unknown(error) => notes.push(Note::listener_unknown(
                        target.process.clone(),
                        listen.name.clone(),
                        error.to_string(),
                    )),
                }
            }
            Ok(Stopped::Stopped)
        }
        HostStopped::NotOurs => {
            notes.push(Note::not_ours(target.process.clone()));
            Ok(Stopped::Left)
        }
        HostStopped::GroupUnverified { group } => {
            notes.push(Note::group_unverified(target.process.clone(), group));
            Ok(Stopped::Left)
        }
        HostStopped::Unstoppable { group } => {
            notes.push(Note::unstoppable(target.process.clone(), group));
            Ok(Stopped::Left)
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
    for entry in containers {
        journal.stopping(&ObjectKey::Container(app.clone(), entry.process.clone()))?;
    }
    let stopped = engine.containers.stop(&ContainerStop {
        workspace: &workspace,
        app,
        containers,
        creating: &creating,
        deadline,
    });
    let mut all = true;
    let mut failure = None;
    let mut still_creating = None;
    for (process, how) in stopped {
        match how {
            Ok(ContainerStopped::Stopped | ContainerStopped::AlreadyGone) => {
                journal.stopped(&ObjectKey::Container(app.clone(), process))?;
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
    match failure.or(still_creating) {
        Some(error) => Err(error),
        None => Ok(all),
    }
}
