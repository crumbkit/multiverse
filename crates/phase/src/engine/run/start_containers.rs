//! Starts the containers of an app as one compose project, through the
//! [`ContainerRunner`](crate::engine::containers::ContainerRunner).
//!
//! [`Op::advance_containers`] goes on with the start until a container has
//! to be waited for, so `up` can launch other apps meanwhile.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use crate::clock::{POLL_INTERVAL, pause};
use crate::engine::containers::{
    Advanced, Before, ContainerRewrite, ContainerStart, ContainersStart, ContainersStarted,
    Rewritten,
};
use crate::engine::run::Op;
use crate::engine::run::order::Chosen;
use crate::engine::run::starting::AppStep;
use crate::error::PhaseError;
use crate::name::{AppName, ProcessName};
use crate::plan::AppPlan;
use crate::plan::container::KEEP_OWNER;
use crate::record::DockerName;
use crate::record::run::{ContainerEntry, EntryState, ObjectKey, Started, VolumeOwner};
use crate::report::{AppOutcome, Note};

/// The start of a container app in progress.
pub(super) struct StartingContainers<'p> {
    /// The app.
    pub(super) app: &'p AppPlan,
    /// The app's processes that `up` chose.
    chosen: Vec<&'p ProcessName>,
    /// The runner's start, from the first turn until it ends.
    start: Option<Box<dyn ContainersStart + 'p>>,
    /// How many processes the start has not reached.
    unreached: usize,
    /// What the start has started so far.
    pub(super) started: ContainersStarted,
    /// How many containers of `started` the record holds with their hash,
    /// because the wait for them has ended.
    pub(super) settled: usize,
    /// The processes whose container Docker may still be creating for an
    /// earlier `up`. No answer to this `up` settles them.
    pub(super) creating: BTreeSet<ProcessName>,
    /// Whether the start launches any process, and does not only check the
    /// volumes of the running ones.
    launches: bool,
    /// Whether the start replaces a container that ran before this `up`.
    replaces: bool,
    /// The notes so far.
    pub(super) notes: Vec<Note>,
}

impl<'p> StartingContainers<'p> {
    /// Returns the start of the containers of `choice`, which has begun
    /// none of them.
    pub(super) fn new(choice: &Chosen<'p>) -> Self {
        Self {
            app: choice.app,
            chosen: choice
                .processes
                .iter()
                .map(|process| &process.name)
                .collect(),
            start: None,
            unreached: choice.processes.len(),
            started: ContainersStarted::default(),
            settled: 0,
            creating: BTreeSet::new(),
            launches: false,
            replaces: false,
            notes: Vec::new(),
        }
    }

    /// Returns how many processes the start has not reached.
    pub(super) const fn unreached(&self) -> usize {
        self.unreached
    }

    /// Leaves `time`, in which `up` could not look at the app, out of the
    /// ready timeout of the container that the start waits for.
    pub(super) fn put_off(&mut self, time: Duration) {
        if let Some(start) = &mut self.start {
            start.put_off(time);
        }
    }

    /// Returns the app, when its start waits for a container and replaced
    /// one that ran before.
    pub(super) fn replacement(&self) -> Option<&AppName> {
        (self.replaces && self.start.is_some()).then_some(&self.app.name)
    }

    /// Ends the start before its containers are ready, because the caller
    /// cancelled the operation, and returns the notes so far.
    pub(super) fn into_notes(self) -> Vec<Note> {
        self.notes
    }

    /// Ends the start because another app failed, and returns the app's
    /// outcome and notes. Its containers keep running. The record holds no
    /// hash of the one that is not ready, so the next `up` replaces it.
    pub(super) fn left_waiting(self) -> (AppOutcome, Vec<Note>) {
        (self.outcome(), self.notes)
    }

    /// Returns the outcome of the app when none of its containers failed.
    pub(super) const fn outcome(&self) -> AppOutcome {
        if !self.launches {
            AppOutcome::AlreadyRunning
        } else if self.replaces {
            AppOutcome::Restarted
        } else {
            AppOutcome::Started
        }
    }
}

impl<'e> Op<'e, '_> {
    /// Starts the processes of the container app `choice` and waits for
    /// each.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Op::advance_containers`].
    pub(super) fn start_containers(&mut self, choice: &Chosen<'_>) -> Result<AppStep, PhaseError> {
        let mut starting = StartingContainers::new(choice);
        loop {
            if let Some(step) = self.advance_containers(&mut starting)? {
                return Ok(step);
            }
            pause(POLL_INTERVAL);
        }
    }

    /// Goes on with the start of the container app of `starting` through
    /// the container runner until a container has to be waited for, and
    /// returns how the app's start ended, or `None` while it goes on. A
    /// process whose recorded container still runs, as the runner checks
    /// it, is left alone, and an app whose processes all still run is
    /// already running. When a container fails to start, it stops the
    /// containers of this app that the operation started.
    ///
    /// # Errors
    ///
    /// Returns the errors of writing the record.
    pub(super) fn advance_containers<'p>(
        &mut self,
        starting: &mut StartingContainers<'p>,
    ) -> Result<Option<AppStep>, PhaseError>
    where
        'e: 'p,
    {
        let app = &starting.app.name;
        let (mut start, first) = match starting.start.take() {
            Some(start) => (start, false),
            None => match self.begin_containers(starting) {
                Ok(start) => (start, true),
                Err(step) => return Ok(Some(*step)),
            },
        };
        let journal = &mut self.journal;
        let creating = &mut starting.creating;
        let mut before = |step: Before<'_>| match step {
            Before::Container(process) => {
                if journal.container_launching(app, process)? {
                    creating.insert(process.clone());
                }
                Ok(())
            }
            Before::Create(process, hash) => journal.container_asked(app, process, hash),
            Before::VolumeOwner(volume) => {
                journal.started(&ObjectKey::Volume(volume.clone()), Started::Volume(None))
            }
        };
        let advanced = start.advance(&mut before, &mut starting.started);
        let unreached = start.unreached();
        let launched = first || unreached != starting.unreached;
        starting.unreached = unreached;
        // The flag is read once, so the record and the outcome agree on
        // whether a cancel ended the wait.
        let cancelled = self.cancel.is_cancelled();
        let unended = cancelled || advanced == Advanced::Waits;
        self.record_containers(starting, launched, unended)?;
        if advanced == Advanced::Waits {
            starting.start = Some(start);
            return Ok(None);
        }
        self.end_containers(starting, cancelled).map(Some)
    }

    /// Returns the runner's start of the processes of `starting` that do
    /// not run as planned, or how the app's start ended without one.
    fn begin_containers<'p>(
        &self,
        starting: &mut StartingContainers<'p>,
    ) -> Result<Box<dyn ContainersStart + 'p>, Box<AppStep>>
    where
        'e: 'p,
    {
        let app = starting.app;
        let chosen: BTreeSet<&ProcessName> = starting.chosen.iter().copied().collect();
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
                Err(error) => {
                    return Err(Box::new(AppStep::Done(
                        AppOutcome::errored(&error),
                        Vec::new(),
                    )));
                }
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
                    return Err(Box::new(AppStep::Cancelled(notes)));
                }
                Err(error) => {
                    return Err(Box::new(AppStep::Done(AppOutcome::errored(&error), notes)));
                }
            }
        }
        let processes: Vec<ProcessName> = starting
            .chosen
            .iter()
            .filter(|process| !running.contains(**process))
            .map(|process| (*process).clone())
            .collect();
        // The running containers' volumes are checked even when no
        // container is replaced, so an app with volumes goes to the runner.
        if processes.is_empty() && !checks_volume_owners(app, &running) {
            return Err(Box::new(AppStep::Done(AppOutcome::AlreadyRunning, notes)));
        }
        // The record cannot tell a container that crashed from one that
        // `start` replaces because its plan changed, so a process whose
        // entry reads running counts as running before this `up`.
        starting.replaces = recorded
            .iter()
            .any(|entry| processes.contains(&entry.process));
        starting.launches = !processes.is_empty();
        starting.unreached = processes.len();
        starting.notes = notes;
        Ok(self.engine.containers.start(ContainerStart {
            workspace: self.workspace.clone(),
            app,
            processes,
            env: self.env,
            build: self.deadlines.build,
            deadline: self.deadlines.ready,
            cancel: self.cancel,
            running: running.into_iter().collect(),
            owners: self.recorded_volume_owners(),
        }))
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
