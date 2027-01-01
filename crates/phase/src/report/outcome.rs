//! How each app of a report ended.

use serde::{Deserialize, Serialize};

use super::{StartProblem, StartedBy};
use crate::name::{AppName, ProcessName};

/// What an operation did to one app.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "kebab-case")]
#[non_exhaustive]
pub enum AppOutcome {
    /// phase started the app from nothing. Every process is ready, unless
    /// another app of the report failed to start. phase waits for no app
    /// after a failure, so an app that was still starting then has this
    /// outcome too, and keeps running until the host program stops it.
    Started,
    /// The app was already running with the same inputs, so phase left it
    /// alone.
    AlreadyRunning,
    /// phase restarted the app, because its inputs changed or `restart`
    /// asked for it. Like a started app, it may not be ready yet when
    /// another app of the report failed to start, and the next `up` then
    /// waits for it.
    Restarted,
    /// phase did not start the app because an app it depends on did not
    /// start, or because another app failed to start.
    NotStarted,
    /// A process of the app failed to start, so phase stopped what it had
    /// started of the app. A process that an earlier operation started is
    /// not among that, and keeps running unless it ended by itself.
    #[non_exhaustive]
    Failed {
        /// The process that failed.
        process: ProcessName,
        /// Why it failed.
        problem: StartProblem,
        /// Which operation started it. JSON leaves out this operation.
        #[serde(default, skip_serializing_if = "StartedBy::is_this_operation")]
        started_by: StartedBy,
    },
    /// phase stopped the app and checked that its processes are gone.
    Stopped,
    /// The caller cancelled the operation before phase reached the app, so
    /// phase left it as it was.
    Untouched,
    /// The app was not running.
    NotRunning,
    /// `down` left the shared service running because these running apps
    /// need it.
    #[non_exhaustive]
    KeptRunning {
        /// The apps that need it.
        needed_by: Vec<AppName>,
    },
    /// A deadline passed while phase was starting the app, so phase does not
    /// know whether it is running. phase does not retry it.
    StartUncertain,
    /// A deadline passed while phase was stopping the app, so phase does not
    /// know whether it has stopped. phase does not retry it.
    StopUncertain,
    /// phase stopped what it could of the app, and left processes that it
    /// could not stop or could not prove are its own. The app's notes name
    /// each one, and the run record keeps them.
    Left,
    /// phase could not act on the app because of a failure that is not a
    /// process's start problem, such as a source that a later release
    /// settles. phase started nothing more of the app.
    #[non_exhaustive]
    Errored {
        /// The failure's stable code, such as `phase::app::not_runnable`.
        code: String,
        /// The failure's message, which holds no environment value.
        message: String,
    },
}

impl AppOutcome {
    /// Returns the outcome of an app whose `process` failed to start
    /// because of `problem`.
    #[must_use]
    pub const fn failed(process: ProcessName, problem: StartProblem) -> Self {
        Self::Failed {
            process,
            problem,
            started_by: StartedBy::ThisOperation,
        }
    }

    /// Returns the outcome of an app whose `process`, which an earlier
    /// operation started, did not become ready because of `problem`.
    #[must_use]
    pub const fn failed_earlier(process: ProcessName, problem: StartProblem) -> Self {
        Self::Failed {
            process,
            problem,
            started_by: StartedBy::EarlierOperation,
        }
    }

    /// Returns the outcome of an app that phase could not act on because of
    /// `error`.
    #[must_use]
    pub fn errored(error: &crate::PhaseError) -> Self {
        Self::Errored {
            code: error.code().to_owned(),
            message: error.to_string(),
        }
    }

    /// Returns the outcome of a shared service that `down` left running
    /// because the apps `needed_by` need it.
    #[must_use]
    pub const fn kept_running(needed_by: Vec<AppName>) -> Self {
        Self::KeptRunning { needed_by }
    }
}
