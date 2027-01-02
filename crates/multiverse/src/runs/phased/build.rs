//! `build`: runs the `build` command of each selected process before `up`
//! or `restart` starts anything, under one place from the machine's job
//! limiter, with a bounded output queue and the [`Admission`] / [`Place`]
//! protocol.
//!
//! A heavy build must not hold one of the machine's places for a server's
//! whole life, so a `build` step is separate from a process's `argv`. Only
//! the `mxv` crate links the limiter. It implements [`Admission`], so this
//! crate names none of its types.
//!
//! [`Runs::build`] returns a [`BuildsPassed`] only when every build exited
//! 0, or when none is declared, and [`Runs::up`] takes one by value. So
//! `up` and a restart's stop are reached only after a build has passed, and
//! a build that fails stops, starts and replaces nothing.
//!
//! The missing approvals are named and the secrets are read before the first
//! build, so a person unlocks 1Password at the start and can then leave. The
//! [`BuildsPassed`] carries the values to `up`, and no build receives one.
//!
//! These are the limits that this design accepts. Each says what it misses
//! and what would replace it.
//!
//! - While a build waits and runs, the caller holds the workspace's lock, so
//!   other commands that need it fail as busy, and `mxv reclaim` skips the
//!   workspace. Taking the lock only around the start, with a check that
//!   nothing changed during the build, would replace this.
//! - `up` asks for a place even when every build has nothing to do, unless
//!   each of them sets `gate = false`, so an `up` of a running workspace can
//!   wait on a busy machine. A step that asks
//!   each build tool whether it has work would replace this, and no such
//!   question exists across tools.
//! - A build that survives a `SIGKILL` of mxv runs on, uncounted, because
//!   macOS has no parent-death signal. A small supervising process that holds
//!   the place and outlives mxv would replace this.
//! - A build runs in a process group of its own, and phase kills what is
//!   left of that group with `KILL`, with no `TERM` first, when the build
//!   exits, so a compiler's daemon that
//!   stays in the group ends with the build, and mxv writes a line that
//!   says so to the build's output. A process that starts a session of its
//!   own leaves the group and runs on. When it keeps the build's output
//!   open, phase reads that output for at most two seconds after the build
//!   exits: up to one second (`crumbkit_process::REAP_GRACE`) while the
//!   build's group empties, and one more (`crumbkit_process::DRAIN_GRACE`). After that
//!   the pipe has no reader, so the process's next write fails, and by
//!   default it dies of `SIGPIPE`. Giving each build a log file of its own,
//!   which needs no copying, would replace this.
//! - A build's output reaches the admission's stream through a queue of at
//!   most [`MOST_QUEUED`] bytes and a thread of its own, so a stream that
//!   stops accepting writes, such as a pipe whose reader has paused, does
//!   not hold the build past its deadline or a cancel. While the queue is
//!   full, phase's reader of the build's output waits for room until the
//!   deadline passes or the build is cancelled, and then drops what the
//!   build writes, so a build that writes while the stream is stuck waits
//!   until its deadline. Once phase returns, mxv waits at most
//!   [`OUTPUT_GRACE`] for the queue to reach the stream, and leaves the
//!   rest to the thread, which writes it if the stream accepts writes
//!   again before mxv exits. Writing each build's output to a log file of
//!   its own would replace this.

use std::collections::VecDeque;
use std::io::{self, Write};
use std::path::Path;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, mpsc};
use std::time::{Duration, Instant};

use phase::{
    AppName, Cancel, ChildStatus, ExecFinished, ExecIo, ExecOutcome, ExecRequest, PhaseError,
    VariableName, WorkspaceId,
};

use super::down::{blocked, startable};
use super::exec::EXEC_WAIT;
use super::{app, main_process};
use crate::clock;
use crate::error::Error;
use crate::manifest::{Command, Manifest, Selected};
use crate::name::WorkspaceName;
use crate::phase_plan::secrets::{AskedSecret, SecretFailure};
use crate::phase_plan::{self, Built, Unrunnable};
use crate::record::Workspace;
use crate::runs::{ProcessStatus, Runs, WorkspaceLock};
use crate::store::Store;

mod secrets;
#[cfg(test)]
mod tests;

use secrets::{Checked, unapproved};
pub(super) use secrets::{ReadSecrets, Reading, unreadable};
pub use secrets::{SecretAsk, SecretAsks};

/// How long a build's output may take to reach the admission's stream once
/// phase has returned. It passes only when the stream has stopped
/// accepting writes.
const OUTPUT_GRACE: Duration = Duration::from_secs(2);

/// The most bytes of a build's output that wait for the admission's stream.
const MOST_QUEUED: usize = 1024 * 1024;

/// How often a reader that waits for room in a full queue checks the
/// deadline and the cancel flag.
const ROOM_CHECK: Duration = Duration::from_millis(50);

/// What [`Admission::admit`] asks for: one place for all of a command's
/// builds.
#[derive(Debug)]
#[non_exhaustive]
pub struct Asked<'a> {
    /// The directory of the first build, which the limiter matches against
    /// the person's priorities.
    pub cwd: &'a Path,
    /// The name that the limiter shows for the job.
    pub label: &'a str,
    /// The workspace that the job runs in, which the limiter shows beside
    /// the job, so the limiter need not find it from `cwd`.
    pub workspace: &'a WorkspaceName,
    /// The command text that the limiter shows for the job.
    pub command: &'a str,
    /// Whether the work needs a place. It is `false` for the builds of a
    /// command when each of them sets `gate = false`, and the admission then
    /// starts them without waiting. A task has
    /// `true`, and its host decides whether to ask.
    pub needs_place: bool,
    /// The flag that the admission sets when the person interrupts the
    /// builds. The admission may watch for that only once it has a place,
    /// because the wait for a place cannot be cancelled.
    pub cancel: &'a Cancel,
}

/// The units that a command starts, which [`Runs::build`] builds first.
///
/// [`Runs::build`]: crate::runs::Runs::build
#[derive(Clone, Copy, Debug)]
pub struct Starting<'a> {
    /// The units that the command names, or none for all of them.
    pub(in crate::runs::phased) names: &'a [String],
    /// Whether the command stops those units first. Their secrets are then
    /// read although they run.
    pub(in crate::runs::phased) restart: bool,
}

impl<'a> Starting<'a> {
    /// Returns the start of the units `names`, or of every unit when `names` is
    /// empty, which leaves a running unit alone.
    #[must_use]
    pub const fn up(names: &'a [String]) -> Self {
        Self {
            names,
            restart: false,
        }
    }

    /// Returns the restart of the units `names`, or of every unit when `names`
    /// is empty.
    #[must_use]
    pub const fn restart(names: &'a [String]) -> Self {
        Self {
            names,
            restart: true,
        }
    }
}

/// The secrets of one unit that no person granted, and what becomes of the unit.
#[derive(Clone, Copy, Debug)]
pub struct Unapproved<'a> {
    /// The secrets, at least one.
    pub secrets: &'a [AskedSecret],
    /// Whether the command starts the unit without them, as far as it knows
    /// before it reads the other secrets.
    pub starts: bool,
    /// Whether the unit runs, so that it keeps running when the command does not
    /// start it.
    pub runs: bool,
}

/// What a command found about its units' secrets, which a person reads before
/// the command goes on. It holds no value.
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub enum BeforeBuilds<'a> {
    /// No person granted these secrets, by unit, in start order.
    NotGranted(&'a [Unapproved<'a>]),
    /// The command reads the secrets of `units` from 1Password now, and a
    /// person may have to unlock it.
    Unlocking {
        /// The units, in start order, or the one task, such as `the task
        /// report`.
        units: &'a [&'a str],
        /// How long 1Password may take to answer.
        wait: Duration,
    },
}

/// A way to wait for a place on the machine before heavy work starts.
pub trait Admission {
    /// Waits until the work `asked` describes may start, and returns the
    /// place that counts it as running. A machine that is busy for an hour
    /// holds the work for an hour. An admission may stop waiting on its own
    /// and let the work start, as mxv's deadband admission does when a
    /// daemon of deadband 0.4 or later that queued the work sends no line
    /// for 16 seconds. Work whose [`Asked::needs_place`] is false does not
    /// wait.
    fn admit(&mut self, asked: &Asked<'_>) -> Box<dyn Place>;

    /// Returns where the output of one build is copied. A build always
    /// writes to a pipe that this library copies from.
    fn output(&self) -> Box<dyn Write + Send>;

    /// Tells the person what `told` holds, before the command waits for it or
    /// goes on. `builds` says whether builds follow. The default says nothing.
    fn before_builds(&mut self, told: &BeforeBuilds<'_>, builds: bool) {
        let _ = (told, builds);
    }
}

/// A place on the machine, which counts the work as running until it ends.
pub trait Place {
    /// Returns the variables that the work starts with.
    fn variables(&self) -> Vec<(VariableName, String)>;

    /// Ends the work with `exit_code`, which is `None` when a signal ended
    /// it or it did not start. It takes `self`, so a place ends only once.
    fn end(self: Box<Self>, exit_code: Option<i32>);
}

/// How [`Runs::build`](crate::runs::Runs::build) ended.
#[derive(Debug)]
#[must_use]
pub enum BuildEnd<'lock> {
    /// Every build exited 0, or the selection declares none.
    Passed(BuildsPassed<'lock>),
    /// A build did not pass, and the builds after it did not run.
    Stopped {
        /// The process whose build did not pass.
        process: String,
        /// Why it did not pass.
        why: BuildStop,
    },
    /// The manifest declares no process with the name.
    UnknownProcess(String),
    /// phase cannot run the manifest.
    Unrunnable(Unrunnable),
    /// Every unit that the command names lacks a secret or depends on a unit
    /// that does, so nothing was built, stopped or started.
    Refused {
        /// The status of each selected unit that depends on one of
        /// `withheld`, with a note that says so.
        statuses: Vec<ProcessStatus>,
        /// Each unit that lacks a secret, with the reason.
        withheld: Vec<SecretFailure>,
    },
}

/// Why a build did not pass.
#[derive(Debug)]
pub enum BuildStop {
    /// The build ended with a status other than 0.
    Failed {
        /// The build's exit code, or `None` when a signal ended it.
        code: Option<i32>,
        /// The signal that ended the build, or `None`.
        signal: Option<i32>,
    },
    /// The build could not start.
    Unstartable {
        /// Why, in phase's words, which hold no variable's value.
        reason: String,
    },
    /// The builds outlived the deadline of
    /// [`Runs::build`](crate::runs::Runs::build), so phase ended this one's
    /// process group, or this one did not start.
    TimedOut {
        /// How long the builds ran.
        waited: Duration,
    },
    /// The person interrupted the builds, so phase ended this one's process
    /// group.
    Interrupted,
}

impl BuildStop {
    /// Returns the exit code that the place ends with.
    const fn exit_code(&self) -> Option<i32> {
        match self {
            Self::Failed { code, .. } => *code,
            Self::Unstartable { .. } | Self::TimedOut { .. } | Self::Interrupted => None,
        }
    }
}

/// The proof that every build of one command passed, while it holds the
/// workspace's lock. Only [`Runs::build`] makes one, and [`Runs::up`] takes
/// it by value.
#[derive(Debug)]
#[must_use = "only a BuildsPassed lets `up` start the workspace's units"]
pub struct BuildsPassed<'lock> {
    /// The workspace's lock, which the proof borrows so that the proof
    /// cannot outlive it and so that `up` can check its name.
    pub(super) lock: &'lock WorkspaceLock,
    /// The units that were left out under the lock, because a required
    /// secret of each has no grant or could not be read. Neither they nor the units
    /// that depend on them were built, and `up` starts none of them.
    pub(super) withheld: Vec<SecretFailure>,
    /// The secrets of the units that start, which go when `up` ends.
    pub(super) secrets: ReadSecrets,
    /// Whether a build ran, so that what was read before may be stale.
    pub(super) built: bool,
    /// The cancel flag that the builds watched, which `up` passes to phase,
    /// so a person who interrupts `up` while it starts the units stops what
    /// it started.
    pub(super) cancel: Cancel,
}

impl BuildsPassed<'_> {
    /// Returns the cancel flag that the builds watched and that
    /// [`Runs::up`] passes to phase, which a host sets when the person
    /// interrupts `up` while it starts the units.
    #[must_use]
    pub const fn cancel(&self) -> &Cancel {
        &self.cancel
    }
}

/// One build of a command.
struct Step<'a> {
    /// The process that the build belongs to.
    process: &'a str,
    /// The build's program and arguments.
    command: &'a Command,
    /// Whether the build waits for a place from the job limiter.
    gate: bool,
}

/// What the builds of one command run with.
struct Builds<'a> {
    /// The run files and the phase that run the builds.
    runs: &'a Runs,
    /// The workspace's stable id.
    id: &'a WorkspaceId,
    /// The workspace's plan and its variables.
    built: &'a Built,
    /// The variables of the place.
    variables: &'a [(VariableName, String)],
    /// Where each build's output is copied.
    admission: &'a dyn Admission,
    /// The flag that stops the build that runs.
    cancel: &'a Cancel,
    /// The time at which phase stops the build that runs, and after which
    /// no build starts.
    deadline: Instant,
    /// When the builds' time started.
    started: Instant,
}

/// Returns the words of the job that the limiter shows for `steps`: each
/// process's name and its command.
fn job_text(steps: &[Step<'_>]) -> String {
    steps
        .iter()
        .map(|step| format!("{}: {}", step.process, step.command.words().join(" ")))
        .collect::<Vec<_>>()
        .join("; ")
}

impl Builds<'_> {
    /// Runs the build `step`, and returns `None` when it passed.
    fn run(&self, step: &Step<'_>) -> Result<Option<BuildStop>, Error> {
        if let Some(stopped) = self.stopped() {
            return Ok(Some(stopped));
        }
        let (Some(app), Some(process)) = (app(step.process), main_process()) else {
            return Ok(Some(BuildStop::Unstartable {
                reason: "the process's name is not one that phase can run".to_owned(),
            }));
        };
        let Ok(output) = BuildOutput::start(self.admission.output()) else {
            return Ok(Some(BuildStop::Unstartable {
                reason: "mxv could not start the thread that copies the build's output".to_owned(),
            }));
        };
        let request = ExecRequest::new(
            app,
            process,
            step.command.words().to_vec(),
            self.copied_to(&output),
        )
        .with_variables(self.variables.to_vec())
        .with_deadline(self.deadline);
        let ended = self.runs.phase.exec(
            &self.built.plan,
            request,
            &self.built.environment,
            clock::now() + EXEC_WAIT,
            self.cancel,
        );
        if let Ok(finished) = &ended
            && finished.survivors()
        {
            let line = format!(
                "mxv stopped processes that the build of {} left running.\n",
                step.process
            );
            output.add(line.into_bytes(), self.deadline, self.cancel);
        }
        output.finish();
        match ended {
            Ok(finished) => Ok(self.ended(&finished)),
            Err(PhaseError::ExecUnstartable { reason, .. }) => {
                Ok(Some(BuildStop::Unstartable { reason }))
            }
            Err(other) => Err(self.runs.phase_error(self.id, other)),
        }
    }

    /// Returns why the build that ended as `finished` did not pass, or
    /// `None` when it passed.
    fn ended(&self, finished: &ExecFinished) -> Option<BuildStop> {
        match (finished.outcome(), finished.status()) {
            (ExecOutcome::TimedOut, _) => Some(BuildStop::TimedOut {
                waited: self.started.elapsed(),
            }),
            (ExecOutcome::Cancelled, _) => Some(BuildStop::Interrupted),
            (_, ChildStatus::Code(0)) => self.stopped(),
            (_, ChildStatus::Code(code)) => Some(BuildStop::Failed {
                code: Some(code),
                signal: None,
            }),
            (_, ChildStatus::Signal(signal)) => Some(BuildStop::Failed {
                code: None,
                signal: Some(signal),
            }),
            (_, _) => Some(BuildStop::Failed {
                code: None,
                signal: None,
            }),
        }
    }

    /// Returns why the builds must stop now, or `None`: the deadline has
    /// passed, or the person interrupted them.
    fn stopped(&self) -> Option<BuildStop> {
        if clock::now() >= self.deadline {
            Some(BuildStop::TimedOut {
                waited: self.started.elapsed(),
            })
        } else if self.cancel.is_cancelled() {
            Some(BuildStop::Interrupted)
        } else {
            None
        }
    }

    /// Returns the streams of a build: empty standard input, and both
    /// output streams copied as whole lines to `output`. They are
    /// [`ExecIo::Copied`], so the build runs in a process group of its own,
    /// which phase ends on a cancel, at the deadline and when the build
    /// exits.
    fn copied_to(&self, output: &Arc<BuildOutput>) -> ExecIo {
        let output = Arc::clone(output);
        let deadline = self.deadline;
        let cancel = self.cancel.clone();
        ExecIo::copied(move |bytes| output.add(bytes.to_vec(), deadline, &cancel))
    }
}

/// The queue between phase's readers of a build's output and the thread
/// that writes it to the admission's stream, as the module docs describe.
struct BuildOutput {
    /// The output that waits for the stream.
    queue: Mutex<Queued>,
    /// Signalled when output is added, taken or the queue closes.
    changed: Condvar,
    /// Closes when the thread ends.
    ended: Mutex<mpsc::Receiver<()>>,
}

/// The output that waits for the admission's stream.
#[derive(Default)]
struct Queued {
    /// The chunks, oldest first.
    chunks: VecDeque<Vec<u8>>,
    /// The bytes of all the chunks.
    bytes: usize,
    /// Whether no more output comes.
    closed: bool,
}

impl BuildOutput {
    /// Starts the thread that writes the queue's output to `writer`.
    fn start(writer: Box<dyn Write + Send>) -> io::Result<Arc<Self>> {
        let (done, ended) = mpsc::channel::<()>();
        let output = Arc::new(Self {
            queue: Mutex::new(Queued::default()),
            changed: Condvar::new(),
            ended: Mutex::new(ended),
        });
        let queue = Arc::clone(&output);
        std::thread::Builder::new()
            .name("mxv-build-output".to_owned())
            .spawn(move || {
                queue.write_all(writer);
                drop(done);
            })?;
        Ok(output)
    }

    /// Returns the queue, whose data stays usable after a panic.
    fn queued(&self) -> MutexGuard<'_, Queued> {
        // BASE-50: each holder adds or takes one whole chunk together with
        // its count, or sets `closed`, in one step, so a panic while the
        // lock is held leaves no half-changed queue.
        self.queue.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Adds `bytes` to the queue. While the queue is full it waits for room
    /// until `deadline` passes or `cancel` is set, and then drops `bytes`.
    fn add(&self, bytes: Vec<u8>, deadline: Instant, cancel: &Cancel) {
        let mut queued = self.queued();
        loop {
            if queued.closed {
                return;
            }
            if queued.bytes == 0 || queued.bytes.saturating_add(bytes.len()) <= MOST_QUEUED {
                queued.bytes = queued.bytes.saturating_add(bytes.len());
                queued.chunks.push_back(bytes);
                self.changed.notify_all();
                return;
            }
            if clock::now() >= deadline || cancel.is_cancelled() {
                return;
            }
            // BASE-50: as in `queued`.
            queued = self
                .changed
                .wait_timeout(queued, ROOM_CHECK)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    /// Closes the queue, and waits for the thread to write what it holds,
    /// for at most [`OUTPUT_GRACE`]. A stream that has stopped accepting
    /// writes keeps the thread, which goes on until mxv exits.
    fn finish(&self) {
        self.queued().closed = true;
        self.changed.notify_all();
        // BASE-50: the lock guards only the receiver, which a panic cannot
        // leave half-changed.
        let ended = self.ended.lock().unwrap_or_else(PoisonError::into_inner);
        let _ = ended.recv_timeout(OUTPUT_GRACE);
    }

    /// Writes each chunk of the queue to `writer`, oldest first, until the
    /// queue is closed and empty. A write that fails is ignored, so a
    /// closed standard error does not end the build.
    fn write_all(&self, mut writer: Box<dyn Write + Send>) {
        loop {
            let chunk = {
                let mut queued = self.queued();
                while queued.chunks.is_empty() && !queued.closed {
                    // BASE-50: as in `queued`.
                    queued = self
                        .changed
                        .wait(queued)
                        .unwrap_or_else(PoisonError::into_inner);
                }
                let Some(chunk) = queued.chunks.pop_front() else {
                    return;
                };
                queued.bytes = queued.bytes.saturating_sub(chunk.len());
                self.changed.notify_all();
                chunk
            };
            drop(writer.write_all(&chunk));
            drop(writer.flush());
        }
    }
}

impl Runs {
    /// Runs the `build` command of each process that `starting` selects, or
    /// of every process when it names none, with the selected units'
    /// dependencies first, one after another. Its names select as
    /// [`Runs::up`] selects. It builds a selected process whether or not
    /// it runs, because phase decides which running units it replaces
    /// inside `up`.
    ///
    /// Before the first build it names each secret that no person granted and
    /// reads the others, and it tells `admission` of both. A unit whose required
    /// secret has no grant or cannot be read is neither built nor started, and
    /// neither is a unit that depends on it, nor, when `starting` names units, a
    /// dependency that only such units need. A unit that keeps running is not
    /// read. [`Runs::refresh_secrets`] compares after the builds what was read
    /// with the units' files and approvals, and reads what changed.
    ///
    /// All the builds share one place from `admission`, which ends once,
    /// after the last build. With no `build` declared, `admission` is not
    /// asked. When every build sets `gate = false`, `admission` hears that they
    /// need no place. When one of them needs a place, all of them run under it.
    /// Each build runs in its process's context, with its variables and with
    /// the place's variables beside them. It reads
    /// no input, and a pipe carries its output to `admission`'s stream.
    ///
    /// The builds' deadline starts after the place is granted, or just before
    /// the first build when none needs a place. A build that outlives it, or
    /// that the person interrupts, ends with its process group. Whichever way
    /// the builds end, nothing has stopped or started when this returns. Builds
    /// that pass carry their cancel flag, which [`BuildsPassed::cancel`]
    /// returns, and the secrets to [`Runs::up`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::WrongLock`] when `lock` is not the lock of
    /// `workspace`, the errors of [`Store::update`] and [`Runs::status`],
    /// [`Error::NoFreePort`] when no port can be allocated, and
    /// [`Error::Phase`] for a failure of phase other than a build that
    /// cannot start.
    pub fn build<'lock>(
        &self,
        lock: &'lock WorkspaceLock,
        store: &Store,
        workspace: &mut Workspace,
        manifest: &Manifest,
        starting: &Starting<'_>,
        admission: &mut dyn Admission,
    ) -> Result<BuildEnd<'lock>, Error> {
        lock.check(&workspace.name)?;
        let cancel = &Cancel::new();
        let selected = match manifest.selection(starting.names) {
            Ok(selected) => selected,
            Err(unknown) => return Ok(BuildEnd::UnknownProcess(unknown.into_name())),
        };
        let id = super::saved_workspace_id(store, &workspace.name)?;
        workspace.id = Some(id.clone());
        // The secret grants are checked again under the lock, and the secrets
        // are read, before any build. Both can leave a unit out.
        let Checked { withheld, missing } =
            self.secrets_checked(workspace, &id, manifest, &selected.units);
        let mut ready = Ready {
            startable: startable(manifest, starting.names, &selected.units, &withheld),
            withheld,
            secrets: ReadSecrets::none(self.unlock_wait),
        };
        let units = self.unit_secrets(workspace, &id, manifest, &ready.startable);
        let built = if units.is_empty() && steps(manifest, &ready.startable).is_empty() {
            None
        } else {
            match self.prepared(store, workspace, manifest)?.1 {
                Ok(built) => Some(built),
                Err(unrunnable) => return Ok(BuildEnd::Unrunnable(unrunnable)),
            }
        };
        let left = built.as_ref().map(|built| self.left_alone(built, starting));
        let left = left.unwrap_or_default();
        if !missing.is_empty() {
            let runs = self.running(workspace)?;
            let mut starts = ready.startable.clone();
            starts.retain(|app| !left.contains(app));
            let missing = unapproved(&missing, &starts, &runs);
            admission.before_builds(&BeforeBuilds::NotGranted(&missing), true);
        }
        if !units.is_empty() {
            let reading = Reading {
                workspace,
                id: &id,
                manifest,
                starting,
                order: &selected.units,
            };
            let builds = !steps(manifest, &ready.startable).is_empty();
            self.read_secrets(
                &reading,
                units,
                &left,
                &mut ready.secrets,
                &mut ready.withheld,
                |told| admission.before_builds(told, builds),
            );
            ready.startable = reading.startable(&ready.withheld);
        }
        if ready.refuses_all(&selected, starting) {
            return self.refused(workspace, manifest, &selected.units, ready.withheld);
        }
        let steps = steps(manifest, &ready.startable);
        let (Some(first), Some(built)) = (steps.first(), built) else {
            return Ok(BuildEnd::Passed(ready.passed(lock, cancel, false)));
        };
        let inputs = self.inputs(workspace, &id, manifest);
        let directory = manifest
            .processes
            .get(first.process)
            .and_then(|process| phase_plan::placed(&inputs, first.process, process).ok())
            .map(|(root, cwd)| cwd.map_or_else(|| root.clone(), |cwd| root.join(cwd)))
            .unwrap_or_else(|| inputs.checkout.to_path_buf());
        let place = admission.admit(&Asked {
            cwd: &directory,
            label: workspace.name.as_str(),
            workspace: &workspace.name,
            command: &job_text(&steps),
            needs_place: steps.iter().any(|step| step.gate),
            cancel,
        });
        let variables = place.variables();
        let builds = Builds {
            runs: self,
            id: &id,
            built: &built,
            variables: &variables,
            admission,
            cancel,
            deadline: clock::deadline_in(self.build_wait),
            started: clock::now(),
        };
        for step in &steps {
            let ended = builds.run(step);
            // A build can install another version of a service's program, so
            // the next plan looks each one up again.
            self.looked_up.forget();
            match ended {
                Ok(None) => {}
                Ok(Some(why)) => {
                    place.end(why.exit_code());
                    return Ok(BuildEnd::Stopped {
                        process: step.process.to_owned(),
                        why,
                    });
                }
                Err(error) => {
                    place.end(None);
                    return Err(error);
                }
            }
        }
        place.end(Some(0));
        // A signal handled after the last build's check only sets the flag,
        // so this check keeps a late Ctrl-C from going on to replace units.
        if let (Some(last), Some(why)) = (steps.last(), builds.stopped()) {
            return Ok(BuildEnd::Stopped {
                process: last.process.to_owned(),
                why,
            });
        }
        Ok(BuildEnd::Passed(ready.passed(lock, cancel, true)))
    }

    /// Returns the end of a command whose every named unit is one of
    /// `withheld` or depends on one, with the status of each unit of `order`
    /// that does.
    fn refused(
        &self,
        workspace: &Workspace,
        manifest: &Manifest,
        order: &[AppName],
        withheld: Vec<SecretFailure>,
    ) -> Result<BuildEnd<'static>, Error> {
        let rows = self.phase_rows(workspace, Some(manifest))?;
        let blocked = blocked(manifest, order, &withheld);
        Ok(BuildEnd::Refused {
            statuses: Self::blocked_statuses(workspace, manifest, order, &blocked, &rows),
            withheld,
        })
    }
}

/// What a command found out before its builds.
struct Ready {
    /// The units that it builds and starts, in start order.
    startable: Vec<AppName>,
    /// The units that lack a secret.
    withheld: Vec<SecretFailure>,
    /// The secrets of the others.
    secrets: ReadSecrets,
}

impl Ready {
    /// Reports whether the command names units and a missing secret leaves out
    /// each of them, and it names no service, which would still start.
    fn refuses_all(&self, selected: &Selected, starting: &Starting<'_>) -> bool {
        self.startable.is_empty()
            && !self.withheld.is_empty()
            && !starting.names.is_empty()
            && selected.backends.is_empty()
    }

    /// Returns the proof that the builds passed, `built` when one ran.
    fn passed<'lock>(
        self,
        lock: &'lock WorkspaceLock,
        cancel: &Cancel,
        built: bool,
    ) -> BuildsPassed<'lock> {
        BuildsPassed {
            lock,
            withheld: self.withheld,
            secrets: self.secrets,
            built,
            cancel: cancel.clone(),
        }
    }
}

/// Returns the build of each unit of `units` that declares one, in order.
fn steps<'a>(manifest: &'a Manifest, units: &'a [AppName]) -> Vec<Step<'a>> {
    units
        .iter()
        .filter_map(|name| {
            let process = manifest.processes.get(name)?;
            Some(Step {
                process: name.as_str(),
                command: process.build.as_ref()?,
                gate: process.gate,
            })
        })
        .collect()
}
