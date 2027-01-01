//! Decides whether what runs still matches the plan, and stops what does not.
//!
//! Each launch records the hash of the process's own part of the plan. A
//! later `up` that finds the process's keeper running leaves it alone when
//! the recorded hash is the current one and the values that the process's
//! plan compares are the recorded ones, as the `values` module says.
//! Otherwise, and when the entry records no hash, `up` resolves the
//! process's environment, stops it as `down` does, and launches it again,
//! with a note that says why. The
//! processes that depend on it keep running, as the apps that depend on a
//! replaced container do, unless their own hash changed. The hash of a
//! sandboxed process covers the ports of the apps it depends on.

use crate::clock::now;
use crate::engine::run::Op;
use crate::engine::run::start_process::Step;
use crate::engine::run::stop::{self, Stopped};
use crate::error::PhaseError;
use crate::plan::{AppPlan, ProcessPlan};
use crate::record::process::{Identity, vouched};
use crate::record::run::{EntryState, PlanHash};
use crate::report::Note;

/// What the run record says of a process that `up` is about to start.
pub(super) enum Recorded {
    /// No keeper or process of it may still run.
    Nothing,
    /// Its keeper or its process is still the one phase started.
    Ours,
    /// A keeper or process of it that phase tried to stop is still there.
    Left,
    /// The process that led the group `0` has ended and the group still
    /// has members, which nothing proves are phase's own, so phase leaves
    /// the group and starts nothing in its place.
    Unverified(u32),
    /// phase may not read a recorded keeper or process of it.
    Unknown,
}

impl Op<'_, '_> {
    /// Returns the note that `up` restarts the running `process` of `app`,
    /// or `None` when its entry records the hash of its current part of
    /// the plan and the digest of its compared values, so `up` leaves it
    /// alone. An entry that records another hash, or none, as an entry that
    /// an older phase wrote, restarts it before phase looks at a value.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Op::value_drift`]. The process then runs on.
    pub(super) fn drift(
        &self,
        app: &AppPlan,
        process: &ProcessPlan,
    ) -> Result<Option<Note>, PhaseError> {
        let Some(record) = self.journal.record() else {
            return Ok(None);
        };
        let (_, entry) = record.host_pair(&app.name, &process.name);
        match entry.and_then(|entry| entry.part_hash.as_ref()) {
            Some(recorded) if *recorded == PlanHash::new(app.process_digest(process)) => {
                let values = entry.and_then(|entry| entry.values.as_ref());
                self.value_drift(app, process, values)
            }
            Some(_) => Ok(Some(Note::plan_changed(&app.name, process.name.clone()))),
            None => Ok(Some(Note::plan_unrecorded(&app.name, process.name.clone()))),
        }
    }

    /// Stops the running `process` of `app`, whose part of the plan
    /// changed, through the stop that `down` and `restart` use, before
    /// `up` starts it again. It returns `None` once nothing of it is left,
    /// and otherwise the step that ends its start: left, or uncertain when
    /// the readiness deadline has passed.
    ///
    /// # Errors
    ///
    /// Returns the errors of the stop.
    pub(super) fn stop_drifted(
        &mut self,
        app: &AppPlan,
        process: &ProcessPlan,
        notes: &mut Vec<Note>,
    ) -> Result<Option<Step>, PhaseError> {
        let target = self.journal.record().and_then(|record| {
            let (keeper, entry) = record.host_pair(&app.name, &process.name);
            stop::target_of(keeper, entry)
        });
        let Some(target) = target else {
            return Ok(None);
        };
        let deadline = self.deadlines.ready;
        let stopped = stop::stop_target(self.engine, &mut self.journal, &target, deadline, notes)?;
        Ok(match stopped {
            Stopped::Stopped => None,
            Stopped::Left if now() >= deadline => Some(Step::Uncertain),
            Stopped::Left => Some(Step::Left),
        })
    }

    /// Returns what the run record says of `process` of `app`: whether
    /// its keeper or its process, as the record names them, still runs.
    pub(super) fn recorded(
        &self,
        app: &AppPlan,
        process: &ProcessPlan,
    ) -> Result<Recorded, PhaseError> {
        let Some(record) = self.journal.record() else {
            return Ok(Recorded::Nothing);
        };
        let (keeper, entry) = record.host_pair(&app.name, &process.name);
        let mut ours = false;
        let mut left = false;
        let mut unverified = None;
        let mut keeper_runs = false;
        let mut keeper_identity = Identity::Gone;
        for (is_keeper, entry) in [(true, keeper), (false, entry)] {
            let Some(entry) = entry else {
                continue;
            };
            let Some(host) = entry.host.as_ref().filter(|_| entry.live()) else {
                continue;
            };
            let mut identity = self.engine.host.identity(host)?;
            if is_keeper {
                keeper_identity = identity;
            } else {
                identity = vouched(keeper_identity, identity);
            }
            match identity {
                Identity::Ours if entry.state == EntryState::Stopping => left = true,
                Identity::Ours => {
                    ours = true;
                    keeper_runs |= is_keeper;
                }
                // A group whose leader has gone and that nothing proves
                // ours may be a stranger's, so `up` starts nothing in its
                // place and reports it as left.
                Identity::LeaderGone => unverified = Some(host.group),
                Identity::Unknown => return Ok(Recorded::Unknown),
                Identity::Reused | Identity::Gone => {}
            }
        }
        // A running keeper still supervises its app, even when the app's
        // entry reads `stopping`, so the process counts as running.
        Ok(if keeper_runs {
            Recorded::Ours
        } else if let Some(group) = unverified {
            Recorded::Unverified(group)
        } else if left {
            Recorded::Left
        } else if ours {
            Recorded::Ours
        } else {
            Recorded::Nothing
        })
    }
}
