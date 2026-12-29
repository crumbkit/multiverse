//! `build`: runs the `build` command of each selected process before `up`
//! or `restart` starts anything, under one place from the machine's job
//! limiter.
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
//! - A build gets only its process's sandbox grants, so a sandboxed process
//!   needs `write = ["target"]`, and its build cannot download crates. A
//!   grant table of the build's own would replace this.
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
//!   most [`MOST_QUEUED`](output::MOST_QUEUED) bytes and a thread of its own, so a stream that
//!   stops accepting writes, such as a pipe whose reader has paused, does
//!   not hold the build past its deadline or a cancel. While the queue is
//!   full, phase's reader of the build's output waits for room until the
//!   deadline passes or the build is cancelled, and then drops what the
//!   build writes, so a build that writes while the stream is stuck waits
//!   until its deadline. Once phase returns, mxv waits at most
//!   [`OUTPUT_GRACE`](output::OUTPUT_GRACE) for the queue to reach the stream, and leaves the
//!   rest to the thread, which writes it if the stream accepts writes
//!   again before mxv exits. Writing each build's output to a log file of
//!   its own would replace this.
//! - A sandboxed build that itself exits with the launcher's status 78 is
//!   reported as unable to start. A status that only the launcher can give
//!   would replace this.

use phase::{AppName, Cancel};

use crate::clock;
use crate::error::Error;
use crate::manifest::{Manifest, Selected};
use crate::phase_plan;
use crate::phase_plan::secrets::SecretFailure;
use crate::record::Workspace;
use crate::runs::{Runs, WorkspaceLock};
use crate::store::Store;

use super::selection::{blocked, startable};

mod admission;
mod commands;
mod output;
mod read;
mod refresh;
mod secrets;
#[cfg(test)]
mod tests;

pub use admission::{
    Admission, Asked, BeforeBuilds, BuildEnd, BuildStop, Place, Starting, Unapproved,
};
use commands::{Builds, Step, job_text};
pub(super) use read::{ReadSecrets, Reading};
pub(super) use secrets::unreadable;
use secrets::{Checked, unapproved};
pub use secrets::{SecretAsk, SecretAsks};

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
    /// Each build runs in its process's context, with its sandbox
    /// and variables, and with the place's variables beside them. It reads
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
        // The check comes before every build, stop and start, so a unit
        // whose permissions grew beyond its grant runs nothing.
        let id = super::saved_workspace_id(store, &workspace.name)?;
        workspace.id = Some(id.clone());
        match self.ask_of(workspace, &id, manifest, &selected.units)? {
            Ok((permissions, _)) if permissions.is_empty() => {}
            Ok((permissions, _)) => {
                let secrets = self.secret_granting(&id, workspace, manifest, starting.names);
                return Ok(BuildEnd::NotGranted {
                    permissions,
                    secrets: secrets.map(|found| found.asks).unwrap_or_default(),
                });
            }
            Err(unrunnable) => return Ok(BuildEnd::Unrunnable(unrunnable)),
        }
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
