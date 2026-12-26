//! What [`spawn`](super::spawn) returns: [`Kept`], the engine's hold on a
//! keeper that started its app, or [`Failed`]. [`AppEnd`] reads the keeper's
//! end line, which says how the first start of the app ended.

use std::io::{self, BufReader, Take};
use std::process::{ChildStdout, ExitStatus};
use std::sync::mpsc;
use std::thread;
use std::time::Instant;

use crate::cancel::Cancel;
use crate::clock::{POLL_INTERVAL, now};
use crate::engine::keeper::spec::{EndLine, HANDSHAKE_PREFIX};
use crate::error::PhaseError;
use crate::record::run::{Exit, HostProcess};

/// A keeper that started its app.
#[derive(Debug)]
pub(crate) struct Kept {
    /// The keeper, which leads its own group.
    pub(crate) keeper: HostProcess,
    /// The app, which leads its own group.
    pub(crate) app: HostProcess,
    /// The keeper's child handle, which the engine may drop to leave the
    /// keeper running, or poll to learn its exit. A keeper that a test's
    /// runner made up has none.
    #[expect(
        clippy::disallowed_types,
        reason = "no limit: the keeper runs for as long as it supervises its app, and crates/phase/src/engine/keeper/spawn/kept.rs holds the keeper that spawn.rs started (PROC-1)"
    )]
    pub(super) child: Option<std::process::Child>,
    /// The reader of the keeper's end line.
    pub(crate) end: AppEnd,
}

/// The keeper's standard output after its handshake line, as the engine
/// reads it: at most
/// [`MOST_HANDSHAKE_BYTES`](crate::engine::keeper::MOST_HANDSHAKE_BYTES) bytes in all.
pub(super) type KeeperOutput = BufReader<Take<ChildStdout>>;

/// The engine's reader of how the first start of a keeper's app ended,
/// which the keeper writes as its end line. Dropping it closes the
/// engine's end of the keeper's standard output, and the keeper's later
/// write fails and is ignored.
#[derive(Debug, Default)]
pub(crate) struct AppEnd(pub(super) EndSource);

/// Where an [`AppEnd`] reads the end from.
#[derive(Debug, Default)]
pub(super) enum EndSource {
    /// No keeper reports it, as for a keeper that a test's runner made up.
    #[default]
    Unreported,
    /// The keeper's standard output.
    Keeper(KeeperOutput),
    /// A test's runner gives this end.
    #[cfg(test)]
    Known(Exit),
}

impl AppEnd {
    /// Returns the end that a test's runner gives.
    #[cfg(test)]
    pub(crate) const fn known(exit: Exit) -> Self {
        Self(EndSource::Known(exit))
    }

    /// Waits until `deadline` for the keeper's end line, and returns how
    /// the app exited, or `None` when the line does not come by then,
    /// `cancel` is cancelled first, the keeper's output ends first, or the
    /// keeper could not read the exit.
    ///
    /// A thread reads the line, because a pipe gives no read with a
    /// deadline. When the wait ends first, the thread is left behind, and
    /// it ends once the keeper writes its end line or exits, so the
    /// keeper's life bounds it.
    pub(crate) fn wait(self, deadline: Instant, cancel: &Cancel) -> Option<Exit> {
        let mut output = match self.0 {
            EndSource::Unreported => return None,
            #[cfg(test)]
            EndSource::Known(exit) => return Some(exit),
            EndSource::Keeper(output) => output,
        };
        let (sender, receiver) = mpsc::channel();
        thread::spawn(move || {
            let _ = sender.send(read_end(&mut output));
        });
        // A cancel gives no event, so the wait looks at it between slices
        // of the poll interval (BASE-11).
        loop {
            if cancel.is_cancelled() {
                return None;
            }
            let left = deadline.saturating_duration_since(now());
            if left.is_zero() {
                return None;
            }
            match receiver.recv_timeout(left.min(POLL_INTERVAL)) {
                Ok(exit) => return exit,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => return None,
            }
        }
    }
}

/// Reads lines from the keeper's `output` until its end line, and returns
/// the exit it holds, or `None` when the output ends, cannot be read, or
/// the end line holds no exit.
fn read_end(output: &mut impl io::BufRead) -> Option<Exit> {
    let mut line = String::new();
    loop {
        line.clear();
        if output.read_line(&mut line).ok()? == 0 {
            return None;
        }
        if let Some(json) = line.trim_end().strip_prefix(HANDSHAKE_PREFIX)
            && let Ok(end) = serde_json::from_str::<EndLine>(json)
        {
            return end.ended.exit;
        }
    }
}

impl Kept {
    /// Returns a started keeper and app that no child handle backs, as a
    /// test's runner reports them.
    #[cfg(test)]
    pub(crate) const fn detached(keeper: HostProcess, app: HostProcess) -> Self {
        Self {
            keeper,
            app,
            child: None,
            end: AppEnd(EndSource::Unreported),
        }
    }

    /// Returns this keeper with `end` as the reader of its app's end.
    #[cfg(test)]
    #[must_use]
    pub(crate) fn ending(self, end: AppEnd) -> Self {
        Self { end, ..self }
    }

    /// Returns the keeper, the app and the reader of the app's end, and
    /// drops the child handle, which leaves the keeper running without
    /// phase as its waiting parent.
    pub(crate) fn detach(self) -> (HostProcess, HostProcess, AppEnd) {
        let Self {
            keeper,
            app,
            child,
            end,
        } = self;
        drop(child);
        (keeper, app, end)
    }

    /// Returns the keeper's exit status once it has exited, reaping it, or
    /// `None` while it runs or when no child handle backs it.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "the engine drops the handle to leave the keeper running, and only tests poll the keeper's exit"
        )
    )]
    pub(crate) fn exited(&mut self) -> Option<ExitStatus> {
        self.child.as_mut()?.try_wait().ok().flatten()
    }
}

/// Why [`spawn`](super::spawn) returned no keeper.
#[derive(Debug)]
pub(crate) enum Failed {
    /// The engine's record of the keeper failed, so the keeper was killed
    /// before it started an app.
    Recording(Box<PhaseError>),
    /// The keeper did not start the app.
    Keeper {
        /// Why.
        error: Box<PhaseError>,
        /// The app that the keeper reported as spawned before the keeper
        /// was ended, or `None` when it reported none. That app may still
        /// run, and the engine stops it by its identity.
        abandoned: Option<HostProcess>,
    },
}

impl From<PhaseError> for Failed {
    fn from(error: PhaseError) -> Self {
        Self::Keeper {
            error: Box::new(error),
            abandoned: None,
        }
    }
}

impl Failed {
    /// Returns the error that the failure reports.
    #[cfg(test)]
    pub(crate) fn into_error(self) -> PhaseError {
        match self {
            Self::Recording(error) | Self::Keeper { error, .. } => *error,
        }
    }
}
