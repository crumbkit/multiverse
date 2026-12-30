//! The archive pass of `mxv clean`: it archives each merged workspace as
//! `mxv sweep` does, deleting its docker volumes, and then each workspace
//! idle for longer than the config file's `archive_idle`, keeping its
//! volumes. It never archives a pinned workspace. `mxv reclaim --need
//! disk` runs only the idle half, oldest first, until the need is met,
//! because the merged check fetches origin and asks `gh`. [`mod@plan`] chooses
//! the workspaces before the run asks its question.

use std::time::{Duration, SystemTime};

use crumbkit::Run;
use multiverse::{Git, Workspaces};

use super::candidate::{Candidate, busy};
use super::{CleanRow, CleanState};
use crate::archive::ArchiveArgs;
use crate::clock;
use crate::environment::Environment;
use crate::failures::MxvFailure;
use crate::processes;
use crate::proxy::Served;
use crate::reclaim::users;
use crate::sweep::{self, SweepState};
use crate::units::Size;

mod plan;

pub(crate) use plan::Archiving;
use plan::refuses;
pub(super) use plan::{Ask, Plan, Why, after, plan};

impl ArchiveArgs {
    /// Returns the arguments with which `mxv clean` archives the idle
    /// workspace `name`, or finishes the archive of `name` that stopped
    /// partway, without a question of its own, because the question of
    /// `mxv clean` or its `--yes` covered it. The docker volumes stay for
    /// the restore, as `mxv archive` keeps them by default, and the archive
    /// stops no unit: it refuses when one runs. The archive of a `reclaim`,
    /// whose run no person confirms, also keeps browser-test output.
    pub(crate) fn idle(name: &str, reclaim: bool) -> Self {
        Self {
            delete_volumes: false,
            keeps_units: true,
            keeps_test_output: reclaim,
            ..Self::unattended(name)
        }
    }
}

/// Returns the part of the question of `mxv clean` that names the
/// workspaces that the archive pass archives. When a refused archive of one
/// `falls_back` to the disposable pass, it says so.
pub(super) fn question(archived: &[(&Candidate, &Why)], falls_back: bool) -> String {
    let names: Vec<String> = archived
        .iter()
        .map(|(candidate, why)| format!("{} ({why})", candidate.workspace.name))
        .collect();
    let fallback = if falls_back {
        " When an archive refuses, mxv deletes that workspace's disposable directories instead."
    } else {
        ""
    };
    format!(
        "Archive {}? `mxv restore NAME` brings each one back.{fallback}",
        names.join(", ")
    )
}

/// What the archive pass did with one workspace.
pub(super) enum Outcome {
    /// It archived the workspace, or would on a dry run.
    Archived(Box<CleanRow>),
    /// It kept the workspace, for this reason, which names the command
    /// that saves it.
    Kept(String),
}

/// Archives the workspace of `candidate` for `why`, or reports that it
/// would on a dry run. An idle workspace is checked again just before the
/// archive, and the archive itself checks under the workspace's lock that
/// no process outside phase works in it, and that a merged workspace has not
/// changed since the check that found it merged.
#[expect(
    clippy::too_many_arguments,
    reason = "the pass needs the run, the workspaces and the proxy of its caller"
)]
pub(super) fn archive(
    output: &mut Run,
    environment: &Environment,
    workspaces: &Workspaces<Git>,
    candidate: &Candidate,
    why: &Why,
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
    if let Why::Idle { after, .. } = why {
        match recheck(environment, workspaces, candidate, *after) {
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
    }
    let args = why.args(name);
    match sweep::archive_one(
        output,
        environment,
        &candidate.workspace,
        candidate.bytes,
        &args,
        why.tips(),
        served,
    ) {
        Ok(swept) if swept.state == SweepState::Kept => {
            Outcome::Kept(swept.reason.unwrap_or_default())
        }
        Ok(swept) => {
            let reason = swept.reason.unwrap_or_else(|| why.to_string());
            let mut row = candidate.row(CleanState::Archived, Some(reason), now);
            row.freed = match swept.state {
                SweepState::AlreadyArchived => Size(0),
                SweepState::Archived | SweepState::WouldArchive | SweepState::Kept => swept.freed,
            };
            Outcome::Archived(Box::new(row))
        }
        Err(error) => Outcome::Kept(refuses(why, candidate, &error.to_string())),
    }
}

/// Waits, in a debug build whose environment sets `MXV_TEST_ARCHIVE_PAUSE`
/// to a directory, until a test writes `release` there: mxv writes
/// `paused` first, so the test can start a unit after the recheck and
/// before the archive. It waits a minute at most.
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

/// The rows of a run, counted for its summary.
#[derive(Default)]
pub(super) struct Tally {
    /// The bytes that the cleaned workspaces freed.
    cleaned: u64,
    /// The archived workspaces.
    archived: usize,
    /// The bytes that they freed.
    archived_bytes: u64,
    /// The deleted archives.
    deleted: usize,
    /// The bytes that they freed.
    deleted_bytes: u64,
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
            CleanState::Deleted | CleanState::WouldDelete => {
                self.deleted += 1;
                self.deleted_bytes = self.deleted_bytes.saturating_add(row.freed.0);
            }
            CleanState::Finished | CleanState::WouldFinish | CleanState::Kept => {}
        }
    }

    /// Returns the note of a run that freed `derived` bytes of derived
    /// state in its repair pass, with the lines of `repairs` about what
    /// waits on a person.
    pub(super) fn summary(&self, derived: u64, lines: &[String], planned: bool) -> String {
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
        if self.deleted > 0 {
            parts.push(format!(
                "{} by deleting {}",
                Size(self.deleted_bytes),
                crate::archive::counted(self.deleted, "archive", "archives")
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
            .saturating_add(self.deleted_bytes)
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
        for line in lines {
            text.push('\n');
            text.push_str(line);
        }
        text
    }
}
