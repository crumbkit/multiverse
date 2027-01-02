//! Idle workspace archiving used by `mxv reclaim --need disk=<SIZE>`.
//!
//! Archives workspaces unmodified for longer than `archive_idle` (14d by
//! default), oldest first, until the disk need is covered. Never archives a
//! pinned workspace or stops running units.

use std::time::{Duration, SystemTime};

use crumbkit::Run;
use multiverse::{Git, Workspaces};

use super::candidate::{Candidate, busy};
use super::merged::{self, ArchivedState};
use super::{CleanRow, CleanState};
use crate::archive::ArchiveArgs;
use crate::clock;
use crate::environment::Environment;
use crate::failures::MxvFailure;
use crate::processes;
use crate::proxy::Served;
use crate::reclaim::users;
use crate::units::Size;

mod plan;

use plan::refuses;
pub(super) use plan::{Ask, IdleReason, Plan, after, plan};

impl ArchiveArgs {
    /// Returns the arguments with which `mxv reclaim --need disk` archives the
    /// idle workspace `name` without stopping running units.
    pub(crate) fn idle(name: &str) -> Self {
        Self {
            keeps_units: true,
            ..Self::unattended(name)
        }
    }
}

/// What the idle-archive pass did with one workspace.
pub(super) enum Outcome {
    /// It archived the workspace, or would on a dry run.
    Archived(Box<CleanRow>),
    /// It kept the workspace, for this reason.
    Kept(String),
}

/// Archives the idle workspace of `candidate` for `why`, or reports that it
/// would on a dry run.
#[expect(
    clippy::too_many_arguments,
    reason = "the pass needs the run, the workspaces and the proxy of its caller"
)]
pub(super) fn archive(
    output: &mut Run,
    environment: &Environment,
    workspaces: &Workspaces<Git>,
    candidate: &Candidate,
    why: &IdleReason,
    planned: bool,
    now: SystemTime,
    served: &mut Served,
) -> Outcome {
    let name = candidate.workspace.name.as_str();
    if planned {
        let mut row = candidate.row(CleanState::WouldArchive, Some(why.to_string()), now);
        row.freed = Size(candidate.bytes);
        return Outcome::Archived(Box::new(row));
    }
    match recheck(environment, workspaces, candidate, why.after) {
        Ok(None) => {}
        Ok(Some(reason)) => {
            return Outcome::Kept(format!(
                "the workspace became busy before mxv archived it: {reason}"
            ));
        }
        Err(failure) => {
            return Outcome::Kept(format!(
                "mxv could not check again that the workspace is idle: {failure}"
            ));
        }
    }
    pause(environment);
    let args = ArchiveArgs::idle(name);
    match merged::archive_one(
        output,
        environment,
        &candidate.workspace,
        candidate.bytes,
        &args,
        None,
        served,
    ) {
        Ok(done) if done.state == ArchivedState::Kept => {
            Outcome::Kept(done.reason.unwrap_or_default())
        }
        Ok(done) if done.state == ArchivedState::AlreadyArchived => {
            Outcome::Archived(Box::new(candidate.row(
                CleanState::Kept,
                Some("an earlier run archived it already".to_owned()),
                now,
            )))
        }
        Ok(done) => {
            let reason = done.reason.unwrap_or_else(|| why.to_string());
            let mut row = candidate.row(CleanState::Archived, Some(reason), now);
            row.freed = done.freed;
            Outcome::Archived(Box::new(row))
        }
        Err(error) => Outcome::Kept(refuses(why, candidate, &error.to_string())),
    }
}

/// Waits, in a debug build whose environment sets `MXV_TEST_ARCHIVE_PAUSE`
/// to a directory, until a test writes `release` there.
fn pause(environment: &Environment) {
    let Some(directory) = environment.test_archive_pause() else {
        return;
    };
    #[expect(
        clippy::disallowed_methods,
        reason = "only the tests set the variable, to hold mxv between the recheck and the archive"
    )]
    {
        let _ = std::fs::write(directory.join("paused"), "");
        for _ in 0..600 {
            if directory.join("release").exists() {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

/// Measures the workspace of `candidate` again and returns why it is no
/// longer idle for `after`, or `None` when it still is.
fn recheck(
    environment: &Environment,
    workspaces: &Workspaces<Git>,
    candidate: &Candidate,
    after: Duration,
) -> Result<Option<String>, MxvFailure> {
    let workspace = &candidate.workspace;
    let usage = workspaces.disk_usage(workspace)?;
    let running = processes::running(environment, workspace)?;
    let table = multiverse::process_table()?;
    let outside = users(&table, &workspace.path, &[], std::process::id());
    Ok(busy(
        &running,
        &outside,
        usage.modified,
        clock::wall_now(),
        after,
    ))
}

/// The rows of a disposable/reclaim run, counted for its summary.
#[derive(Default)]
pub(super) struct Tally {
    /// The bytes that the cleaned workspaces freed.
    cleaned: u64,
    /// The archived workspaces.
    archived: usize,
    /// The bytes that they freed.
    archived_bytes: u64,
}

impl Tally {
    /// Counts `row`.
    pub(super) fn count(&mut self, row: &CleanRow) {
        match row.state {
            CleanState::Cleaned | CleanState::WouldClean => {
                self.cleaned = self.cleaned.saturating_add(row.freed.0);
            }
            CleanState::Archived | CleanState::WouldArchive => {
                self.archived += 1;
                self.archived_bytes = self.archived_bytes.saturating_add(row.freed.0);
            }
            CleanState::Deleted | CleanState::WouldDelete | CleanState::Kept => {}
        }
    }

    /// Returns the note of a run that freed `derived` bytes of derived state.
    pub(super) fn summary(&self, derived: u64, planned: bool) -> String {
        let mut parts = Vec::new();
        if self.cleaned > 0 {
            parts.push(format!("{} of disposable directories", Size(self.cleaned)));
        }
        if self.archived > 0 {
            parts.push(format!(
                "{} by archiving {}",
                Size(self.archived_bytes),
                super::workspaces_text(self.archived)
            ));
        }
        if derived > 0 {
            parts.push(format!(
                "{} of run files and logs that no record names",
                Size(derived)
            ));
        }
        let total = self
            .cleaned
            .saturating_add(self.archived_bytes)
            .saturating_add(derived);
        let frees = if planned { "would free" } else { "freed" };
        let mut text = format!("mxv {frees} {}", Size(total));
        match parts.as_slice() {
            [] => text.push('.'),
            [one] => text.push_str(&format!(": {one}.")),
            [first @ .., last] => {
                text.push_str(&format!(": {} and {last}.", first.join(", ")));
            }
        }
        text
    }
}
