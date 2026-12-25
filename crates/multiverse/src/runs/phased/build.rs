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
//! - `up` asks for a place even when every build has nothing to do, so an
//!   `up` of a running workspace can wait on a busy machine. A step that asks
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

use std::collections::BTreeSet;

use phase::{Cancel, WorkspaceId};

use crate::clock;
use crate::error::Error;
use crate::manifest::Manifest;
use crate::phase_plan::secrets::SecretFailure;
use crate::phase_plan::{self, Built};
use crate::record::Workspace;
use crate::runs::{Runs, WorkspaceLock};
use crate::service::Backend;
use crate::store::Store;

mod admission;
mod commands;
mod output;
mod secrets;
#[cfg(test)]
mod tests;

pub use admission::{Admission, Asked, BuildEnd, BuildStop, Place};
use commands::{Builds, Step, job_text};
pub use secrets::SecretAsk;
pub(super) use secrets::{ReadSecrets, blocked};

/// The proof that every build of one command passed, while it holds the
/// workspace's lock. Only [`Runs::build`] makes one, and [`Runs::up`] takes
/// it by value.
#[derive(Debug)]
#[must_use = "only a BuildsPassed lets `up` start the workspace's units"]
pub struct BuildsPassed<'lock> {
    /// The workspace's lock, which the proof borrows so that the proof
    /// cannot outlive it and so that `up` can check its name.
    pub(super) lock: &'lock WorkspaceLock,
    /// The units that the check under the lock left out, because a
    /// required secret of each has no grant. Neither they nor the units
    /// that depend on them were built, and `up` starts none of them.
    pub(super) withheld: Vec<SecretFailure>,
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
    /// Gives `workspace` a stable id and a host port for each named port,
    /// saves them in `store`, and returns the id and the plan of
    /// `manifest`, or of its services alone when `alone` is set, which
    /// fails when phase cannot run it.
    pub(super) fn prepared(
        &self,
        store: &Store,
        workspace: &mut Workspace,
        manifest: &Manifest,
        alone: bool,
    ) -> Result<(WorkspaceId, Result<Built, phase_plan::Unrunnable>), Error> {
        let id = super::saved_workspace_id(store, &workspace.name)?;
        workspace.id = Some(id.clone());
        let held = self
            .phase_rows(workspace, None)?
            .values()
            .any(|row| row.state.may_run());
        self.assign_ports(store, workspace, manifest, &BTreeSet::new(), held)?;
        // The secret exists before the plan reads it, so the provisioning
        // and every process derive their passwords from one secret.
        if manifest.backends().iter().any(Backend::has_secret)
            && let Some(data) = self.service_data(&id)
        {
            data.ensure_secret()?;
        }
        // Redis needs its working directory before it starts.
        if manifest.backends().contains(&Backend::Redis)
            && let Some(data) = self.service_data(&id)
        {
            data.ensure_redis()?;
        }
        let inputs = self.inputs(workspace, &id, manifest);
        let built = if alone {
            phase_plan::build_services(&inputs)
        } else {
            phase_plan::build(&inputs)
        };
        Ok((id, built))
    }

    /// Runs the `build` command of each process that `names` selects, or
    /// of every process when `names` is empty, with the selected units'
    /// dependencies first, one after another. `names` selects as
    /// [`Runs::up`] selects. It builds a selected process whether or not
    /// it runs, because phase decides which running units it replaces
    /// inside `up`.
    ///
    /// All the builds share one place from `admission`, which ends once,
    /// after the last build. With no `build` declared, `admission` is not
    /// asked. Each build runs in its process's context, with its sandbox
    /// and variables, and with the place's variables beside them. It reads
    /// no input, and a pipe carries its output to `admission`'s stream.
    ///
    /// The builds' deadline starts after the place is granted. A build that
    /// outlives it, or that the person interrupts, ends with its process
    /// group. Whichever way the builds end, nothing has stopped or started
    /// when this returns. Builds that pass carry their cancel flag to
    /// [`Runs::up`], which [`BuildsPassed::cancel`] returns.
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
        names: &[String],
        admission: &mut dyn Admission,
    ) -> Result<BuildEnd<'lock>, Error> {
        lock.check(&workspace.name)?;
        let cancel = &Cancel::new();
        let order = match manifest.selection(names) {
            Ok(selected) => selected.units,
            Err(unknown) => return Ok(BuildEnd::UnknownProcess(unknown.into_name())),
        };
        // The check comes before every build, stop and start, so a unit
        // whose permissions grew beyond its grant runs nothing.
        let id = super::saved_workspace_id(store, &workspace.name)?;
        workspace.id = Some(id.clone());
        match self.ask_of(workspace, &id, manifest, &order)? {
            Ok(None) => {}
            Ok(Some(ask)) => return Ok(BuildEnd::NotGranted(ask)),
            Err(unrunnable) => return Ok(BuildEnd::Unrunnable(unrunnable)),
        }
        // The secret grants are checked again under the lock, so a unit
        // whose required secret no person granted is neither built nor
        // started, and neither is a unit that depends on it.
        let withheld = self.secrets_withheld(workspace, &id, manifest, &order);
        let blocked = blocked(manifest, &order, &withheld);
        let steps: Vec<Step<'_>> = order
            .iter()
            .filter(|name| {
                !blocked.contains_key(*name)
                    && !withheld.iter().any(|failure| failure.unit == name.as_str())
            })
            .filter_map(|name| {
                let command = manifest.processes.get(name)?.build.as_ref()?;
                Some(Step {
                    process: name.as_str(),
                    command,
                })
            })
            .collect();
        let Some(first) = steps.first() else {
            return Ok(BuildEnd::Passed(BuildsPassed {
                lock,
                withheld,
                cancel: cancel.clone(),
            }));
        };
        let (id, built) = self.prepared(store, workspace, manifest, false)?;
        let built = match built {
            Ok(built) => built,
            Err(unrunnable) => return Ok(BuildEnd::Unrunnable(unrunnable)),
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
            match builds.run(step) {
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
        Ok(BuildEnd::Passed(BuildsPassed {
            lock,
            withheld,
            cancel: cancel.clone(),
        }))
    }
}
