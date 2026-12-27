//! The errors that [`Plan::new`](super::Plan::new) returns when a rule of a
//! plan fails. The rules are in `apps`, which calls those in `processes`
//! and `permissions`.

use std::fmt;
use std::path::PathBuf;

use super::RunnerKind;
use crate::name::{AppName, PortName, ProcessName};
use crate::printable::in_quotes;

mod apps;
mod permissions;
mod plan_problem;
mod process_problem;
mod processes;

pub(super) use apps::check_apps;
pub(crate) use apps::write_paths;
pub use permissions::PermissionProblem;
pub(crate) use permissions::STATE;
pub use process_problem::ProcessProblem;

/// The reason that a set of apps is not a valid plan.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum PlanError {
    /// Two apps have this name.
    #[non_exhaustive]
    DuplicateApp {
        /// The name.
        app: AppName,
    },
    /// Two processes of the app have this name.
    #[non_exhaustive]
    DuplicateProcess {
        /// The app.
        app: AppName,
        /// The name.
        process: ProcessName,
    },
    /// The app depends on an app that the plan lacks.
    #[non_exhaustive]
    UnknownDependency {
        /// The app.
        app: AppName,
        /// The app it depends on.
        depends: AppName,
    },
    /// The apps depend on each other in a cycle, so none of them can start
    /// first.
    #[non_exhaustive]
    DependencyCycle {
        /// The apps of the cycle, in dependency order, ending with the app
        /// it starts with.
        apps: Vec<AppName>,
    },
    /// The processes of the app depend on each other in a cycle, so none of
    /// them can start first.
    #[non_exhaustive]
    ProcessCycle {
        /// The app.
        app: AppName,
        /// The processes of the cycle, in dependency order, ending with the
        /// process it starts with.
        processes: Vec<ProcessName>,
    },
    /// The app's source cannot be used.
    #[non_exhaustive]
    BadSource {
        /// The app.
        app: AppName,
        /// What is wrong with it.
        problem: SourceProblem,
    },
    /// The app's source does not suit its runner: a host app runs from an
    /// image, or a container app runs from a release or a checkout.
    #[non_exhaustive]
    RunnerMismatch {
        /// The app.
        app: AppName,
        /// The app's runner.
        runner: RunnerKind,
    },
    /// The app's permissions let it listen on a port it does not have.
    #[non_exhaustive]
    UnknownPort {
        /// The app.
        app: AppName,
        /// The port.
        port: PortName,
    },
    /// An `up --env` override names a variable that a process cannot
    /// receive.
    #[non_exhaustive]
    BadOverride {
        /// The app.
        app: AppName,
        /// The variable's name.
        name: String,
    },
    /// An `up --env` override names a variable that the app's permissions
    /// name as a secret. An override is never a secret.
    #[non_exhaustive]
    SecretOverride {
        /// The app.
        app: AppName,
        /// The variable's name.
        name: String,
    },
    /// The app's container options cannot be used.
    #[non_exhaustive]
    BadContainer {
        /// The app.
        app: AppName,
        /// What is wrong with them.
        problem: ContainerProblem,
    },
    /// The app's permissions cannot be enforced as written.
    #[non_exhaustive]
    BadPermissions {
        /// The app.
        app: AppName,
        /// What is wrong with them.
        problem: PermissionProblem,
    },
    /// A process of the app cannot run as planned.
    #[non_exhaustive]
    BadProcess {
        /// The app.
        app: AppName,
        /// The process.
        process: ProcessName,
        /// What is wrong with it.
        problem: ProcessProblem,
    },
}

/// What is wrong with an app's source.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum SourceProblem {
    /// The checkout's directory is a relative path.
    #[non_exhaustive]
    RelativeCheckout(PathBuf),
    /// The build's output is empty, absolute or leaves the checkout.
    #[non_exhaustive]
    OutputOutsideCheckout(PathBuf),
    /// The release's program is empty, absolute or leaves the asset.
    #[non_exhaustive]
    BinaryOutsideAsset(PathBuf),
}

/// What is wrong with an app's container options.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ContainerProblem {
    /// A host app has container options.
    OnHostApp,
    /// A bind mount's host directory is a relative path.
    #[non_exhaustive]
    RelativeHostPath(PathBuf),
    /// A bind mount or cache volume is mounted at a relative path inside the
    /// container.
    #[non_exhaustive]
    RelativeContainerPath(PathBuf),
    /// The run-as user is empty.
    EmptyUser,
    /// The volume owner is neither `keep` nor a numeric `uid` or
    /// `uid:gid`. A user's name is refused, because an image's own
    /// `/etc/passwd` could map it to root.
    #[non_exhaustive]
    BadOwner(String),
}

impl fmt::Display for PlanError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DuplicateApp { app } => write!(formatter, "two apps are named {app}"),
            Self::DuplicateProcess { app, process } => {
                write!(formatter, "two processes of {app} are named {process}")
            }
            Self::UnknownDependency { app, depends } => {
                write!(
                    formatter,
                    "{app} depends on {depends}, which the plan lacks"
                )
            }
            Self::DependencyCycle { apps } => {
                formatter.write_str("the apps depend on each other in a cycle: ")?;
                write_chain(formatter, apps)
            }
            Self::ProcessCycle { app, processes } => {
                write!(
                    formatter,
                    "the processes of {app} depend on each other in a cycle: "
                )?;
                write_chain(formatter, processes)
            }
            Self::BadSource { app, problem } => {
                write!(
                    formatter,
                    "the source of {app} cannot be used because {problem}"
                )
            }
            Self::RunnerMismatch { app, runner } => {
                let runner = match runner {
                    RunnerKind::Host => "host",
                    RunnerKind::Container => "container",
                };
                write!(
                    formatter,
                    "{app} is a {runner} app with a source that does not suit it"
                )
            }
            Self::UnknownPort { app, port } => write!(
                formatter,
                "{app} may listen on {port}, which is not one of its ports"
            ),
            Self::BadOverride { app, name } => write!(
                formatter,
                "an override of {app} names the variable {name}, which a process cannot receive",
                name = in_quotes(&name)
            ),
            Self::SecretOverride { app, name } => write!(
                formatter,
                "an override of {app} sets the secret {name}, and an override is never a secret"
            ),
            Self::BadContainer { app, problem } => {
                write!(
                    formatter,
                    "the container options of {app} cannot be used because {problem}"
                )
            }
            Self::BadPermissions { app, problem } => write!(
                formatter,
                "the permissions of {app} cannot be enforced because {problem}"
            ),
            Self::BadProcess {
                app,
                process,
                problem,
            } => write!(formatter, "{app}/{process} cannot run because {problem}"),
        }
    }
}

impl std::error::Error for PlanError {}

/// Writes `names` joined by ` -> `.
fn write_chain<N: fmt::Display>(formatter: &mut fmt::Formatter<'_>, names: &[N]) -> fmt::Result {
    for (index, name) in names.iter().enumerate() {
        if index > 0 {
            formatter.write_str(" -> ")?;
        }
        write!(formatter, "{name}")?;
    }
    Ok(())
}
