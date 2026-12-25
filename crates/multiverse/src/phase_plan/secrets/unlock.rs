//! How long one command waits for 1Password to be unlocked, and which store it
//! asks no more after a refusal.
//!
//! The first answer of 1Password can take a person's time, so all units of a
//! command share one wait for it. Only the time in which mxv reads 1Password
//! counts, so neither a slow `aws` nor a build uses it up. Once 1Password answered, each unit has
//! [`SECRET_WAIT`] of its own. A store that is locked, whose prompt a person
//! refused, or that did not answer in time is asked no more, because each
//! further read could show the person another prompt. 1Password and the
//! Keychain stop apart from each other.

use std::cell::Cell;
use std::io;
use std::time::{Duration, Instant};

use starmap::Secret;
use starmap_resolve::{Lookup, SecretError};

use super::SECRET_WAIT;

/// The words, in lower case, that a failure of `op` holds when nobody unlocked
/// 1Password and starmap-resolve gives the failure no name of its own.
/// starmap-resolve stops its own reads at the first four. `op` 2.39 ends a
/// prompt that nobody answers with `authorization timeout`. A name in `op`'s
/// line that holds such words stops the reads too, which errs towards one
/// prompt fewer. An error code of `op` would replace this list.
const UNANSWERED: [&str; 5] = [
    "dismiss",
    "signed in",
    "signed out",
    "sign in",
    "authorization timeout",
];

/// The least of the wait that a person can still use. mxv asks 1Password no more
/// when less is left, so its line never promises 0 seconds.
const LEAST: Duration = Duration::from_secs(1);

/// Why a command asks a store no more.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stop {
    /// The store is locked.
    Locked,
    /// A person refused the store's prompt.
    Denied,
    /// The store did not answer in time.
    Deadline,
    /// `op` failed with one of the words of [`UNANSWERED`].
    Unclear,
}

impl Stop {
    /// Returns the stop that `error` brings, or `None` when another read can
    /// still succeed.
    fn of(error: &SecretError) -> Option<Self> {
        match error {
            SecretError::Locked => Some(Self::Locked),
            SecretError::Denied => Some(Self::Denied),
            SecretError::Deadline => Some(Self::Deadline),
            SecretError::Program(error) => {
                let text = error.to_string().to_lowercase();
                let unanswered = UNANSWERED.iter().any(|words| text.contains(words));
                unanswered.then_some(Self::Unclear)
            }
            SecretError::NotFound | SecretError::Unsupported | _ => None,
        }
    }

    /// Returns the error of a read that the stop refuses.
    fn error(self) -> SecretError {
        match self {
            Self::Locked => SecretError::Locked,
            Self::Denied => SecretError::Denied,
            Self::Deadline => SecretError::Deadline,
            Self::Unclear => SecretError::Program(io::Error::other(
                "mxv did not ask again, because an earlier read of this command failed",
            )),
        }
    }
}

/// The one wait of a command for 1Password's first answer, and the stores that
/// it asks no more. It holds no value.
#[derive(Debug)]
pub(crate) struct Unlock {
    /// How long the first answer of 1Password may take.
    wait: Duration,
    /// How much of that is left after the reads of 1Password so far.
    left: Cell<Duration>,
    /// Whether 1Password answered a read.
    answered: Cell<bool>,
    /// Why 1Password is asked no more.
    one_password: Cell<Option<Stop>>,
    /// Why the Keychain is asked no more.
    keychain: Cell<Option<Stop>>,
}

impl Unlock {
    /// Returns the wait of a command that read nothing yet, whose first answer
    /// of 1Password may take `wait`.
    pub(crate) const fn new(wait: Duration) -> Self {
        Self {
            wait,
            left: Cell::new(wait),
            answered: Cell::new(false),
            one_password: Cell::new(None),
            keychain: Cell::new(None),
        }
    }

    /// Returns how long the next read of 1Password may take, which is what is
    /// left of the one wait until it answered, or `None` when the command asks it
    /// no more. It is never less than [`LEAST`].
    pub(crate) fn wait(&self) -> Option<Duration> {
        if self.one_password.get().is_some() {
            None
        } else if self.answered.get() {
            Some(SECRET_WAIT)
        } else {
            Some(self.left.get()).filter(|left| *left >= LEAST)
        }
    }

    /// Returns the deadline of a unit that begins `now` to read its stores other
    /// than `gh` and `aws`, and that reads 1Password when `asks` is set. A unit
    /// that needs no unlock, or for which none can come any more, has
    /// [`SECRET_WAIT`].
    pub(super) fn deadline(&self, now: Instant, asks: bool) -> Instant {
        if !asks || self.answered.get() || self.one_password.get().is_some() {
            return now + SECRET_WAIT;
        }
        if self.left.get() < LEAST {
            self.one_password.set(Some(Stop::Deadline));
            return now + SECRET_WAIT;
        }
        now + self.left.get()
    }

    /// Takes `spent`, the time of one read of 1Password, from the wait.
    pub(super) fn spent(&self, spent: Duration) {
        self.left.set(self.left.get().saturating_sub(spent));
    }

    /// Returns why `lookup` is not read, when its store is asked no more.
    pub(super) fn refuses(&self, lookup: &Lookup<'_>) -> Option<SecretError> {
        self.stop_of(lookup)?.get().map(Stop::error)
    }

    /// Notes what the store of `lookup` answered.
    pub(super) fn heard(&self, lookup: &Lookup<'_>, answer: &Result<Secret, SecretError>) {
        let Some(stop) = self.stop_of(lookup) else {
            return;
        };
        if matches!(lookup, Lookup::Reference { .. })
            && matches!(answer, Ok(_) | Err(SecretError::NotFound))
        {
            self.answered.set(true);
        }
        if let Err(error) = answer
            && stop.get().is_none()
        {
            stop.set(Stop::of(error));
        }
    }

    /// Notes that 1Password used up the time of a unit while it read several
    /// references together, which reaches no single lookup.
    pub(super) fn ran_out(&self) {
        if self.one_password.get().is_none() {
            self.one_password.set(Some(Stop::Deadline));
        }
    }

    /// Returns why a reference that timed out has no value, when the reason is
    /// that nobody unlocked 1Password in time.
    pub(super) fn not_unlocked(&self) -> Option<String> {
        let unanswered = self.one_password.get() == Some(Stop::Deadline) && !self.answered.get();
        unanswered.then(|| format!("1Password was not unlocked within {}", spoken(self.wait)))
    }

    /// Returns the stop of the store that `lookup` reads.
    const fn stop_of(&self, lookup: &Lookup<'_>) -> Option<&Cell<Option<Stop>>> {
        match lookup {
            Lookup::Reference { .. } => Some(&self.one_password),
            Lookup::Generated { .. } | Lookup::Saved { .. } => Some(&self.keychain),
            // starmap marks the lookup non-exhaustive, and mxv knows no store
            // of one that a later version adds.
            _ => None,
        }
    }
}

/// Returns `wait` in words: whole minutes, such as `2 minutes`, and otherwise
/// seconds, such as `20 seconds`. A part of a second counts as a whole one.
#[must_use]
pub fn spoken(wait: Duration) -> String {
    let seconds = wait.as_millis().div_ceil(1000);
    let (count, unit) = if seconds >= 60 && seconds.is_multiple_of(60) {
        (seconds / 60, "minute")
    } else {
        (seconds, "second")
    };
    let plural = if count == 1 { "" } else { "s" };
    format!("{count} {unit}{plural}")
}

#[cfg(test)]
mod tests;
