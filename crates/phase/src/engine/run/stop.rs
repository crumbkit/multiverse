//! `down`, and the choice of what it and `restart` stop. The `target` module
//! makes each stop, those of `up` too.
//!
//! `down` reads what to stop from the run record alone, so it needs no
//! plan. It stops the selected apps in the reverse of their dependency
//! order, and the processes of each app in the reverse of their start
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

use crate::clock::now;
use crate::engine::run::Engine;
use crate::engine::run::order::stopping_order;
use crate::error::PhaseError;
use crate::name::{AppName, ProcessName, WorkspaceId};
use crate::plan::ProcessPlan;
use crate::record::process::Identity;
use crate::record::run::{ContainerEntry, EntryState, HostEntry, ObjectKey, RunRecord};
use crate::record::store::{Journal, RunStore};
use crate::report::{AppOutcome, AppReport, Report};
use crate::select::Selection;

mod target;

pub(super) use target::{Stopped, Target, stop_containers, stop_target};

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
    for app in &order {
        let only = match &wanted {
            None => None,
            Some(wanted) => match wanted.get(app) {
                None => continue,
                Some(only) => only.as_ref(),
            },
        };
        let chosen = |process: &ProcessName| only.is_none_or(|only| only.contains(process));
        let report = down_app(engine, &mut journal, &record, app, &chosen, deadline)?;
        reports.push(report);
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
    clear_completions(&mut journal, &record, app, &|_| true)
}

/// Clears the completion of each oneshot of `app` that `record` holds as
/// completed and `chosen` accepts, and reports whether there was one.
fn clear_completions(
    journal: &mut Journal<'_>,
    record: &RunRecord,
    app: &AppName,
    chosen: &dyn Fn(&ProcessName) -> bool,
) -> Result<bool, PhaseError> {
    let mut any = false;
    let completed = record
        .processes
        .iter()
        .filter(|entry| &entry.app == app && chosen(&entry.process) && entry.completed.is_some());
    for entry in completed {
        any |= journal.clear_completion(&ObjectKey::Process(
            entry.app.clone(),
            entry.process.clone(),
        ))?;
    }
    Ok(any)
}

/// Stops the processes of `app` that `chosen` accepts, and reports what
/// happened to the app.
fn down_app(
    engine: &Engine<'_>,
    journal: &mut Journal<'_>,
    record: &RunRecord,
    app: &AppName,
    chosen: &dyn Fn(&ProcessName) -> bool,
    deadline: Instant,
) -> Result<AppReport, PhaseError> {
    let mut notes = Vec::new();
    let mut any = false;
    let mut left = false;
    let pairs = record.host_pairs();
    let targets = pairs.iter().rev().filter_map(|(keeper, process)| {
        let target = target_of(*keeper, *process)?;
        let live = keeper.is_some_and(HostEntry::live) || process.is_some_and(HostEntry::live);
        (&target.app == app && chosen(&target.process) && live).then_some(target)
    });
    for target in targets {
        if target.keeper.is_some() || target.host.is_some() {
            any = true;
        }
        let stopped = stop_target(engine, journal, &target, deadline, &mut notes)?;
        left |= stopped == Stopped::Left;
    }
    // A completed oneshot runs nothing, and `down` forgets its completion,
    // so the next `up` runs it again.
    any |= clear_completions(journal, record, app, chosen)?;
    let containers: Vec<ContainerEntry> = record
        .containers
        .iter()
        .filter(|entry| {
            &entry.app == app && chosen(&entry.process) && entry.state != EntryState::Stopped
        })
        .cloned()
        .collect();
    if !containers.is_empty() {
        any = true;
        match stop_containers(engine, journal, app, &containers, deadline) {
            Ok(all) => left |= !all,
            Err(error) => {
                return Ok(
                    AppReport::new(app.clone(), AppOutcome::errored(&error)).with_notes(notes)
                );
            }
        }
    }
    let outcome = match (any, left) {
        (_, true) if now() >= deadline => AppOutcome::StopUncertain,
        (_, true) => AppOutcome::Left,
        (true, false) => AppOutcome::Stopped,
        (false, false) => AppOutcome::NotRunning,
    };
    Ok(AppReport::new(app.clone(), outcome).with_notes(notes))
}
