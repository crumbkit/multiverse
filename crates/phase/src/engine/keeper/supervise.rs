//! The keeper's supervision of its app: it starts the app, waits for it to
//! end or for a stop request, and restarts it as the policy says, resolving
//! a fresh environment when the policy asks for one. The keeper's own start
//! is in `start`, and the end of the app's group is in `stopping`.
//!
//! Every event that the keeper waits for arrives on one channel: the app's
//! end, from a thread that waits for the child, and a stop request, from a
//! thread that receives the keeper's `TERM` and `INT`. Only the app's group
//! after its leader has ended gives no event, so the keeper polls it.

use std::fs::File;
use std::io::Write;
use std::os::unix::process::CommandExt as _;
use std::process::{Command, ExitStatus, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use crate::clock::{deadline_in, now, wall_now};
use crate::engine::keeper::logfile::Diagnostics;
use crate::engine::keeper::recorder::Recorder;
use crate::engine::keeper::spec::{
    Handshake, KeeperSpec, StartedApp, keeper_group, write_end, write_handshake,
};
use crate::engine::keeper::{KeeperArgs, KeeperEnvironment, KeeperExit, RESOLVE_WAIT};
use crate::engine::restart::{
    AfterExit, after_exit, backoff_delay, needs_environment, streak_after_run,
};
use crate::env::{AppliedEnvironment, EnvironmentSource};
use crate::printable::in_quotes;
use crate::record::process::{Processes, Start, System, child_start_time};
use crate::record::run::{Ended, Exit, HostProcess, Ready};

mod start;
mod stopping;

#[cfg(test)]
pub(crate) use start::keep;
pub(crate) use start::run;
use stopping::Within;

/// What the keeper waits for.
#[derive(Debug)]
enum Event {
    /// The app's process ended, with this status when it could be read.
    Ended(Option<ExitStatus>),
    /// The keeper received `TERM` or `INT`.
    Stop,
    /// The record writer wrote every change and ended.
    Recorded,
}

/// A started app process.
#[derive(Debug)]
struct App {
    /// The process as the run record names it. It leads its own group.
    host: HostProcess,
}

/// One keeper's supervision of its app.
struct Supervisor<'a> {
    /// The keeper's arguments, which name the app and the process.
    args: &'a KeeperArgs,
    /// The resolved values that the engine gave the keeper.
    environment: &'a KeeperEnvironment,
    /// The source of a fresh environment.
    source: &'a dyn EnvironmentSource,
    /// The specification.
    spec: &'a KeeperSpec,
    /// The app's log, which each start of the app receives a copy of.
    log: File,
    /// The sender of events, which each app's waiter thread receives.
    sender: Sender<Event>,
    /// The events.
    events: Receiver<Event>,
    /// The writer of the run record.
    recorder: &'a Recorder,
    /// The keeper's diagnostic log.
    diagnostics: &'a Diagnostics,
}

/// What the supervisor tracks across restarts.
struct Runs {
    /// The restarts so far, counting earlier keepers', which count toward
    /// the policy's most restarts and which the run record shows.
    restarts: u32,
    /// The restarts in a row since the app last ran healthily, which set
    /// the backoff.
    streak: u32,
    /// When a value of the environment that the app receives expires.
    expires_at: Option<SystemTime>,
    /// The freshly resolved environment, once the keeper has resolved one.
    fresh: Option<Box<dyn AppliedEnvironment>>,
}

impl Supervisor<'_> {
    /// Starts the app, writes the handshake to `output` after the first
    /// start and the end line once that start ends, and supervises the app
    /// until the keeper exits.
    fn supervise<W: Write>(&mut self, output: W) -> KeeperExit {
        let mut output = Some(output);
        // The output after the handshake, until the end line is written.
        let mut end_output: Option<W> = None;
        let mut runs = Runs {
            restarts: self.spec.restarts,
            streak: 0,
            expires_at: self.spec.expires_at(),
            fresh: None,
        };
        let mut previous: Option<HostProcess> = None;
        // Whether the app running now is a restart rather than the first
        // start.
        let mut restarted = false;
        loop {
            if output.is_none() && self.stop_waiting() {
                self.diagnostics
                    .note("a stop request came before the restart");
                return KeeperExit::Stopped;
            }
            let log_start = self.log.metadata().map_or(0, |log| log.len());
            let app = match self.start(runs.fresh.as_deref()) {
                Ok(app) => app,
                Err(reason) => {
                    self.diagnostics.note(&reason);
                    if let Some(output) = output.take() {
                        write_handshake(output, &Handshake::Unstartable(reason));
                        return KeeperExit::Unstartable;
                    }
                    // A restart that cannot start is a failed run.
                    if let Some(exit) = self.resume(&mut runs, true, Duration::ZERO) {
                        return exit;
                    }
                    continue;
                }
            };
            self.diagnostics
                .note(&format!("the app started as process {}", app.host.pid));
            if let Some(mut output) = output.take() {
                // The engine can name the app from this line even when it
                // stops waiting for the handshake that follows.
                write_handshake(&mut output, &Handshake::Spawned(app.host.clone()));
                self.recorder.started(app.host.clone());
                let started = StartedApp {
                    keeper_group: keeper_group(),
                    app: app.host.clone(),
                };
                write_handshake(&mut output, &Handshake::Started(started));
                end_output = Some(output);
            } else if let Some(previous) = previous.take() {
                self.recorder
                    .restarted(app.host.clone(), previous, runs.restarts, log_start);
                restarted = true;
            }
            previous = Some(app.host.clone());
            let began = now();
            // A restarted app without a readiness probe is ready once it
            // outlasts its start grace, as `up` counts the first start.
            let grace = self.spec.ready_grace().filter(|_| restarted);
            let graced = match grace {
                // A grace too long for an `Instant` waits a century, so a
                // malformed specification cannot make the keeper panic.
                Some(grace) => self.ended_within(deadline_in(grace)),
                None => Within::Running,
            };
            let ended = match graced {
                Within::Stop => None,
                Within::Ended(status) => Some(status),
                Within::Running => {
                    if grace.is_some() {
                        self.recorder
                            .ready(app.host.clone(), Ready::now(runs.restarts));
                    }
                    self.app_ended()
                }
            };
            let Some(status) = ended else {
                return self.stop(&app, end_output.take());
            };
            self.diagnostics.note(&match status {
                Some(status) => format!("the app ended with {status}"),
                None => "the app ended with an unreadable status".to_owned(),
            });
            let ended = Ended::by_itself(status.and_then(Exit::of));
            if let Some(output) = end_output.take() {
                write_end(output, ended);
            }
            self.recorder.ending(app.host.clone(), ended);
            if !self.end_group(&app, false).gone {
                self.diagnostics
                    .note("the app's group was still there after KILL");
                return KeeperExit::Unstoppable;
            }
            self.recorder.stopped(app.host.clone(), ended);
            // The restart policy's failure is any end but status 0, which
            // includes a signal and a status that could not be read.
            let failed = ended.exit != Some(Exit::Code(0));
            if let Some(exit) =
                self.resume(&mut runs, failed, now().saturating_duration_since(began))
            {
                return exit;
            }
        }
    }

    /// Decides what follows a run of the app that lasted `ran` and
    /// `failed` or not: it waits each backoff, resolves a fresh
    /// environment when the policy asks for one, and tries again after a
    /// backoff when resolving fails, until the policy's most restarts. It
    /// returns how the keeper exits, or `None` when it restarts the app,
    /// and then holds any fresh environment in `runs`.
    fn resume(&self, runs: &mut Runs, failed: bool, ran: Duration) -> Option<KeeperExit> {
        let mut failed = failed;
        let mut unresolved = false;
        let mut ran = Some(ran);
        loop {
            let (backoff, resolve) = match after_exit(&self.spec.restart, failed, runs.restarts) {
                AfterExit::Leave(_) if unresolved => {
                    return Some(KeeperExit::EnvironmentUnresolved);
                }
                AfterExit::Leave(ended) => return Some(ended.into()),
                AfterExit::Restart { backoff, resolve } => (backoff, resolve),
            };
            if let Some(ran) = ran.take() {
                runs.streak = streak_after_run(runs.streak, ran, backoff);
            }
            let delay = backoff_delay(backoff, runs.streak);
            runs.restarts = runs.restarts.saturating_add(1);
            runs.streak = runs.streak.saturating_add(1);
            self.diagnostics.note(&format!(
                "restart {} follows in {} ms",
                runs.restarts,
                delay.as_millis()
            ));
            if self.stop_requested_within(now() + delay) {
                self.diagnostics
                    .note("a stop request came during the backoff");
                return Some(KeeperExit::Stopped);
            }
            if !needs_environment(resolve, wall_now(), runs.expires_at) {
                return None;
            }
            self.diagnostics
                .note("the keeper resolves a fresh environment");
            let resolved = self
                .source
                .resolve(self.args.app(), self.args.process(), now() + RESOLVE_WAIT)
                .and_then(|fresh| {
                    crate::env::require(&self.spec.required, fresh.as_ref()).map(|()| fresh)
                });
            // Resolving can take long, and a stop request meanwhile waits
            // on the channel until the keeper looks.
            if self.stop_waiting() {
                self.diagnostics
                    .note("a stop request came while the keeper resolved the environment");
                return Some(KeeperExit::Stopped);
            }
            match resolved {
                Ok(fresh) => {
                    self.diagnostics
                        .note("the keeper resolved a fresh environment for the restart");
                    runs.expires_at = fresh.expires_at();
                    runs.fresh = Some(fresh);
                    return None;
                }
                Err(error) => {
                    self.diagnostics.note(&format!(
                        "the keeper could not resolve the environment: {error}"
                    ));
                    failed = true;
                    unresolved = true;
                }
            }
        }
    }

    /// Starts the app in a group of its own, with the log as its standard
    /// output and standard error, and a thread that waits for it to end.
    /// The app receives only the inherited variables and either `fresh` or
    /// the environment resolved first, which the keeper holds as its own.
    fn start(&self, fresh: Option<&dyn AppliedEnvironment>) -> Result<App, String> {
        let (program, arguments) = self
            .spec
            .run
            .split_first()
            .ok_or_else(|| "the specification's command is empty".to_owned())?;
        let unopened = |error: std::io::Error| format!("the log cannot be shared: {error}");
        let stdout = self.log.try_clone().map_err(unopened)?;
        let stderr = self.log.try_clone().map_err(unopened)?;
        #[expect(
            clippy::disallowed_methods,
            reason = "no limit: the app runs until it exits or its keeper stops it, and crates/phase/src/engine/keeper/supervise.rs starts the keeper's app process (PROC-1)"
        )]
        let mut command = Command::new(program);
        command
            .args(arguments)
            .current_dir(&self.spec.cwd)
            .stdin(Stdio::null())
            .stdout(stdout)
            .stderr(stderr)
            .process_group(0)
            .env_clear()
            .envs(&self.spec.inherited);
        match fresh {
            Some(fresh) => fresh.apply(&mut command),
            None => self
                .environment
                .apply_named(&self.spec.resolved, &mut command),
        }
        #[expect(
            clippy::disallowed_methods,
            reason = "no limit: the app runs until it exits or its keeper stops it, and crates/phase/src/engine/keeper/supervise.rs starts the keeper's app process (PROC-1)"
        )]
        let spawned = command.spawn();
        let mut child = spawned.map_err(|error| {
            format!(
                "{program} cannot start: {error}",
                program = in_quotes(&program)
            )
        })?;
        let pid = child.id();
        // The child is not reaped yet, so its start time is readable even
        // when it has already exited.
        let started = match child_start_time(pid) {
            Ok(Start::At(started)) => Ok(started),
            Ok(_) => Err(format!("the start time of the process {pid} is unreadable")),
            Err(error) => Err(error.to_string()),
        };
        let boot_id = System.boot_id().map_err(|error| error.to_string());
        let (started_at_us, boot_id) = match (started, boot_id) {
            (Ok(started), Ok(boot_id)) => (started, boot_id),
            (Err(reason), _) | (_, Err(reason)) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(reason);
            }
        };
        let sender = self.sender.clone();
        thread::spawn(move || {
            let status = child.wait().ok();
            let _ = sender.send(Event::Ended(status));
        });
        Ok(App {
            host: HostProcess {
                pid,
                started_at_us,
                group: pid,
                boot_id,
            },
        })
    }

    /// Reports whether a stop request is waiting, while no app runs,
    /// without waiting for one.
    fn stop_waiting(&self) -> bool {
        loop {
            match self.events.try_recv() {
                Ok(Event::Stop) | Err(mpsc::TryRecvError::Disconnected) => return true,
                Ok(Event::Ended(_) | Event::Recorded) => {}
                Err(mpsc::TryRecvError::Empty) => return false,
            }
        }
    }

    /// Waits until `deadline` for a stop request, while no app runs, and
    /// reports whether one arrived.
    fn stop_requested_within(&self, deadline: Instant) -> bool {
        loop {
            match self
                .events
                .recv_timeout(deadline.saturating_duration_since(now()))
            {
                Ok(Event::Stop) => return true,
                Ok(Event::Ended(_) | Event::Recorded) => {}
                Err(RecvTimeoutError::Timeout) => return false,
                Err(RecvTimeoutError::Disconnected) => return true,
            }
        }
    }
}
