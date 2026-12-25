//! The place on the machine that a build waits for, and how the builds of
//! one command end.

use std::io::Write;
use std::path::Path;
use std::time::Duration;

use phase::{Cancel, VariableName};

use super::BuildsPassed;
use crate::name::WorkspaceName;
use crate::phase_plan::Unrunnable;
use crate::runs::PermissionAsk;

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
    /// The flag that the admission sets when the person interrupts the
    /// builds. The admission may watch for that only once it has a place,
    /// because the wait for a place cannot be cancelled.
    pub cancel: &'a Cancel,
}

/// A way to wait for a place on the machine before heavy work starts.
pub trait Admission {
    /// Waits until the work `asked` describes may start, and returns the
    /// place that counts it as running. A machine that is busy for an hour
    /// holds the work for an hour. An admission may stop waiting on its own
    /// and let the work start, as mxv's deadband admission does when a
    /// deadband 0.4 daemon that queued the work sends no line for 16
    /// seconds.
    fn admit(&mut self, asked: &Asked<'_>) -> Box<dyn Place>;

    /// Returns where the output of one build is copied. A build always
    /// writes to a pipe that this library copies from, so a stream that is
    /// a terminal never reaches a sandboxed build.
    fn output(&self) -> Box<dyn Write + Send>;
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
    /// A selected host unit is new or asks for more than the grant of the
    /// workspace's repository, so nothing was built, stopped or started.
    NotGranted(PermissionAsk),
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
