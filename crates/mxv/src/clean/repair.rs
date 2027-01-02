//! Derived-state orphan cleanup used by `mxv clean all` and
//! `mxv reclaim --need disk=<SIZE>`.
//!
//! Deletes only derived state without data loss: run files of a name that no
//! workspace has, and phase's run record and logs of a workspace id that no
//! record holds. Leaves service data, legacy moved-aside archives, and
//! unrecorded directories to `mxv clean orphans`.

use multiverse::health::{Orphan, OrphanKind, Swept};
use multiverse::{Git, Workspaces};

use super::CleanRow;
use crate::archive;
use crate::environment::Environment;
use crate::failures::MxvFailure;
use crate::units::Size;

/// Derived-state leftovers planned for deletion during `mxv clean all` and
/// `mxv reclaim --need disk`.
#[derive(Default)]
pub(super) struct DerivedOrphans {
    /// Leftovers that are mxv's or phase's derived state.
    derived: Vec<Orphan>,
}

impl DerivedOrphans {
    /// Returns whether there are no derived-state leftovers to delete.
    pub(super) const fn is_empty(&self) -> bool {
        self.derived.is_empty()
    }

    /// Returns whether any planned leftover is a phase run record whose sweep
    /// stops the processes it names.
    pub(super) fn has_run_records(&self) -> bool {
        self.derived
            .iter()
            .any(|orphan| matches!(orphan.kind, OrphanKind::RunRecord { .. }))
    }

    /// Returns the bytes that the derived state takes.
    pub(super) fn bytes(&self) -> u64 {
        self.derived
            .iter()
            .fold(0_u64, |sum, orphan| sum.saturating_add(orphan.bytes))
    }

    /// Returns the question sentence for deleting these derived-state
    /// leftovers, or `None` when there are none.
    pub(super) fn question_line(&self) -> Option<String> {
        if self.derived.is_empty() {
            return None;
        }
        let size = Size(self.bytes());
        Some(if self.has_run_records() {
            format!(
                "Delete {size} of orphaned run files and phase run records that no record names (stopping any processes they name)."
            )
        } else {
            format!("Delete {size} of orphaned run files that no record names.")
        })
    }

    /// Returns the `a_yes` clause and prompt question for deleting these
    /// derived-state leftovers, or `None` when there are none.
    pub(super) fn yes_clause(&self) -> Option<(String, &'static str)> {
        if self.derived.is_empty() {
            return None;
        }
        let size = Size(self.bytes());
        let clause = if self.has_run_records() {
            format!(
                "deletes {size} of orphaned run files and phase run records and stops their processes"
            )
        } else {
            format!("deletes {size} of orphaned run files")
        };
        Some((clause, "Delete them?"))
    }
}

/// Plans derived-state orphan cleanup. If any record is unreadable, returns an
/// empty plan so nothing is deleted while records are broken.
pub(super) fn plan(
    environment: &Environment,
    workspaces: &Workspaces<Git>,
) -> Result<DerivedOrphans, crumbkit::Error> {
    let archives = archive::archives(environment)?;
    let runs = environment.runs()?;
    let mut plan = DerivedOrphans::default();
    if let Ok(orphans) = workspaces.orphans(&archives, &runs) {
        for orphan in orphans {
            if matches!(
                orphan.kind,
                OrphanKind::RunFiles { .. } | OrphanKind::RunRecord { .. }
            ) {
                plan.derived.push(orphan);
            }
        }
    }
    Ok(plan)
}

/// Outcome of sweeping derived-state orphans in [`run`].
pub(super) struct DerivedSwept {
    /// Per-item failure rows to emit in the batch.
    pub(super) rows: Vec<(String, Result<CleanRow, crumbkit::Error>)>,
    /// Total bytes freed (or that would be freed on a dry run).
    pub(super) freed: u64,
}

/// Deletes the derived-state orphans in `plan`, returning any per-item
/// failures and the total bytes freed.
pub(super) fn run(
    environment: &Environment,
    workspaces: &Workspaces<Git>,
    plan: &DerivedOrphans,
    planned: bool,
) -> DerivedSwept {
    let mut rows = Vec::new();
    if planned {
        return DerivedSwept {
            rows,
            freed: plan.bytes(),
        };
    }
    let mut freed = 0_u64;
    let swept = archive::archives(environment).and_then(|archives| {
        let runs = environment.runs()?;
        Ok((archives, runs))
    });
    let (archives, runs) = match swept {
        Ok(found) => found,
        Err(failure) => {
            if !plan.derived.is_empty() {
                rows.push(("clean orphans".to_owned(), Err(failure.into())));
            }
            return DerivedSwept { rows, freed };
        }
    };
    for orphan in &plan.derived {
        let failure = match workspaces.sweep_orphan(&archives, &runs, orphan) {
            Ok(Swept::Deleted) => {
                freed = freed.saturating_add(orphan.bytes);
                continue;
            }
            Ok(Swept::Kept(_)) => continue,
            Ok(Swept::PartlyDeleted { error, .. }) | Err(error) => MxvFailure::from(error),
        };
        rows.push((orphan.path.display().to_string(), Err(failure.into())));
    }
    DerivedSwept { rows, freed }
}
