//! The place on the machine that a build waits for, and how the builds of
//! one command end.

use std::io::Write;
use std::path::Path;
use std::time::Duration;

use phase::{Cancel, VariableName};

use super::{BuildsPassed, SecretAsk};
use crate::name::WorkspaceName;
use crate::phase_plan::Unrunnable;
use crate::phase_plan::secrets::{AskedSecret, SecretFailure};
use crate::runs::{PermissionAsk, ProcessStatus};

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
    /// starts them without waiting and gives them no variables. A task has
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
    /// deadband 0.4 daemon that queued the work sends no line for 16
    /// seconds. Work whose [`Asked::needs_place`] is false does not wait.
    fn admit(&mut self, asked: &Asked<'_>) -> Box<dyn Place>;

    /// Returns where the output of one build is copied. A build always
    /// writes to a pipe that this library copies from, so a stream that is
    /// a terminal never reaches a sandboxed build.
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
    /// A selected host unit is new or asks for more than the grant of its
    /// repository, so nothing was built, stopped or started.
    NotGranted {
        /// What the units ask for, one ask for each repository, at least one.
        permissions: Vec<PermissionAsk>,
        /// The secrets of the selected units that no person granted either,
        /// by repository, or none when they cannot be compared.
        secrets: Vec<SecretAsk>,
    },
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
    pub(super) const fn exit_code(&self) -> Option<i32> {
        match self {
            Self::Failed { code, .. } => *code,
            Self::Unstartable { .. } | Self::TimedOut { .. } | Self::Interrupted => None,
        }
    }
}
