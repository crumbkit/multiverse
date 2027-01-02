//! The plan and execution of a disposable clean (for `mxv clean`) and the
//! disk-need passes (for `mxv reclaim --need disk=<SIZE>`).

use std::collections::BTreeSet;
use std::time::{Duration, SystemTime};

use crumbkit::Run;
use multiverse::{Git, Workspace, WorkspaceState, Workspaces};

use super::archiving;
use super::candidate::{Candidate, clean_one, measure, picked, within_limit_reason};
use super::measuring::{self, measured};
use super::repair::{self, DerivedOrphans};
use super::row::{CleanRow, CleanState, skipped_reason};
use super::selected::selected;
use super::{DEFAULT_IDLE, Selection};
use crate::clock;
use crate::environment::Environment;
use crate::failures::MxvFailure;
use crate::proxy::Served;
use crate::verbs::configured;

/// Planned passes of one run.
pub(super) struct Passes {
    /// The workspaces of the run.
    pub(super) workspaces: Workspaces<Git>,
    /// The idle age of the disposable pass.
    idle: Duration,
    /// The time that the run measured the workspaces at.
    now: SystemTime,
    /// Derived-state orphans to delete (populated for `clean all` and
    /// `reclaim --need disk`).
    pub(super) derived: DerivedOrphans,
    /// The key of each measured workspace, in the order of `entries`.
    keys: Vec<String>,
    /// Each workspace, measured, or the failure to find or measure it.
    entries: Vec<Result<Candidate, MxvFailure>>,
    /// The bytes that the disposable directories of every measured workspace take.
    total: u64,
    /// The bytes that a disk need lacks after deleting derived orphans, or `None`.
    need: Option<u64>,
    /// The limit that the disposable pass cleans down to, or `None` for no limit.
    limit: Option<u64>,
    /// The indexes of the workspaces that the disposable pass cleans.
    picked: Vec<usize>,
    /// Idle workspaces to archive (only populated for `reclaim --need disk`).
    archives: archiving::Plan,
}

/// Measures the selected workspaces and plans each pass.
pub(super) fn plan(
    environment: &Environment,
    selection: &Selection<'_>,
) -> Result<Passes, crumbkit::Error> {
    let config = environment.config()?;
    let idle = selection.idle.or(config.clean_idle).unwrap_or(DEFAULT_IDLE);
    let workspaces = configured(environment)?;
    let now = clock::wall_now();
    let derived = if selection.derived_orphans {
        repair::plan(environment, &workspaces)?
    } else {
        DerivedOrphans::default()
    };
    let table = multiverse::process_table().map_err(MxvFailure::from)?;
    let found = selected(&workspaces, selection.names)?;
    let (keys, mut entries) = measured(found, measuring::at_once(), |workspace| {
        measure(environment, &workspaces, workspace, &table, now, idle)
    });
    if let Some(holder) = selection.hold {
        for candidate in entries.iter_mut().flatten() {
            candidate.hold_manifest_paths(holder);
        }
    }
    let total = entries.iter().flatten().fold(0_u64, |sum, candidate| {
        sum.saturating_add(candidate.disposable)
    });
    let need = selection
        .need
        .map(|need| need.saturating_sub(derived.bytes()));
    let limit = need.map(|need| total.saturating_sub(need));
    let picked = if need == Some(0) {
        Vec::new()
    } else {
        picked(&entries, total, limit)
    };
    let after_clean = need.map(|need| {
        let cleaned = picked
            .iter()
            .filter_map(|index| match entries.get(*index) {
                Some(Ok(candidate)) => Some(candidate.disposable),
                _ => None,
            })
            .fold(0_u64, u64::saturating_add);
        need.saturating_sub(cleaned)
    });
    let archives = if after_clean == Some(0) {
        archiving::Plan::default()
    } else {
        archiving::plan(
            environment,
            &workspaces,
            &entries,
            &archiving::Ask {
                enabled: selection.archive_idle,
                after: archiving::after(config.archive_idle),
                now,
                need: after_clean,
                picked: &picked,
            },
        )
    };
    Ok(Passes {
        workspaces,
        idle,
        now,
        derived,
        keys,
        entries,
        total,
        need,
        limit,
        picked,
        archives,
    })
}

impl Passes {
    /// Returns the live, unpinned workspaces from the measured snapshot, so
    /// `mxv clean all` checks merged status on the same workspace list without
    /// archiving pinned workspaces.
    pub(super) fn live_unpinned_workspaces(&self) -> Vec<Workspace> {
        self.entries
            .iter()
            .filter_map(|entry| entry.as_ref().ok())
            .filter(|candidate| {
                candidate.workspace.state() == WorkspaceState::Live && !candidate.workspace.pinned
            })
            .map(|candidate| candidate.workspace.clone())
            .collect()
    }

    /// Returns the measured candidate for `name`, if present.
    pub(super) fn candidate_for(&self, name: &str) -> Option<&Candidate> {
        self.entries
            .iter()
            .filter_map(|entry| entry.as_ref().ok())
            .find(|candidate| candidate.workspace.name.as_str() == name)
    }

    /// Returns the time that the run measured the workspaces at.
    pub(super) const fn measured_at(&self) -> SystemTime {
        self.now
    }

    /// Returns the measured workspaces that the disposable pass cleans.
    pub(super) fn picked_candidates(&self) -> Vec<&Candidate> {
        self.picked
            .iter()
            .filter(|index| self.archives.why(**index).is_none())
            .filter_map(|index| match self.entries.get(*index) {
                Some(Ok(candidate)) => Some(candidate),
                _ => None,
            })
            .collect()
    }

    /// Runs the disposable pass of the workspace at `index`, or reports it
    /// on a dry run.
    fn disposable(
        &self,
        environment: &Environment,
        index: usize,
        candidate: &Candidate,
        planned: bool,
    ) -> Result<CleanRow, MxvFailure> {
        if self.picked.contains(&index) && !candidate.paths.is_empty() {
            let kept = self.archives.kept.get(&index).cloned();
            if planned {
                return Ok(candidate.row(CleanState::WouldClean, kept, self.now));
            }
            let cleaned = clean_one(
                environment,
                &self.workspaces,
                candidate,
                self.idle,
                self.now,
            )
            .0;
            return cleaned.map(|mut row| {
                if row.reason.is_none() {
                    row.reason = kept;
                }
                row
            });
        }
        let reason = self
            .archives
            .kept
            .get(&index)
            .cloned()
            .or_else(|| candidate.busy.clone())
            .unwrap_or_else(|| {
                if self.need == Some(0) {
                    "the orphan sweep freed the space that was needed".to_owned()
                } else if candidate.paths.is_empty() {
                    skipped_reason(&candidate.kept)
                        .unwrap_or_else(|| "it holds no disposable directory".to_owned())
                } else {
                    within_limit_reason(self.total, self.limit.unwrap_or(u64::MAX))
                }
            });
        Ok(candidate.row(CleanState::Kept, Some(reason), self.now))
    }

    /// Runs the disposable pass and (for `reclaim --need disk`) the idle
    /// archive pass, returning each workspace's row or failure with its key.
    pub(super) fn run(
        self,
        output: &mut Run,
        environment: &Environment,
        planned: bool,
        served: &mut Served,
    ) -> Vec<(String, Result<CleanRow, crumbkit::Error>)> {
        self.run_except(output, environment, planned, served, &BTreeSet::new())
    }

    /// Like [`Passes::run`], skipping any workspace whose key is in `skip`
    /// (used by `mxv clean all` for workspaces already handled by the merged
    /// pass).
    pub(super) fn run_except(
        self,
        output: &mut Run,
        environment: &Environment,
        planned: bool,
        served: &mut Served,
        skip: &BTreeSet<String>,
    ) -> Vec<(String, Result<CleanRow, crumbkit::Error>)> {
        let mut rows: Vec<Option<Result<CleanRow, MxvFailure>>> = Vec::new();
        for (index, entry) in self.entries.iter().enumerate() {
            let skipped = self
                .keys
                .get(index)
                .is_some_and(|key| skip.contains(key.as_str()));
            rows.push(if skipped {
                None
            } else {
                match entry {
                    Ok(candidate) if self.archives.why(index).is_none() => {
                        Some(self.disposable(environment, index, candidate, planned))
                    }
                    Ok(_) | Err(_) => None,
                }
            });
        }
        for (index, why) in &self.archives.chosen {
            if self
                .keys
                .get(*index)
                .is_some_and(|key| skip.contains(key.as_str()))
            {
                continue;
            }
            let Some(Ok(candidate)) = self.entries.get(*index) else {
                continue;
            };
            let outcome = archiving::archive(
                output,
                environment,
                &self.workspaces,
                candidate,
                why,
                planned,
                self.now,
                served,
            );
            let row = match outcome {
                archiving::Outcome::Archived(row) => Ok(*row),
                archiving::Outcome::Kept(reason) => self
                    .disposable(environment, *index, candidate, planned)
                    .map(|mut row| {
                        row.reason = Some(reason);
                        row
                    }),
            };
            if let Some(slot) = rows.get_mut(*index) {
                *slot = Some(row);
            }
        }
        let now = self.now;
        let mut results = Vec::new();
        for ((key, entry), row) in self.keys.into_iter().zip(self.entries).zip(rows) {
            if skip.contains(key.as_str()) {
                continue;
            }
            let result = match (entry, row) {
                (Err(failure), _) => Err(failure),
                (Ok(_), Some(row)) => row,
                (Ok(candidate), None) => Ok(candidate.row(
                    CleanState::Kept,
                    Some("mxv planned no pass for it".to_owned()),
                    now,
                )),
            };
            results.push((key, result.map_err(crumbkit::Error::from)));
        }
        results
    }
}
