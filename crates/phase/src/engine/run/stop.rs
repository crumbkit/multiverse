//! `down`, and the choice of what it and `restart` stop. The `together`
//! module makes the stops, those of `up` too, and says which overlap.
//!
//! `down` reads what to stop from the run record alone, so it needs no
//! plan. It stops each selected app before the apps that it depends on, and
//! apps that do not depend on each other at the same time. It stops the
//! processes of one app one after another, in the reverse of their start
//! order. It treats a keeper and its process as one pair, which may still
//! run while either entry is not `stopped`: a keeper that waits to restart
//! its app has recorded the app as stopped while the keeper itself runs.
//! It records each entry as `stopping` before it acts and `stopped` once
//! the host runner has checked that it is gone. A process
//! that phase cannot prove is its own, or that survives `KILL`, keeps its
//! entry, and the report notes it. After a process's group is gone, `down`
//! checks its port, and notes a process that still holds it without
//! signalling that process. It forgets the completion of each selected
//! oneshot, as [`forget_completion`] does without a stop. The record is
//! removed once everything in it is stopped.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Instant;

use crate::engine::run::Engine;
use crate::engine::run::order::stopping_order;
use crate::error::PhaseError;
use crate::name::{AppName, ProcessName, WorkspaceId};
use crate::plan::ProcessPlan;
use crate::record::process::Identity;
use crate::record::run::{EntryState, HostEntry, ObjectKey, RunRecord};
use crate::record::store::{Journal, RunStore};
use crate::report::{AppOutcome, AppReport, Report};
use crate::select::Selection;

mod target;
mod together;

pub(super) use target::{Stopped, Target, stop_containers};
pub(super) use together::{AfterFailure, End, StopBy, Unit, stop_target, stop_together};

/// Returns the target of the record's `keeper` and `process` entries of
/// one host process, naming each one that is not stopped, or `None` when
/// both are missing.
pub(super) fn target_of(keeper: Option<&HostEntry>, process: Option<&HostEntry>) -> Option<Target> {
    let named = keeper.or(process)?;
    let live = |entry: Option<&HostEntry>| {
        entry
            .filter(|entry| entry.live())
            .and_then(|entry| entry.host.clone())
    };
    Some(Target {
        app: named.app.clone(),
        process: named.process.clone(),
        keeper: live(keeper),
        host: live(process),
        stop: process.and_then(|entry| entry.stop).unwrap_or_default(),
        listen: process.and_then(|entry| entry.listen.clone()),
    })
}

/// Returns the targets of the `processes` of `app` whose keeper or process
/// `record` names as not stopped and is still one that phase started, in
/// the order of `processes`.
///
/// # Errors
///
/// Returns [`PhaseError::ProcessTable`] when the process table cannot be
/// read.
pub(super) fn running_targets(
    engine: &Engine<'_>,
    record: Option<&RunRecord>,
    app: &AppName,
    processes: &[&ProcessPlan],
) -> Result<Vec<Target>, PhaseError> {
    let Some(record) = record else {
        return Ok(Vec::new());
    };
    let mut targets = Vec::new();
    for process in processes {
        let (keeper, entry) = record.host_pair(app, &process.name);
        let Some(target) = target_of(keeper, entry) else {
            continue;
        };
        let mut ours = false;
        // A group whose leader has gone is a target too, so the stop
        // decides whether anything proves it ours and notes it when not.
        for host in [&target.keeper, &target.host].into_iter().flatten() {
            ours |= matches!(
                engine.host.identity(host)?,
                Identity::Ours | Identity::LeaderGone
            );
        }
        if ours {
            targets.push(target);
        }
    }
    Ok(targets)
}

/// Stops the selected apps of `workspace`, as the module docs say.
///
/// # Errors
///
/// Returns the errors of taking the lock, of reading and writing the
/// record, and of the host runner's stop.
pub(super) fn down(
    engine: &Engine<'_>,
    workspace: &WorkspaceId,
    select: &Selection,
    deadline: Instant,
) -> Result<Report, PhaseError> {
    let store = RunStore::new(engine.settings.state_dir);
    let mut journal = Journal::open(&store, workspace, engine.settings.lock_wait)?;
    let record = journal.record().cloned().unwrap_or_else(|| {
        RunRecord::new(
            workspace.clone(),
            crate::record::run::PlanHash::new([0; 32]),
        )
    });
    let order = stopping_order(&record);
    // `None` stands for every process of the app.
    let wanted: Option<BTreeMap<&AppName, Option<BTreeSet<&ProcessName>>>> = match select {
        Selection::All => None,
        Selection::Only(targets) => {
            let mut wanted: BTreeMap<&AppName, Option<BTreeSet<&ProcessName>>> = BTreeMap::new();
            for target in targets {
                let slot = wanted
                    .entry(&target.app)
                    .or_insert_with(|| Some(BTreeSet::new()));
                match (&target.process, slot.as_mut()) {
                    (None, _) => *slot = None,
                    (Some(process), Some(set)) => {
                        set.insert(process);
                    }
                    (Some(_), None) => {}
                }
            }
            Some(wanted)
        }
    };
    let mut reports = Vec::new();
    if let Some(wanted) = &wanted {
        for app in wanted.keys() {
            if !order.contains(app) {
                reports.push(AppReport::new((*app).clone(), AppOutcome::NotRunning));
            }
        }
    }
    let mut chosen_apps = Vec::new();
    let mut units = Vec::new();
    for app in &order {
        let only = match &wanted {
            None => None,
            Some(wanted) => match wanted.get(app) {
                None => continue,
                Some(only) => only.as_ref(),
            },
        };
        let chosen = |process: &ProcessName| only.is_none_or(|only| only.contains(process));
        chosen_apps.push(app);
        units.extend(app_units(&record, app, &chosen));
    }
    let ends = stop_together(
        engine,
        &mut journal,
        &units,
        StopBy::Deadline(deadline),
        AfterFailure::Halt,
    );
    let mut stops: Vec<(&Unit, End)> = Vec::new();
    for (unit, end) in units.iter().zip(ends) {
        match end {
            // A container that docker cannot stop fails its own app only.
            Some(End {
                how: Err(error), ..
            }) if !matches!(unit, Unit::Containers(..)) => {
                return Err(error);
            }
            Some(end) => stops.push((unit, end)),
            None => {}
        }
    }
    for app in chosen_apps {
        let (own, others) = stops.into_iter().partition(|(unit, _)| unit.app() == app);
        stops = others;
        reports.push(app_report(app, own, deadline));
    }
    let keeps_an_exit = wanted.as_ref().is_some_and(|wanted| {
        journal
            .record()
            .is_some_and(|record| record.holds_an_exit_outside(wanted))
    });
    if !keeps_an_exit {
        journal.finish()?;
    }
    Ok(Report::new(reports))
}

/// Forgets the completion of each oneshot of `app` in `workspace`, so the
/// next `up` that selects the app runs it again, and reports whether the
/// record held one. It stops nothing. A oneshot that still runs has no
/// completion yet, and its end records one.
///
/// # Errors
///
/// Returns the errors of taking the lock and of reading and writing the
/// record.
pub(super) fn forget_completion(
    engine: &Engine<'_>,
    workspace: &WorkspaceId,
    app: &AppName,
) -> Result<bool, PhaseError> {
    let store = RunStore::new(engine.settings.state_dir);
    let mut journal = Journal::open(&store, workspace, engine.settings.lock_wait)?;
    let Some(record) = journal.record().cloned() else {
        return Ok(false);
    };
    let mut any = false;
    for key in completions(&record, app, &|_| true) {
        any |= journal.clear_completion(&key)?;
    }
    Ok(any)
}

/// Returns the key of each oneshot of `app` that `record` holds as completed
/// and `chosen` accepts.
fn completions(
    record: &RunRecord,
    app: &AppName,
    chosen: &dyn Fn(&ProcessName) -> bool,
) -> Vec<ObjectKey> {
    record
        .processes
        .iter()
        .filter(|entry| &entry.app == app && chosen(&entry.process) && entry.completed.is_some())
        .map(|entry| ObjectKey::Process(entry.app.clone(), entry.process.clone()))
        .collect()
}

/// Returns what stops the processes of `app` that `chosen` accepts, in
/// order: its host processes, the last start first, the completions of its
/// oneshots, and its containers.
fn app_units(
    record: &RunRecord,
    app: &AppName,
    chosen: &dyn Fn(&ProcessName) -> bool,
) -> Vec<Unit> {
    let pairs = record.host_pairs();
    let targets = pairs.iter().rev().filter_map(|(keeper, process)| {
        let target = target_of(*keeper, *process)?;
        let live = keeper.is_some_and(HostEntry::live) || process.is_some_and(HostEntry::live);
        (&target.app == app && chosen(&target.process) && live).then_some(target)
    });
    let mut units: Vec<Unit> = targets.map(Unit::Host).collect();
    // A completed oneshot runs nothing, and `down` forgets its completion,
    // so the next `up` runs it again.
    let completed = completions(record, app, chosen);
    if !completed.is_empty() {
        units.push(Unit::Completions(app.clone(), completed));
    }
    let containers: Vec<_> = record
        .containers
        .iter()
        .filter(|entry| {
            &entry.app == app && chosen(&entry.process) && entry.state != EntryState::Stopped
        })
        .cloned()
        .collect();
    if !containers.is_empty() {
        units.push(Unit::Containers(app.clone(), containers));
    }
    units
}

/// Returns the report of `app` from the ends of its `stops`.
fn app_report(app: &AppName, stops: Vec<(&Unit, End)>, deadline: Instant) -> AppReport {
    let mut notes = Vec::new();
    let mut any = false;
    let mut left = false;
    let mut late = false;
    let mut failure = None;
    for (unit, end) in stops {
        // A process that never started has nothing to stop.
        any |= match unit {
            Unit::Host(target) => target.keeper.is_some() || target.host.is_some(),
            Unit::Completions(..) | Unit::Containers(..) => true,
        };
        late |= end.at >= deadline;
        notes.extend(end.notes);
        match end.how {
            Ok(stopped) => left |= stopped == Stopped::Left,
            Err(error) => failure = Some(AppOutcome::errored(&error)),
        }
    }
    let outcome = failure.unwrap_or(match (any, left) {
        (_, true) if late => AppOutcome::StopUncertain,
        (_, true) => AppOutcome::Left,
        (true, false) => AppOutcome::Stopped,
        (false, false) => AppOutcome::NotRunning,
    });
    AppReport::new(app.clone(), outcome).with_notes(notes)
}
