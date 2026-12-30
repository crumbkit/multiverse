//! Stops several units, those that do not depend on each other at the same
//! time, with one thread and one journal.
//!
//! The thread begins the stop of every host process that no unit still to
//! stop depends on, then looks once at each one that is stopping, and
//! repeats, so one that a unit was waiting for can end while others still
//! take their grace. A docker call blocks the thread, so containers stop one
//! app at a time, after the host processes that can stop have been asked to.
//! A look that such a call delays gives a process more time and never less.
//!
//! One write records every host process that is about to be signalled, and
//! it comes before the first of those signals. One write records those that a
//! round of looks found gone.

use std::time::Instant;

use super::target::{Stopped, Target, stop_containers};
use crate::clock::{POLL_INTERVAL, deadline_in, now, pause};
use crate::engine::host::{HostStopped, HostStopping};
use crate::engine::run::Engine;
use crate::engine::run::order::stops_after;
use crate::error::PhaseError;
use crate::name::AppName;
use crate::plan::restart::DEFAULT_STOP_GRACE;
use crate::record::run::{ContainerEntry, ObjectKey};
use crate::record::store::Journal;
use crate::report::Note;

/// One step of a stop.
pub(in crate::engine::run) enum Unit {
    /// Stops a host process and its keeper.
    Host(Target),
    /// Forgets the completions of these oneshots of the app.
    Completions(AppName, Vec<ObjectKey>),
    /// Stops these containers of the app.
    Containers(AppName, Vec<ContainerEntry>),
}

impl Unit {
    /// Returns the app that the unit belongs to.
    pub(in crate::engine::run) const fn app(&self) -> &AppName {
        match self {
            Self::Host(target) => &target.app,
            Self::Completions(app, _) | Self::Containers(app, _) => app,
        }
    }
}

/// When the stop of a unit gives up its first wait.
#[derive(Clone, Copy)]
pub(in crate::engine::run) enum StopBy {
    /// At this time, whichever unit it is.
    Deadline(Instant),
    /// Once the unit's grace and twice the kill wait have passed since its
    /// own stop began.
    OwnGrace,
}

impl StopBy {
    /// Returns when the stop of `unit`, which begins now, gives up.
    fn deadline(self, engine: &Engine<'_>, unit: &Unit) -> Instant {
        let grace = match (self, unit) {
            (Self::Deadline(deadline), _) => return deadline,
            (Self::OwnGrace, Unit::Host(target)) => target.stop.grace,
            (Self::OwnGrace, Unit::Completions(..) | Unit::Containers(..)) => DEFAULT_STOP_GRACE,
        };
        deadline_in(grace.saturating_add(engine.settings.kill_wait.saturating_mul(2)))
    }
}

/// What happens to the units that have not begun to stop when one fails.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::engine::run) enum AfterFailure {
    /// A failure of a host process or of the record begins no further stop.
    /// A failure of a container keeps no other unit running.
    Halt,
    /// Every unit is still stopped.
    GoOn,
}

/// How the stop of one unit ended.
pub(in crate::engine::run) struct End {
    /// Whether it left something, or why it failed.
    pub(in crate::engine::run) how: Result<Stopped, PhaseError>,
    /// What it found.
    pub(in crate::engine::run) notes: Vec<Note>,
    /// When it ended.
    pub(in crate::engine::run) at: Instant,
}

/// Where the stop of one unit is.
enum Stage<'u> {
    /// It has not begun.
    Waits,
    /// It goes on, and the write before its signal failed with this error.
    Stops(Box<dyn HostStopping + 'u>, Option<PhaseError>),
    /// It has ended.
    Ended(End),
}

/// Stops `units`, which are in the order in which one after another would
/// stop them, and returns how each stop ended, in the same order. A unit
/// begins to stop once every earlier unit that [`stops_after`] names has
/// ended, also when that one was left running. The end is `None` for a unit
/// that `failure` kept from stopping. Stops that have begun are always
/// looked at until they end.
///
/// A record that cannot be written does not keep phase from stopping the
/// processes. The record still names them as running, which is safe. The
/// error of a write that covers several units is the end of the first of
/// them.
pub(in crate::engine::run) fn stop_together(
    engine: &Engine<'_>,
    journal: &mut Journal<'_>,
    units: &[Unit],
    by: StopBy,
    failure: AfterFailure,
) -> Vec<Option<End>> {
    let apps: Vec<&AppName> = units.iter().map(Unit::app).collect();
    let mut round = Round {
        engine,
        units,
        after: stops_after(journal.record(), &apps),
        stages: units.iter().map(|_| Stage::Waits).collect(),
        by,
        failure,
        halted: false,
    };
    while round.turn(journal) {}
    round
        .stages
        .into_iter()
        .map(|stage| match stage {
            Stage::Ended(end) => Some(end),
            Stage::Waits | Stage::Stops(..) => None,
        })
        .collect()
}

/// The stops of several units in progress.
struct Round<'u, 'e> {
    /// The engine.
    engine: &'u Engine<'e>,
    /// The units.
    units: &'u [Unit],
    /// The units that each unit waits for.
    after: Vec<Vec<usize>>,
    /// Where the stop of each unit is.
    stages: Vec<Stage<'u>>,
    /// When each stop gives up.
    by: StopBy,
    /// What a failure does to the units that have not begun.
    failure: AfterFailure,
    /// Whether a failure keeps the units that have not begun from stopping.
    halted: bool,
}

impl<'u> Round<'u, '_> {
    /// Begins every stop that can begin, looks once at each host process
    /// that is stopping, and pauses when nothing ended. It reports whether
    /// anything was left to do.
    fn turn(&mut self, journal: &mut Journal<'_>) -> bool {
        let ready = self.ready();
        let stopping = |stage: &Stage<'_>| matches!(stage, Stage::Stops(..));
        if ready.is_empty() && !self.stages.iter().any(stopping) {
            return false;
        }
        let ended = self.ended();
        let units = self.units;
        let mut hosts = Vec::new();
        let mut containers = None;
        for at in ready {
            match units.get(at) {
                Some(Unit::Host(target)) => hosts.push((at, target)),
                Some(Unit::Completions(_, keys)) => {
                    let forgotten = keys.iter().try_for_each(|key| {
                        journal.clear_completion(key)?;
                        Ok(())
                    });
                    self.end(at, forgotten.map(|()| Stopped::Stopped), Vec::new());
                }
                Some(Unit::Containers(app, entries)) if containers.is_none() => {
                    containers = Some((at, app, entries));
                }
                Some(Unit::Containers(..)) | None => {}
            }
        }
        if !self.halted {
            self.begin(journal, &hosts);
        }
        self.look(journal);
        if let Some((at, app, entries)) = containers.filter(|_| !self.halted) {
            let deadline = self.deadline(at);
            let stopped = stop_containers(self.engine, journal, app, entries, deadline);
            let how = stopped.map(|all| if all { Stopped::Stopped } else { Stopped::Left });
            self.set(at, Stage::ended(how, Vec::new()));
        }
        if self.ended() == ended {
            pause(POLL_INTERVAL);
        }
        true
    }

    /// Returns the units that can begin to stop.
    fn ready(&self) -> Vec<usize> {
        if self.halted {
            return Vec::new();
        }
        let ended = |at: &usize| matches!(self.stages.get(*at), Some(Stage::Ended(_)));
        self.stages
            .iter()
            .zip(&self.after)
            .enumerate()
            .filter(|(_, (stage, after))| matches!(stage, Stage::Waits) && after.iter().all(ended))
            .map(|(at, _)| at)
            .collect()
    }

    /// Returns how many stops have ended.
    fn ended(&self) -> usize {
        self.stages
            .iter()
            .filter(|stage| matches!(stage, Stage::Ended(_)))
            .count()
    }

    /// Records the host processes `hosts` as stopping, then begins the stop
    /// of each.
    fn begin(&mut self, journal: &mut Journal<'_>, hosts: &[(usize, &'u Target)]) {
        let keys: Vec<ObjectKey> = hosts
            .iter()
            .flat_map(|(_, target)| target.keys(journal))
            .collect();
        let mut unwritten = journal.stopping_all(&keys).err();
        if unwritten.is_some() {
            self.failed();
        }
        for (at, target) in hosts {
            let deadline = self.deadline(*at);
            let begun = self
                .engine
                .host
                .begin_stop(target.host_stop(self.engine), deadline);
            match (begun, unwritten.take()) {
                (Ok(stopping), unwritten) => self.set(*at, Stage::Stops(stopping, unwritten)),
                (Err(error), unwritten) => {
                    self.end(*at, Err(unwritten.unwrap_or(error)), Vec::new());
                }
            }
        }
    }

    /// Looks once at each host process that is stopping, and records those
    /// that are gone as stopped.
    fn look(&mut self, journal: &mut Journal<'_>) {
        let mut over: Vec<(usize, &'u Target, HostStopped, Option<PhaseError>)> = Vec::new();
        let mut failed = Vec::new();
        for (at, (stage, unit)) in self.stages.iter_mut().zip(self.units).enumerate() {
            let (Stage::Stops(stopping, unwritten), Unit::Host(target)) = (stage, unit) else {
                continue;
            };
            match stopping.look() {
                Ok(None) => {}
                Ok(Some(how)) => over.push((at, target, how, unwritten.take())),
                Err(error) => failed.push((at, unwritten.take().unwrap_or(error))),
            }
        }
        for (at, error) in failed {
            self.end(at, Err(error), Vec::new());
        }
        let gone: Vec<ObjectKey> = over
            .iter()
            .filter(|(_, _, how, _)| matches!(how, HostStopped::Stopped | HostStopped::AlreadyGone))
            .flat_map(|(_, target, _, _)| target.keys(journal))
            .collect();
        let mut unrecorded = journal.stopped_all(&gone).err();
        for (at, target, how, unwritten) in over {
            let mut notes = Vec::new();
            let stopped = target.conclude(self.engine, how, &mut notes);
            // The write fails for the processes that are gone, so a process
            // that was left does not take its error.
            let error = unwritten.or_else(|| match stopped {
                Stopped::Stopped => unrecorded.take(),
                Stopped::Left => None,
            });
            self.end(at, error.map_or(Ok(stopped), Err), notes);
        }
    }

    /// Returns when the stop of the unit `at`, which begins now, gives up.
    fn deadline(&self, at: usize) -> Instant {
        self.units
            .get(at)
            .map_or_else(now, |unit| self.by.deadline(self.engine, unit))
    }

    /// Records that the unit `at` ended as `how`, where a failure is one of
    /// a host process or of the record.
    fn end(&mut self, at: usize, how: Result<Stopped, PhaseError>, notes: Vec<Note>) {
        if how.is_err() {
            self.failed();
        }
        self.set(at, Stage::ended(how, notes));
    }

    /// Keeps the units that have not begun from stopping when a failure
    /// does so.
    fn failed(&mut self) {
        self.halted |= self.failure == AfterFailure::Halt;
    }

    /// Moves the unit `at` to `stage`.
    fn set(&mut self, at: usize, stage: Stage<'u>) {
        if let Some(slot) = self.stages.get_mut(at) {
            *slot = stage;
        }
    }
}

impl Stage<'_> {
    /// Returns the stage of a stop that ends now as `how`.
    fn ended(how: Result<Stopped, PhaseError>, notes: Vec<Note>) -> Self {
        Self::Ended(End {
            how,
            notes,
            at: now(),
        })
    }
}

/// Stops the one host process `target` as [`stop_together`] does, giving up
/// its first wait at `deadline`, and adds what it found to `notes`.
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
    let units = [Unit::Host(target.clone())];
    let by = StopBy::Deadline(deadline);
    let ends = stop_together(engine, journal, &units, by, AfterFailure::GoOn);
    let mut how = Ok(Stopped::Stopped);
    for end in ends.into_iter().flatten() {
        notes.extend(end.notes);
        how = end.how;
    }
    how
}
