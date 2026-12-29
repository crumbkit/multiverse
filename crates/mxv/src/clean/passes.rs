//! The plan of a run of `mxv clean` and its disposable and archive passes.
//! [`plan`] measures the workspaces and decides every pass before the run
//! asks its one question, and [`Passes::run`] then runs the disposable
//! pass and the archive pass.

use std::time::{Duration, SystemTime};

use crumbkit::Run;
use multiverse::{Git, Workspace, Workspaces};

use super::archiving::{self, Why};
use super::candidate::{Candidate, Holder, clean_one, measure, picked, within_limit_reason};
use super::repair::{self, Repairs};
use super::row::{CleanRow, CleanState, from_manifest, skipped_reason};
use super::selected::{Selected, selected};
use super::{DEFAULT_IDLE, Limit, Selection};
use crate::clock;
use crate::environment::Environment;
use crate::failures::MxvFailure;
use crate::proxy::Served;
use crate::together::together;
use crate::verbs::configured;

#[cfg(test)]
mod tests;

/// How many workspaces one run measures at the same time. Each one runs one
/// git command or reads one directory at a time, and more of them would
/// compete for the disk. The other workspaces wait until one of these is
/// measured.
const MOST_AT_ONCE: usize = 4;

/// Every pass of one run of `mxv clean`, planned before it changes
/// anything.
pub(super) struct Passes {
    /// The workspaces of the run.
    pub(super) workspaces: Workspaces<Git>,
    /// The idle age of the disposable pass.
    idle: Duration,
    /// The time that the run measured the workspaces at.
    now: SystemTime,
    /// What the repair pass does.
    pub(super) repairs: Repairs,
    /// The key of each measured workspace, in the order of `entries`.
    keys: Vec<String>,
    /// Each workspace, measured, or the failure to find or measure it.
    entries: Vec<Result<Candidate, MxvFailure>>,
    /// The bytes that the disposable directories of every measured
    /// workspace take.
    pub(super) total: u64,
    /// The bytes that a disk need lacks after the repair pass, or `None`
    /// for a run without a need.
    need: Option<u64>,
    /// The limit that the disposable pass cleans down to, or `None` for no
    /// limit.
    limit: Option<u64>,
    /// The indexes of the workspaces that the disposable pass cleans.
    picked: Vec<usize>,
    /// What the archive pass does.
    archives: archiving::Plan,
    /// The command that keeps the paths that only a repository's `mxv.toml`
    /// declares disposable in a workspace whose archive refuses, or `None`
    /// when `--yes` or a reclaim decided about them before the plan. The
    /// question does not name these paths of a workspace that the run
    /// archives, so its answer allows no deletion of them.
    unnamed: Option<Holder>,
}

/// Returns the key of each workspace of `found`, and what `measure` returns
/// for it or the failure to find it, both in the order of `found`.
fn measured<M: Send>(
    found: Vec<Selected>,
    measure: impl Fn(Workspace) -> Result<M, MxvFailure> + Sync,
) -> (Vec<String>, Vec<Result<M, MxvFailure>>) {
    together(found, MOST_AT_ONCE, |(key, workspace)| {
        (key, workspace.and_then(&measure))
    })
    .into_iter()
    .unzip()
}

/// Measures the workspaces that `selection` selects and plans every pass
/// of the run. A disk need shrinks by what each earlier pass frees, and a
/// pass after the one that meets it does nothing.
pub(super) fn plan(
    environment: &Environment,
    selection: &Selection<'_>,
) -> Result<Passes, crumbkit::Error> {
    let config = environment.config()?;
    let idle = selection.idle.or(config.clean_idle).unwrap_or(DEFAULT_IDLE);
    let workspaces = configured(environment)?;
    let now = clock::wall_now();
    let repairs = if selection.repair {
        repair::plan(environment, &workspaces)?
    } else {
        Repairs::default()
    };
    let table = multiverse::process_table().map_err(MxvFailure::from)?;
    let mut found = selected(&workspaces, selection.names)?;
    // The repair pass finishes the archive of such a workspace, which leaves
    // no workspace to clean.
    found.retain(|(key, _)| !repairs.finishes(key));
    let (keys, mut entries) = measured(found, |workspace| {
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
    let need = match selection.limit {
        Limit::Free(need) => Some(need.saturating_sub(repairs.derived_bytes())),
        Limit::Every | Limit::Total(_) => None,
    };
    let limit = match selection.limit {
        Limit::Every => None,
        Limit::Total(limit) => Some(limit),
        Limit::Free(_) => Some(total.saturating_sub(need.unwrap_or(0))),
    };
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
                archiving: selection.archive,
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
        repairs,
        keys,
        entries,
        total,
        need,
        limit,
        picked,
        archives,
        // `Yes` hides its flag, and only its default holds no `--yes`.
        unnamed: (selection.ask == Some(crumbkit::Yes::default()))
            .then_some(Holder(selection.idle)),
    })
}

impl Passes {
    /// Returns the measured workspaces that the disposable pass cleans, which
    /// leaves out those that the archive pass archives.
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

    /// Returns the measured workspaces that the archive pass archives,
    /// each with why.
    pub(super) fn archived_candidates(&self) -> Vec<(&Candidate, &Why)> {
        self.archives
            .chosen
            .iter()
            .filter_map(|(index, why)| match self.entries.get(*index) {
                Some(Ok(candidate)) => Some((candidate, why)),
                _ => None,
            })
            .collect()
    }

    /// Returns whether the disposable pass deletes something of a workspace
    /// that the archive pass archives when its archive refuses after a yes to
    /// the question.
    pub(super) fn falls_back(&self) -> bool {
        self.archives.chosen.iter().any(|(index, _)| {
            self.picked.contains(index)
                && matches!(self.entries.get(*index), Some(Ok(candidate))
                    if from_manifest(&candidate.paths).len() < candidate.paths.len())
        })
    }

    /// Runs the disposable pass of the workspace at `index`, or reports it
    /// on a dry run, and returns its row, or the failure of a workspace
    /// whose paths could not all be deleted.
    fn disposable(
        &self,
        environment: &Environment,
        index: usize,
        candidate: &Candidate,
        planned: bool,
    ) -> Result<CleanRow, MxvFailure> {
        // A refused archive can leave a picked workspace without a path that
        // the pass may delete.
        if self.picked.contains(&index) && !candidate.paths.is_empty() {
            // A workspace that the archive pass keeps, such as one whose
            // archive refuses, says why on the row of its clean.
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
                    "the repair pass freed the space that was needed".to_owned()
                } else if candidate.paths.is_empty() {
                    skipped_reason(&candidate.kept)
                        .unwrap_or_else(|| "it holds no disposable directory".to_owned())
                } else {
                    within_limit_reason(self.total, self.limit.unwrap_or(u64::MAX))
                }
            });
        Ok(candidate.row(CleanState::Kept, Some(reason), self.now))
    }

    /// Runs the disposable pass and then the archive pass, or reports them
    /// on a dry run, and returns each workspace's row or failure with its
    /// key, in the order that the run measured them.
    ///
    /// The disposable pass leaves out each workspace that the archive pass
    /// archives, because an archive deletes the disposable directories
    /// itself, and a deletion here would count as a change to the checkout
    /// when the archive pass checks again that the workspace is idle. A
    /// workspace that the archive pass keeps gets the disposable pass after
    /// all, so a refusal never keeps its build output. That pass keeps the
    /// paths that the question did not name.
    pub(super) fn run(
        mut self,
        output: &mut Run,
        environment: &Environment,
        planned: bool,
        served: &mut Served,
    ) -> Vec<(String, Result<CleanRow, crumbkit::Error>)> {
        let mut rows: Vec<Option<Result<CleanRow, MxvFailure>>> = Vec::new();
        for (index, entry) in self.entries.iter().enumerate() {
            rows.push(match entry {
                Ok(candidate) if self.archives.why(index).is_none() => {
                    Some(self.disposable(environment, index, candidate, planned))
                }
                Ok(_) | Err(_) => None,
            });
        }
        for (index, why) in &self.archives.chosen {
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
                archiving::Outcome::Kept(reason) => {
                    if let Some(holder) = self.unnamed
                        && let Some(Ok(candidate)) = self.entries.get_mut(*index)
                    {
                        candidate.hold_manifest_paths(holder);
                    }
                    let Some(Ok(candidate)) = self.entries.get(*index) else {
                        continue;
                    };
                    self.disposable(environment, *index, candidate, planned)
                        .map(|mut row| {
                            row.reason = Some(reason);
                            row
                        })
                }
            };
            if let Some(slot) = rows.get_mut(*index) {
                *slot = Some(row);
            }
        }
        let now = self.now;
        let mut results = Vec::new();
        for ((key, entry), row) in self.keys.into_iter().zip(self.entries).zip(rows) {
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
