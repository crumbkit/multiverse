//! Records what a container app's start has started after each turn of it,
//! and ends the app's start once the runner's has ended.

use std::collections::BTreeSet;

use crate::engine::run::start_containers::StartingContainers;
use crate::engine::run::starting::AppStep;
use crate::engine::run::{Begun, Op, StopsByApp};
use crate::error::PhaseError;
use crate::name::{AppName, ProcessName};
use crate::record::run::{ObjectKey, Started};
use crate::report::{AppOutcome, Note};

impl Op<'_, '_> {
    /// Records what `starting` has started since the last turn, in which it
    /// `launched` a process or prepared the app. `unended` says that the
    /// wait for a container that is not ready goes on, or that a cancel
    /// ended it.
    ///
    /// Such a container is recorded with its id, so a cancelled or killed
    /// `up` and the next `down` find it, and without its hash, which follows
    /// once the wait has ended. A container whose wait a cancel ended never
    /// gets the hash, so when the stop that follows is cut short, the next
    /// `up` replaces it.
    pub(super) fn record_containers(
        &mut self,
        starting: &mut StartingContainers<'_>,
        launched: bool,
        unended: bool,
    ) -> Result<(), PhaseError> {
        let app = &starting.app.name;
        let started = &mut starting.started;
        let begun = |begun: &Begun| matches!(begun, Begun::Containers(name) if name == app);
        if started.containers.len() <= started.removed.len() {
            self.started.retain(|one| !begun(one));
        } else if !self.started.iter().any(begun) {
            self.started.push(Begun::Containers(app.clone()));
        }
        if let Some(reason) = started.owners_unchecked.take() {
            starting
                .notes
                .push(Note::volume_owner_unchecked(app, &reason));
        }
        if launched {
            for (name, id) in &started.networks {
                self.journal.started(
                    &ObjectKey::Network(name.clone()),
                    Started::Network(id.clone()),
                )?;
            }
            for (name, owner) in &started.volumes {
                self.journal.started(
                    &ObjectKey::Volume(name.clone()),
                    Started::Volume(owner.clone()),
                )?;
            }
        }
        for container in started.containers.iter().skip(starting.settled) {
            if unended && container.ready.is_none() {
                if launched {
                    self.journal
                        .container_waits(app, &container.process, &container.id)?;
                }
                continue;
            }
            let key = ObjectKey::Container(app.clone(), container.process.clone());
            let hash = container.plan_hash.clone();
            self.journal
                .started(&key, Started::Container(container.id.clone(), hash))?;
            if let Some(ready) = &container.ready {
                self.journal.ready(&key, ready.clone())?;
            }
            starting.settled += 1;
        }
        Ok(())
    }

    /// Returns how the app of `starting` ended, whose runner's start has
    /// ended, after stopping its containers when one failed to start.
    /// `cancelled` says whether the caller had cancelled the operation when
    /// [`Op::record_containers`] recorded them.
    pub(super) fn end_containers(
        &mut self,
        starting: &mut StartingContainers<'_>,
        cancelled: bool,
    ) -> Result<AppStep, PhaseError> {
        let app = &starting.app.name;
        let started = std::mem::take(&mut starting.started);
        let mut notes = std::mem::take(&mut starting.notes);
        self.record_not_made(app, &started.not_made, &starting.creating)?;
        for process in started.removed {
            self.journal
                .stopped(&ObjectKey::Container(app.clone(), process))?;
        }
        if let Some(error) = started.failure {
            return Ok(AppStep::Done(AppOutcome::errored(&error), notes));
        }
        if cancelled {
            return Ok(AppStep::Cancelled(notes));
        }
        if started.uncertain.is_some() {
            return Ok(AppStep::Done(AppOutcome::StartUncertain, notes));
        }
        let Some((process, problem)) = started.problem else {
            let outcome = starting.outcome();
            if outcome == AppOutcome::Restarted {
                self.started.retain(|begun| begun.app() != app);
            }
            return Ok(AppStep::Done(outcome, notes));
        };
        let (own, others) = std::mem::take(&mut self.started)
            .into_iter()
            .partition(|begun| begun.app() == app);
        self.started = others;
        self.stop_each(own, &mut StopsByApp::new(), &mut notes)?;
        Ok(AppStep::Done(AppOutcome::failed(process, problem), notes))
    }

    /// Records each process of `not_made`, processes of `app` for which
    /// Docker made no container, as never asked for, except those of
    /// `creating`.
    fn record_not_made(
        &mut self,
        app: &AppName,
        not_made: &[ProcessName],
        creating: &BTreeSet<ProcessName>,
    ) -> Result<(), PhaseError> {
        for process in not_made {
            if !creating.contains(process) {
                self.journal.container_not_made(app, process)?;
            }
        }
        Ok(())
    }
}
