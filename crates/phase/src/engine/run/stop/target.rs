//! One recorded host process to stop and what its end means.

use crate::engine::host::{HostStop, HostStopped};
use crate::engine::run::Engine;
use crate::engine::run::ports::{LookupFailed, PortHolder, port_holder};
use crate::name::{AppName, ProcessName};
use crate::plan::restart::Stop;
use crate::record::run::{HostProcess, Listen, ObjectKey};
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
