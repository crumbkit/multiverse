//! The start of one app in progress, through the host runner or the
//! container runner, which `up` goes on with in turns.

use std::time::Duration;

use crate::engine::run::oneshot::Rerun;
use crate::engine::run::order::Chosen;
use crate::engine::run::start_containers::StartingContainers;
use crate::engine::run::starting::{AppStep, Fresh, Starting};
use crate::engine::run::{Begun, Op};
use crate::error::PhaseError;
use crate::plan::RunnerKind;
use crate::report::{AppOutcome, Note};

/// The start of one app in progress.
pub(super) enum AppStart<'p> {
    /// The processes of a host app.
    Host(Box<Starting<'p>>),
    /// The containers of a container app.
    Containers(Box<StartingContainers<'p>>),
}

impl<'p> AppStart<'p> {
    /// Returns the start of `choice`, which has begun nothing.
    pub(super) fn new(choice: &Chosen<'p>) -> Self {
        match choice.app.runner {
            RunnerKind::Host => {
                Self::Host(Box::new(Starting::new(choice, Fresh::new(), Rerun::Up)))
            }
            RunnerKind::Container => Self::Containers(Box::new(StartingContainers::new(choice))),
        }
    }

    /// Returns how many processes the start has not reached.
    pub(super) const fn unreached(&self) -> usize {
        match self {
            Self::Host(starting) => starting.unreached(),
            Self::Containers(starting) => starting.unreached(),
        }
    }

    /// Leaves `time`, in which `up` could not look at the app, out of the
    /// ready timeout of what the start waits for.
    pub(super) fn put_off(&mut self, time: Duration) {
        match self {
            Self::Host(starting) => starting.put_off(time),
            Self::Containers(starting) => starting.put_off(time),
        }
    }

    /// Ends the start before the app is ready, because the caller cancelled
    /// the operation, and returns the notes so far.
    pub(super) fn into_notes(self) -> Vec<Note> {
        match self {
            Self::Host(starting) => starting.into_notes(),
            Self::Containers(starting) => starting.into_notes(),
        }
    }

    /// Ends the start because another app failed, and returns the app's
    /// outcome and notes. What it started keeps running.
    pub(super) fn left_waiting(self) -> (AppOutcome, Vec<Note>) {
        match self {
            Self::Host(starting) => starting.left_waiting(),
            Self::Containers(starting) => starting.left_waiting(),
        }
    }
}

impl<'e> Op<'e, '_> {
    /// Goes on with `start` until something has to be waited for, and
    /// returns how the app's start ended, or `None` while it goes on.
    ///
    /// # Errors
    ///
    /// Returns the failures that end the whole operation, as
    /// [`Op::advance`] and [`Op::advance_containers`] do.
    pub(super) fn advance_app<'p>(
        &mut self,
        start: &mut AppStart<'p>,
    ) -> Result<Option<AppStep>, PhaseError>
    where
        'e: 'p,
    {
        match start {
            AppStart::Host(starting) => self.advance(starting),
            AppStart::Containers(starting) => self.advance_containers(starting),
        }
    }

    /// Takes what `start` waits for out of what this operation started when
    /// it replaced something that ran, so an error that ends the operation
    /// leaves it running.
    pub(super) fn leave_replacement(&mut self, start: &AppStart<'_>) {
        match start {
            AppStart::Host(starting) => {
                if let Some(target) = starting.replacement() {
                    self.forget_begun(target);
                }
            }
            AppStart::Containers(starting) => {
                if let Some(app) = starting.replacement() {
                    self.started
                        .retain(|begun| !matches!(begun, Begun::Containers(name) if name == app));
                }
            }
        }
    }
}
