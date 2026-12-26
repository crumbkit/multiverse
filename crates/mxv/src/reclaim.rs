//! The verb `reclaim`, which stops idle workspaces to free memory, or
//! cleans the build output of idle workspaces to free disk. [`mod@pin`] holds
//! the verbs `pin` and `unpin`, which keep a workspace from being stopped.
//!
//! A load manager calls `mxv reclaim --need memory=<SIZE>` when the machine
//! runs short of memory. A running workspace is idle when it is not
//! pinned, no process outside phase has its working directory inside the
//! workspace, and neither its checkouts, commits and staged changes nor an
//! mxv command that named it changed within the idle age ([`idle`]). That
//! age is `--idle`, or else the config file's `stop_idle`, or else
//! [`DEFAULT_STOP_IDLE`]. Reclaim stops the idle workspaces that were
//! active least recently, until the resident memory of their processes
//! and containers covers the need, through the same stop as `mxv down`,
//! and marks each one so that `mxv status` says so and `mxv up` starts the
//! same processes again.
//!
//! `mxv reclaim --need disk=<SIZE>` runs the clean of `mxv clean
//! --over-limit` with a target of freeing the need, and keeps each path
//! that only a repository's own `mxv.toml` declares disposable, because no
//! person confirms it. `--disposable` deletes those paths too, as it does
//! for `mxv clean --yes`.

use std::time::{Duration, SystemTime};

use crumbkit::{Batch, Document, Run};
use multiverse::Workspace;

use crate::caller::Caller;
use crate::clean::{self, Archiving, CleanState, Holder, Limit, Selection};
use crate::clock;
use crate::environment::Environment;
use crate::failures::MxvFailure;
use crate::processes;
use crate::proxy::Served;
use crate::units::Size;
use crate::verbs::configured;

pub(crate) mod idle;
mod pin;
mod row;
#[cfg(test)]
mod tests;

use idle::{Machine, Measured, Verdict};
pub(crate) use idle::{user_reason, users};
pub(crate) use pin::{PIN, PinArgs, UNPIN, pin};
pub(crate) use row::{Need, ReclaimArgs};
use row::{ReclaimRow, ReclaimState, ReclaimSummary};

/// The idle age of a running workspace when neither `--idle` nor the
/// config file's `stop_idle` sets one: two hours.
pub(crate) const DEFAULT_STOP_IDLE: Duration = Duration::from_secs(2 * 60 * 60);

/// The document that `mxv reclaim` prints.
pub(crate) const RECLAIM: Document<Batch<ReclaimRow, crumbkit::Error>> = Document::new(
    "mxv",
    "reclaim",
    1,
    "Each workspace that the run considered, with what it stopped or cleaned, or would on a dry run, the bytes that frees, and why the workspace counts as idle or why the run kept it, and a failure for each workspace that could not be measured, stopped or cleaned.",
);

/// Returns the indexes of the idle workspaces `idle`, each with when it
/// was last active and the bytes that stopping it frees, that a reclaim
/// of `need` bytes stops: the least recently active first, one by one,
/// until the bytes of those chosen cover the need. A workspace that frees
/// nothing is never chosen. When every workspace together frees less than
/// the need, all of them are chosen.
pub(crate) fn choose(idle: &[(Option<SystemTime>, u64)], need: u64) -> Vec<usize> {
    let mut order: Vec<usize> = (0..idle.len())
        .filter(|index| idle.get(*index).is_some_and(|(_, bytes)| *bytes > 0))
        .collect();
    order.sort_by_key(|index| idle.get(*index).map(|(active, _)| *active));
    let mut freed: u64 = 0;
    let mut chosen = Vec::new();
    for index in order {
        if freed >= need {
            break;
        }
        if let Some((_, bytes)) = idle.get(index) {
            freed = freed.saturating_add(*bytes);
            chosen.push(index);
        }
    }
    chosen
}

/// Stops idle workspaces until they free the memory that `args` needs, or
/// cleans idle workspaces' build output until it frees the disk, or
/// reports what it would do on a dry run. A workspace that mxv cannot
/// measure, stop or clean becomes a failure of the batch, and the run goes
/// on with the others.
pub(crate) fn reclaim(
    output: &mut Run,
    environment: &Environment,
    args: &ReclaimArgs,
    caller: &Caller,
    served: &mut Served,
) -> Result<Batch<ReclaimRow, crumbkit::Error>, crumbkit::Error> {
    match args.need {
        Need::Memory(need) => memory(output, environment, args, need),
        Need::Disk(need) => disk(output, environment, args, need, caller, served),
    }
}

/// Returns the indexes of the idle workspaces of `entries` that a reclaim
/// of `need` bytes stops.
fn chosen(entries: &[Result<Measured, MxvFailure>], need: u64) -> Vec<usize> {
    let idle: Vec<(usize, Option<SystemTime>, u64)> = entries
        .iter()
        .enumerate()
        .filter_map(|(index, entry)| match entry {
            Ok(Measured {
                verdict: Some(Verdict::Idle { active, .. }),
                bytes,
                ..
            }) => Some((index, *active, *bytes)),
            _ => None,
        })
        .collect();
    let shapes: Vec<(Option<SystemTime>, u64)> = idle
        .iter()
        .map(|(_, active, bytes)| (*active, *bytes))
        .collect();
    choose(&shapes, need)
        .into_iter()
        .filter_map(|at| idle.get(at).map(|(index, _, _)| *index))
        .collect()
}

/// Stops idle workspaces until their resident memory covers `need`.
fn memory(
    output: &Run,
    environment: &Environment,
    args: &ReclaimArgs,
    need: u64,
) -> Result<Batch<ReclaimRow, crumbkit::Error>, crumbkit::Error> {
    let config = environment.config()?;
    let workspaces = configured(environment)?;
    let records = workspaces.list().map_err(MxvFailure::from)?;
    let machine = Machine {
        runs: environment.runs()?,
        table: multiverse::process_table().map_err(MxvFailure::from)?,
        stop_idle: args.idle.or(config.stop_idle).unwrap_or(DEFAULT_STOP_IDLE),
        now: clock::wall_now(),
        workspaces,
    };
    let mut keys: Vec<String> = Vec::new();
    let mut entries = Vec::new();
    for workspace in records.workspaces {
        keys.push(workspace.name.to_string());
        entries.push(machine.measure(workspace));
    }
    let chosen = chosen(&entries, need);
    let planned = output.is_dry_run();
    let mut batch = Batch::new(&["reclaim"], "names", &keys);
    let mut summary = ReclaimSummary {
        need: Need::Memory(need),
        count: 0,
        freed: 0,
        planned,
    };
    let now = machine.now;
    for (index, entry) in entries.into_iter().enumerate() {
        let measured = match entry {
            Ok(measured) => measured,
            Err(failure) => {
                batch.push(Err(failure.into()));
                continue;
            }
        };
        let row = match &measured.verdict {
            None => Ok(measured.row(
                ReclaimState::Kept,
                0,
                "none of its units runs".to_owned(),
                now,
            )),
            Some(Verdict::InUse(reason)) => {
                Ok(measured.row(ReclaimState::Kept, 0, reason.clone(), now))
            }
            Some(Verdict::Idle { why, .. }) if chosen.contains(&index) => {
                if planned {
                    summary.count += 1;
                    summary.freed = summary.freed.saturating_add(measured.bytes);
                    Ok(measured.row(ReclaimState::WouldStop, measured.bytes, why.clone(), now))
                } else {
                    stop(environment, &machine, &measured, &mut summary, why)
                }
            }
            Some(Verdict::Idle { .. }) => Ok(measured.row(
                ReclaimState::Kept,
                0,
                if measured.bytes == 0 && measured.containers > 0 {
                    "it is idle, and only its containers hold resident memory, which Docker Desktop's virtual machine does not return to macOS at once".to_owned()
                } else if measured.bytes == 0 {
                    "it is idle, and its units hold no resident memory that mxv can measure".to_owned()
                } else {
                    "it is idle, and stopping workspaces that were idle longer covers the need"
                        .to_owned()
                },
                now,
            )),
        };
        batch.push(row);
    }
    Ok(batch.note(summary.to_string()))
}

/// Stops the idle workspace `measured` through the stop of `mxv down`,
/// marks it as stopped by reclaim, counts it in `summary`, and returns its
/// row, which keeps it when it became active since the run measured it.
fn stop(
    environment: &Environment,
    machine: &Machine,
    measured: &Measured,
    summary: &mut ReclaimSummary,
    why: &str,
) -> Result<ReclaimRow, crumbkit::Error> {
    let now = clock::wall_now();
    let check = |workspace: &Workspace, running: &[String]| {
        machine
            .recheck(measured, workspace, running)
            .map_err(crumbkit::Error::from)
    };
    if let Err(reason) = processes::reclaim_stop(environment, &measured.workspace, check)? {
        return Ok(measured.row(ReclaimState::Kept, 0, reason, now));
    }
    summary.count += 1;
    summary.freed = summary.freed.saturating_add(measured.bytes);
    Ok(measured.row(ReclaimState::Stopped, measured.bytes, why.to_owned(), now))
}

/// Frees `need` bytes on disk through the passes of `mxv clean`, and
/// stops after the pass that meets the need: it finishes the archives
/// that stopped partway and deletes the derived state that no record
/// names, then cleans the build output of idle workspaces as
/// `mxv clean --over-limit` does, and then archives the workspaces idle
/// for longer than `archive_idle`, those unchanged longest first. With
/// `--disposable` it also deletes the paths that only a repository's own
/// `mxv.toml` declares disposable. It skips the merged check, which
/// fetches origin and asks `gh`, so a load manager gets its answer without
/// waiting on the network.
fn disk(
    output: &mut Run,
    environment: &Environment,
    args: &ReclaimArgs,
    need: u64,
    caller: &Caller,
    served: &mut Served,
) -> Result<Batch<ReclaimRow, crumbkit::Error>, crumbkit::Error> {
    let cleaned = clean::run(
        output,
        environment,
        &Selection {
            names: &[],
            limit: Limit::Free(need),
            idle: args.idle,
            hold: (!args.disposable).then_some(Holder(args.idle)),
            ask: None,
            repair: true,
            archive: Archiving::Idle,
        },
        served,
    )?;
    let planned = output.is_dry_run();
    let mut batch = Batch::new(&["reclaim"], "names", &cleaned.keys);
    let mut count = 0;
    for result in cleaned.results {
        let row = caller.told(result).map(|row| {
            let state = match row.state {
                CleanState::Cleaned => ReclaimState::Cleaned,
                CleanState::WouldClean => ReclaimState::WouldClean,
                CleanState::Finished => ReclaimState::Finished,
                CleanState::WouldFinish => ReclaimState::WouldFinish,
                CleanState::Archived => ReclaimState::Archived,
                CleanState::WouldArchive => ReclaimState::WouldArchive,
                // No run of a reclaim deletes an archive.
                CleanState::Kept | CleanState::Deleted | CleanState::WouldDelete => {
                    ReclaimState::Kept
                }
            };
            if !matches!(
                state,
                ReclaimState::Kept | ReclaimState::Finished | ReclaimState::WouldFinish
            ) {
                count += 1;
            }
            ReclaimRow {
                name: row.name,
                state,
                freed: row.freed,
                containers: Size(0),
                active: row.modified,
                reason: row.reason.or_else(|| {
                    (state != ReclaimState::Kept).then(|| {
                        "none of its units runs, no other process works in it, and its checkouts are unchanged for the idle age of mxv clean".to_owned()
                    })
                }),
            }
        });
        batch.push(row);
    }
    let summary = ReclaimSummary {
        need: Need::Disk(need),
        count,
        freed: cleaned.freed,
        planned,
    };
    Ok(batch.note(summary.to_string()))
}
