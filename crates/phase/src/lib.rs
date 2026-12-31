//! phase runs the apps of one workspace on the local machine.
//!
//! multiverse builds a [`Plan`] from the workspace record and each app's
//! manifest, and calls [`Phase::up`] with it. A host app's processes run
//! under a keeper each, and a container app runs as a Docker Compose
//! project. An app's environment comes from an [`EnvironmentSource`], whose
//! [`AppliedEnvironment`] applies values to a process and never returns
//! one. phase records what it started in a run record, so that
//! [`Phase::sweep`] can stop it after a crash, and reports state as JSON
//! documents such as [`Status`].
//!
//! [`Phase::granted`] and [`Phase::grant`] keep what a person granted the
//! host apps of a repository, and [`Grants::growth`] says what a plan asks
//! for beyond it. The host program asks the person and calls the check
//! before [`Phase::up`]; `up` itself compares no grant.
//!
//! The library reads no environment variable and writes to no standard
//! stream. The `mxv` command links it.

pub mod calendar;
mod cancel;
mod clock;
mod engine;
mod env;
mod error;
mod exit;
mod grants;
mod logs;
mod millis;
mod name;
mod net;
mod phase;
mod plan;
mod printable;
pub mod random;
mod record;
mod report;
mod sandbox;
mod select;
mod source;
mod status;
#[cfg(test)]
mod test_docker;
// The tests of `test_docker` lie apart from it, because mxv's tests include
// `test_docker.rs` by its path and must not compile them again.
#[cfg(test)]
#[path = "test_docker/tests.rs"]
mod test_docker_tests;

pub use crate::cancel::{COMPOSE_PATIENCE, Cancel};
pub use crate::engine::container;
pub use crate::engine::container::{BadLabelPrefix, LabelPrefix};
pub use crate::engine::exec::{
    ExecFinished, ExecIo, ExecOutcome, ExecOutput, ExecRequest, exec_runs_in_own_group,
};
pub use crate::engine::host;
pub use crate::engine::keeper;
pub use crate::engine::run::{Pending, PendingWhy};
pub use crate::engine::wait_notice::{LongWait, WaitNotice};
pub use crate::env::{
    AppliedEnvironment, DigestKey, EnvDigest, EnvironmentError, EnvironmentSource,
};
pub use crate::error::{NotRunnable, Operation, PhaseError, VolumeOwnerProblem};
pub use crate::exit::exit_status;
pub use crate::grants::{
    Asked, Grant, GrantPlace, GrantRequest, GrantScope, Grants, Growth, Revoked, SecretGrants,
    SecretRead, SecretRequest,
};
pub use crate::logs::{LineSink, LogLine, LogNote, LogRequest, LogStream, MOST_TAIL_BYTES, tail};
pub use crate::name::{
    AppName, BadName, MOST_NAME_BYTES, PortName, ProcessName, VariableName, VolumeName,
    WorkspaceId, WorkspaceName, check_unit_name, is_unit_name, is_variable_name,
};
pub use crate::phase::{
    DEFAULT_KILL_WAIT, DEFAULT_LOCK_WAIT, DEFAULT_START_GRACE, Phase, UpDeadlines,
};
pub use crate::plan::container::{BindMount, ContainerOptions, KEEP_OWNER, is_volume_owner};
pub use crate::plan::probe::{
    BadLogPattern, DEFAULT_FAILURE_THRESHOLD, DEFAULT_PROBE_PERIOD, DEFAULT_PROBE_TIMEOUT,
    HttpStatus, JsonExpectation, JsonPointer, JsonScalar, LEAST_PUBLISHED_PROBE_TIMEOUT,
    LogPattern, MOST_EXPECTED_STRING_BYTES, MOST_JSON_EXPECTATIONS, Probe, ProbeCheck,
};
pub use crate::plan::restart::{
    Backoff, BadBackoff, DEFAULT_FIRST_BACKOFF, DEFAULT_MOST_BACKOFF, DEFAULT_STOP_GRACE,
    LimitsWithoutRestart, Resolve, Restart, RestartLimits, Stop, StopSignal,
};
pub use crate::plan::{
    AppPlan, ContainerProblem, DEFAULT_READY_TIMEOUT, MOST_READY_TIMEOUT, MOST_STOP_GRACE,
    OnceWithoutOneshot, OwnServer, PermissionProblem, Permissions, Plan, PlanError, ProcessKind,
    ProcessPlan, ProcessProblem, RunnerKind, SecretDelivery, SourceProblem,
};
pub use crate::printable::{each_in_quotes, in_quotes, printable};
pub use crate::record::{
    BadContainerId, BadDockerName, CREATION_WAIT, ContainerId, DockerCause, DockerContext,
    DockerError, DockerFailure, DockerKind, DockerName, ForeignObject, Handle,
    MOST_DOCKER_MESSAGE_BYTES, MOST_DOCKER_NAME_BYTES, ObjectKind, Role, SweepOutcome, Swept,
    SweptItem, SweptObject,
};
pub use crate::report::{AppOutcome, AppReport, Note, Report, StartProblem, StartedBy};
pub use crate::sandbox::{LANDLOCK_UNSANDBOXED, SEATBELT_PARTIAL, Sandboxing, sandbox_unavailable};
pub use crate::select::{BadTarget, Selection, Target};
pub use crate::source::{
    AssetName, BadSourceText, BuildSpec, GithubRepository, ImageReference, MOST_IMAGE_BYTES,
    MOST_REPOSITORY_BYTES, MOST_VERSION_BYTES, ReleaseSpec, Source, Verification, Version,
};
pub use crate::status::{
    ExitReason, LastExit, ProcessState, SourceSummary, Status, StatusRow, StatusSchema,
    UnknownReason, WorkspaceState,
};
pub use crumbkit_process::Status as ChildStatus;
