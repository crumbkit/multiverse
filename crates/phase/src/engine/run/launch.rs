//! Launches the keeper of a host process, and ends the app of a keeper that
//! failed its handshake.

use std::path::PathBuf;

use crate::clock::{deadline_in, now};
use crate::engine::host::follow::length;
use crate::engine::keeper::{AppEnd, Failed, KeeperArgs, KeeperSpec, Launch};
use crate::engine::probe::LogLines;
use crate::engine::run::Op;
use crate::engine::run::start_process::Step;
use crate::engine::run::stop::{self, Stopped, Target};
use crate::env::AppliedEnvironment;
use crate::error::PhaseError;
use crate::plan::{AppPlan, ProcessKind, ProcessPlan};
use crate::record::run::{HostProcess, ObjectKey, Started};
use crate::report::Note;
use crate::source::Source;

/// Why phase cannot start a process when the host program gave no keeper.
pub(super) const NO_KEEPER: &str = "the program that links phase gave no keeper program";

/// What [`Op::launch`] returns: the keeper, the started process, the reader
/// of how it ended and the follower of its log.
pub(super) type Launched = (HostProcess, HostProcess, AppEnd, Box<dyn LogLines + Send>);

/// What became of the app of a keeper that failed to start its process.
enum Abandoned {
    /// The keeper reported no app.
    None,
    /// phase stopped the app.
    Stopped,
    /// phase could not stop the app, and the record keeps it.
    Left,
}

impl Op<'_, '_> {
    /// Starts the keeper of `process` of `app` with `environment`, after
    /// opening a follower of its log, and returns the keeper, the started
    /// process, the reader of how it ended and the follower, or the step
    /// that ends the start.
    ///
    /// The run record names the keeper as running before the keeper starts
    /// the app, so no app exists that the record does not lead back to. A
    /// keeper that reported its app and then missed the handshake deadline
    /// leaves that app, which this stops by its identity.
    ///
    /// # Errors
    ///
    /// Returns the errors of writing the record.
    pub(super) fn launch(
        &mut self,
        app: &AppPlan,
        process: &ProcessPlan,
        environment: &dyn AppliedEnvironment,
        notes: &mut Vec<Note>,
    ) -> Result<Result<Launched, Step>, PhaseError> {
        let engine = self.engine;
        let unstartable = |reason: String| {
            Step::Errored(PhaseError::KeeperUnstartable {
                app: app.name.clone(),
                process: process.name.clone(),
                reason,
            })
        };
        let Some(command) = engine.settings.keeper else {
            return Ok(Err(unstartable(NO_KEEPER.to_owned())));
        };
        let log = engine.log_path(&self.workspace, &app.name, &process.name);
        let spec = KeeperSpec::new(
            process.run.clone(),
            process_dir(app, process),
            log.clone(),
            process.restart.clone(),
            process.stop,
            engine.settings.kill_wait,
        )
        .ready_after(
            (process.ready.is_none() && process.kind == ProcessKind::LongRunning)
                .then_some(engine.settings.start_grace),
        )
        .expiring(environment.expires_at())
        .requiring(process.required_env().cloned().collect())
        .inheriting(engine.settings.inherited.clone())
        .map_err(|error| unstartable(error.to_string()));
        let spec = match spec {
            Ok(spec) => spec,
            Err(step) => return Ok(Err(step)),
        };
        let spec = match self.sandbox(app, process, command) {
            Ok(Some(sandbox)) => spec.sandboxed(sandbox),
            Ok(None) => spec,
            Err(error) => return Ok(Err(unstartable(error.to_string()))),
        };
        let lines = match engine.host.follow_log(&log, length(&log)) {
            Ok(lines) => lines,
            Err(error) => return Ok(Err(Step::Errored(error))),
        };
        let args = KeeperArgs::new(
            self.workspace.clone(),
            app.name.clone(),
            process.name.clone(),
            engine.settings.state_dir.to_path_buf(),
        );
        let key = ObjectKey::Keeper(app.name.clone(), process.name.clone());
        let mut recorded = None;
        let journal = &mut self.journal;
        let launched = engine.host.launch(
            &Launch {
                command,
                args: &args,
                spec: &spec,
                environment,
                deadline: self.deadlines.ready,
            },
            &mut |keeper| {
                journal.started(&key, Started::Host(keeper.clone()))?;
                recorded = Some(keeper.clone());
                Ok(())
            },
        );
        match launched {
            Ok(kept) => {
                let (keeper, app, end) = kept.detach();
                Ok(Ok((keeper, app, end, lines)))
            }
            Err(Failed::Recording(error)) => Err(*error),
            Err(Failed::Keeper { error, abandoned }) => {
                let stopped = self.end_abandoned(app, process, recorded, abandoned, notes)?;
                Ok(Err(match (stopped, *error) {
                    (Abandoned::Left, _) => Step::Uncertain,
                    (
                        Abandoned::Stopped,
                        PhaseError::KeeperUnstartable {
                            app,
                            process,
                            reason,
                        },
                    ) => Step::Errored(PhaseError::KeeperUnstartable {
                        app,
                        process,
                        reason: format!(
                            "{reason}; phase stopped the app that the keeper had started"
                        ),
                    }),
                    (_, _) if now() >= self.deadlines.ready => Step::Uncertain,
                    (_, error) => Step::Errored(error),
                }))
            }
        }
    }

    /// Records the keeper that failed to start `process` of `app` as
    /// stopped, and stops the `abandoned` app that it reported before it
    /// was ended, by its identity.
    ///
    /// # Errors
    ///
    /// Returns the errors of writing the record and of reading the process
    /// table.
    fn end_abandoned(
        &mut self,
        app: &AppPlan,
        process: &ProcessPlan,
        keeper: Option<HostProcess>,
        abandoned: Option<HostProcess>,
        notes: &mut Vec<Note>,
    ) -> Result<Abandoned, PhaseError> {
        let Some(abandoned) = abandoned else {
            // No app exists that the keeper reported, and the keeper is
            // gone, so only its own entry needs the end.
            if keeper.is_some() {
                self.journal
                    .stopped(&ObjectKey::Keeper(app.name.clone(), process.name.clone()))?;
            }
            return Ok(Abandoned::None);
        };
        // The record names the app before the stop begins, so that `down`
        // and a sweep still find it when the stop does not finish.
        self.journal.started(
            &ObjectKey::Process(app.name.clone(), process.name.clone()),
            Started::Host(abandoned.clone()),
        )?;
        let target = Target {
            app: app.name.clone(),
            process: process.name.clone(),
            keeper,
            host: Some(abandoned),
            stop: process.stop,
            listen: None,
        };
        let deadline = deadline_in(
            process
                .stop
                .grace
                .saturating_add(self.engine.settings.kill_wait),
        );
        Ok(
            match stop::stop_target(self.engine, &mut self.journal, &target, deadline, notes)? {
                Stopped::Stopped => Abandoned::Stopped,
                Stopped::Left => Abandoned::Left,
            },
        )
    }
}

/// Returns the directory that `process` of `app` starts in: the app's
/// checkout, or the process's directory within it.
pub(crate) fn process_dir(app: &AppPlan, process: &ProcessPlan) -> PathBuf {
    let base = match &app.source {
        Source::Checkout { dir, .. } => dir.clone(),
        Source::Release { .. } | Source::Image { .. } => PathBuf::from("/"),
    };
    process
        .cwd
        .as_ref()
        .map_or(base.clone(), |cwd| base.join(cwd))
}
