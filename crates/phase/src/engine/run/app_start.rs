//! The start of one app in progress, which `up` goes on with in turns.

use std::time::Duration;

use crate::engine::run::Op;
use crate::engine::run::oneshot::Rerun;
use crate::engine::run::order::Chosen;
use crate::engine::run::starting::{AppStep, Fresh, Starting};
use crate::error::PhaseError;
use crate::report::{AppOutcome, Note};

/// The start of one app in progress.
pub(super) struct AppStart<'p>(Box<Starting<'p>>);

impl<'p> AppStart<'p> {
    /// Returns the start of `choice`, which has begun nothing.
    pub(super) fn new(choice: &Chosen<'p>) -> Self {
        Self(Box::new(Starting::new(choice, Fresh::new(), Rerun::Up)))
    }

    /// Returns how many processes the start has not reached.
    pub(super) const fn unreached(&self) -> usize {
        self.0.unreached()
    }

    /// Leaves `time`, in which `up` could not look at the app, out of the
    /// ready timeout of what the start waits for.
    pub(super) fn put_off(&mut self, time: Duration) {
        self.0.put_off(time);
    }

    /// Ends the start before the app is ready, because the caller cancelled
    /// the operation, and returns the notes so far.
    pub(super) fn into_notes(self) -> Vec<Note> {
        self.0.into_notes()
    }

    /// Ends the start because another app failed, and returns the app's
    /// outcome and notes. What it started keeps running.
    pub(super) fn left_waiting(self) -> (AppOutcome, Vec<Note>) {
        self.0.left_waiting()
    }
}

impl<'e> Op<'e, '_> {
    /// Goes on with `start` until something has to be waited for, and
    /// returns how the app's start ended, or `None` while it goes on.
    ///
    /// # Errors
    ///
    /// Returns the failures that end the whole operation, as [`Op::advance`]
    /// does.
    pub(super) fn advance_app<'p>(
        &mut self,
        start: &mut AppStart<'p>,
    ) -> Result<Option<AppStep>, PhaseError>
    where
        'e: 'p,
    {
        self.advance(&mut start.0)
    }

    /// Takes what `start` waits for out of what this operation started when
    /// it replaced something that ran, so an error that ends the operation
    /// leaves it running.
    pub(super) fn leave_replacement(&mut self, start: &AppStart<'_>) {
        if let Some(target) = start.0.replacement() {
            self.forget_begun(target);
        }
    }
}
