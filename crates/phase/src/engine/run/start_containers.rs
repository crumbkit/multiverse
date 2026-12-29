//! Starts the containers of an app as one compose project, through the
//! [`ContainerRunner`](crate::engine::containers::ContainerRunner).

use std::collections::{BTreeMap, BTreeSet};

use crate::engine::containers::{Before, ContainerRewrite, ContainerStart, Rewritten};
use crate::engine::run::order::Chosen;
use crate::engine::run::starting::AppStep;
use crate::engine::run::{Begun, Op, StopsByApp};
use crate::error::PhaseError;
use crate::name::{AppName, ProcessName};
use crate::plan::AppPlan;
use crate::plan::container::KEEP_OWNER;
use crate::record::DockerName;
use crate::record::run::{ContainerEntry, EntryState, ObjectKey, Started, VolumeOwner};
use crate::report::{AppOutcome, Note};

impl Op<'_, '_> {
    /// Starts the processes of the container app `choice` through the
    /// container runner. A process whose recorded container still runs, as
    /// the runner checks it, is left alone, and an app whose processes all
    /// still run is already running. When the caller cancels or a container
    /// fails to start, the operation stops the containers it started.
    pub(super) fn start_containers(&mut self, choice: &Chosen<'_>) -> Result<AppStep, PhaseError> {
        let app = choice.app;
        let mark = self.started.len();
        let chosen: BTreeSet<&ProcessName> = choice
            .processes
            .iter()
            .map(|process| &process.name)
            .collect();
        let recorded: Vec<ContainerEntry> = self
            .recorded_containers(&app.name, Some(&chosen))
            .into_iter()
            .filter(|entry| entry.state == EntryState::Running && entry.id.is_some())
            .collect();
        let mut running: BTreeSet<ProcessName> = if recorded.is_empty() {
            BTreeSet::new()
        } else {
            match self
                .engine
                .containers
                .running(&self.workspace, app, &recorded)
            {
                Ok(running) => running.into_iter().collect(),
                Err(error) => return Ok(AppStep::Done(AppOutcome::errored(&error), Vec::new())),
            }
        };
        // Each `up` writes the secret files of a container that still runs
        // again from a fresh environment, and replaces one that cannot
        // receive them. A rewrite that fails leaves the container running
        // with its earlier files, which a note reports. Docker that cannot
        // be reached fails the app, because phase cannot tell what the
        // container holds.
        let mut notes = Vec::new();
        for entry in &recorded {
            if !running.contains(&entry.process) {
                continue;
            }
            let rewrite = ContainerRewrite {
                workspace: &self.workspace,
                app,
                entry,
                env: self.env,
                deadline: self.deadlines.ready,
                cancel: self.cancel,
            };
            match self.engine.containers.rewrite(&rewrite) {
                Ok(Rewritten::NoFiles) => {}
                Ok(Rewritten::Written { files, removed }) => notes.push(Note::secrets_rewritten(
                    &app.name,
                    entry.process.clone(),
                    files,
                    removed,
                )),
                Ok(Rewritten::Kept { reason }) => notes.push(Note::secrets_kept(
                    &app.name,
                    entry.process.clone(),
                    &reason,
                )),
                Ok(Rewritten::Replace) => {
                    running.remove(&entry.process);
                }
                Err(_) if self.cancel.is_cancelled() => {
                    return Ok(AppStep::Cancelled(notes));
                }
                Err(error) => return Ok(AppStep::Done(AppOutcome::errored(&error), notes)),
            }
        }
        let processes: Vec<ProcessName> = choice
            .processes
            .iter()
            .map(|process| process.name.clone())
            .filter(|process| !running.contains(process))
            .collect();
        // The running containers' volumes are checked even when no
        // container is replaced, so an app with volumes goes to the runner.
        if processes.is_empty() && !checks_volume_owners(app, &running) {
            return Ok(AppStep::Done(AppOutcome::AlreadyRunning, notes));
        }
        // The record cannot tell a container that crashed from one that
        // `start` replaces because its plan changed, so a process whose
        // entry reads running counts as running before this `up`.
        let replaced = recorded
            .iter()
            .any(|entry| processes.contains(&entry.process));
        let left_running: Vec<ProcessName> = running.iter().cloned().collect();
        let owners = self.recorded_volume_owners();
        let start = ContainerStart {
            workspace: &self.workspace,
            app,
            processes: &processes,
            env: self.env,
            build: self.deadlines.build,
            deadline: self.deadlines.ready,
            cancel: self.cancel,
            running: &left_running,
            owners: &owners,
        };
        // The processes whose container Docker may still be creating for an
        // earlier `up`. No answer to this `up` settles them.
        let mut creating: BTreeSet<ProcessName> = BTreeSet::new();
        let journal = &mut self.journal;
        let mut before = |step: Before<'_>| match step {
            Before::Container(process) => {
                if journal.container_launching(&app.name, process)? {
                    creating.insert(process.clone());
                }
                Ok(())
            }
            Before::Create(process, hash) => journal.container_asked(&app.name, process, hash),
            Before::VolumeOwner(volume) => {
                journal.started(&ObjectKey::Volume(volume.clone()), Started::Volume(None))
            }
        };
        let started = self.engine.containers.start(&start, &mut before);
        if started.containers.len() > started.removed.len() {
            self.started.push(Begun::Containers(app.name.clone()));
        }
        for (name, id) in started.networks {
            self.journal
                .started(&ObjectKey::Network(name), Started::Network(id))?;
        }
        for (name, owner) in started.volumes {
            self.journal
                .started(&ObjectKey::Volume(name), Started::Volume(owner))?;
        }
        for container in started.containers {
            let key = ObjectKey::Container(app.name.clone(), container.process);
            self.journal
                .started(&key, Started::Container(container.id, container.plan_hash))?;
            if let Some(ready) = container.ready {
                self.journal.ready(&key, ready)?;
            }
        }
        self.record_not_made(&app.name, &started.not_made, &creating)?;
        for process in started.removed {
            self.journal
                .stopped(&ObjectKey::Container(app.name.clone(), process))?;
        }
        if let Some(reason) = &started.owners_unchecked {
            notes.push(Note::volume_owner_unchecked(&app.name, reason));
        }
        if let Some(error) = started.failure {
            return Ok(AppStep::Done(AppOutcome::errored(&error), notes));
        }
        if self.cancel.is_cancelled() {
            return Ok(AppStep::Cancelled(notes));
        }
        if started.uncertain.is_some() {
            return Ok(AppStep::Done(AppOutcome::StartUncertain, notes));
        }
        let Some((process, problem)) = started.problem else {
            let outcome = if processes.is_empty() {
                AppOutcome::AlreadyRunning
            } else if replaced {
                self.started.truncate(mark);
                AppOutcome::Restarted
            } else {
                AppOutcome::Started
            };
            return Ok(AppStep::Done(outcome, notes));
        };
        self.stop_since(mark, &mut StopsByApp::new(), &mut notes)?;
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

    /// Returns the owner that the run record says phase gave each
    /// volume, by the volume's name, leaving out a volume without one.
    fn recorded_volume_owners(&self) -> BTreeMap<DockerName, VolumeOwner> {
        self.journal
            .record()
            .map(|record| {
                record
                    .volumes
                    .iter()
                    .filter_map(|entry| Some((entry.name.clone(), entry.owner.clone()?)))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Returns the containers of `app` that the record names as not
    /// stopped, of the processes in `only` when it is given.
    pub(super) fn recorded_containers(
        &self,
        app: &AppName,
        only: Option<&BTreeSet<&ProcessName>>,
    ) -> Vec<ContainerEntry> {
        self.journal
            .record()
            .map(|record| {
                record
                    .containers
                    .iter()
                    .filter(|entry| {
                        &entry.app == app
                            && only.is_none_or(|only| only.contains(&entry.process))
                            && entry.state != EntryState::Stopped
                    })
                    .cloned()
                    .collect()
            })
            .unwrap_or_default()
    }
}

/// Reports whether `up` checks the owner of a volume of the running
/// processes of `app` that `running` names: `app` does not say `keep`, and
/// one of them mounts a workspace volume.
fn checks_volume_owners(app: &AppPlan, running: &BTreeSet<ProcessName>) -> bool {
    app.container.owner.as_deref() != Some(KEEP_OWNER)
        && app
            .processes
            .iter()
            .filter(|process| running.contains(&process.name))
            .any(|process| !process.volumes.is_empty() || !app.container.caches.is_empty())
}
