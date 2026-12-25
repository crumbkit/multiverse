//! The error value of a Docker call: its message, its cause, what phase was
//! doing, and the line that Docker printed for its own error, each kept
//! short. The `failure` module beside it holds only whether Docker did not
//! answer or refused.

use std::borrow::Cow;
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::printable::in_quotes;
use crate::record::docker::{DockerFailure, DockerKind};

/// A failure of a Docker call.
///
/// Beside its message and cause, it names what phase was doing, so a
/// program can match on those facts instead of reading the message: the
/// docker command or step ([`DockerError::operation`]), the container it
/// worked on, by its compose service ([`DockerError::service`]) or its id
/// ([`DockerError::container_id`]), and for a foreign object, its
/// kind and name ([`DockerError::foreign`]). None of them holds a value of
/// a variable. [`DockerError::docker_line`] gives Docker's own error line
/// apart from phase's sentence, when Docker printed one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DockerError {
    /// How the call failed.
    kind: DockerFailure,
    /// What failed, or Docker's answer when it refused.
    message: String,
    /// What kind of failure it is.
    cause: DockerCause,
    /// What phase was doing when Docker failed, boxed so that the error
    /// stays small.
    context: Box<DockerContext>,
}

/// What phase was doing when a Docker call failed, and the line that Docker
/// printed for its own error. It holds names and Docker's own line only,
/// and no value of a variable.
///
/// In JSON each field is left out when it is `None`, and a field that this
/// version does not know is ignored, so a report from a newer phase still
/// parses.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct DockerContext {
    /// The docker command or step as phase names it, such as `pull`,
    /// `compose up`, `stop`, `rm`, `container inspect`, `logs` or `secret
    /// write`, or `None` when phase did not name one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operation: Option<Cow<'static, str>>,
    /// The compose service of the container that the command worked on,
    /// which is the name of its process in the plan, such as `server`, or
    /// `None`. `up`, `down` and the secret writes name a container this
    /// way.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service: Option<String>,
    /// The 64-hex-digit id of the container that the command worked on, or
    /// `None`. `sweep`, which knows a container only by the id the run
    /// record keeps, names a container this way.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub container_id: Option<String>,
    /// The object whose labels do not name phase's scope, for a failure
    /// whose cause is [`DockerCause::Foreign`], or `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub foreign: Option<ForeignObject>,
    /// The line that Docker printed for its own error, such as `Error
    /// response from daemon: ... port is already allocated`, kept to
    /// [`MOST_DOCKER_MESSAGE_BYTES`] bytes, or `None`.
    ///
    /// It comes only from a docker command's standard error, and only
    /// from a line in one of Docker's own error forms: `Error response
    /// from daemon:`, `error from daemon in stream:`, `Error: No such
    /// container:`, `Cannot connect to the Docker daemon` or `failed to
    /// connect to the docker API at`. `docker compose up --detach` gives
    /// its last line of standard error in one of these forms. `docker
    /// logs` gives such a line only when it is the last of standard error
    /// and docker then exits with code 1. The `docker exec` of a secret
    /// script never gives one, because phase never reads what it prints.
    /// Every other command gives its last line only when every line of its
    /// standard error is in one of these forms. Any
    /// other failure leaves it `None`, so a line that a container or an
    /// app wrote, which may hold a credential, does not become it. The
    /// section on containers in phase's design says more.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub docker_line: Option<String>,
}

/// A Docker object that has a name of phase's and whose labels do not name
/// phase's scope, so phase leaves it alone.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ForeignObject {
    /// The object's kind.
    pub kind: DockerKind,
    /// The object's Docker name.
    pub name: String,
}

impl ForeignObject {
    /// Returns the object's kind.
    #[must_use]
    pub const fn kind(&self) -> DockerKind {
        self.kind
    }

    /// Returns the object's Docker name.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }
}

/// What kind of failure a [`DockerError`] is, which a program can match on
/// instead of reading the message. A cause holds no value of a variable,
/// and no text of Docker's.
///
/// In JSON a cause is its name in snake case, such as `"pull_failed"` or
/// `"daemon_unavailable"`, and these names are stable. A name that this
/// version does not know reads as [`DockerCause::Unknown`], so a report
/// from a newer phase still parses.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum DockerCause {
    /// No `docker` program is on `PATH`.
    DockerMissing,
    /// The `docker` program runs, and its `compose` plugin is not
    /// installed.
    ComposeMissing,
    /// The `docker` program runs, and its daemon does not answer, or its
    /// context is unknown.
    DaemonUnavailable,
    /// Docker has no free address pool for a network, so it cannot
    /// connect a container.
    NoAddressPool,
    /// Docker answered a pull of the app's image with an error, such as an
    /// image that the registry does not have.
    PullFailed,
    /// Docker answered a command with an error.
    Refused,
    /// A docker command did not finish within its deadline, so phase
    /// stopped it.
    TimedOut,
    /// The caller cancelled the operation while a docker command ran, so
    /// phase stopped the command.
    Cancelled,
    /// A docker object has a name of phase's, and its labels do not name
    /// the scope, so phase leaves it alone.
    Foreign,
    /// A step of phase around a docker command failed, such as a check of
    /// a scope or a read of the run directory, or docker printed what
    /// phase cannot read.
    Unexpected,
    /// A cause that this version of phase does not know, read from JSON
    /// that a newer phase wrote. phase never gives it to a failure.
    /// Serializing it again writes `"unknown"`, so the cause's original
    /// name is not kept.
    #[serde(other)]
    Unknown,
}

/// The most bytes of Docker's message that a [`DockerError`] keeps. A
/// longer message keeps its first bytes up to a character boundary and
/// ends with `...`, so a report or an error stays short.
pub const MOST_DOCKER_MESSAGE_BYTES: usize = 2048;

/// The marker at the end of a message that was cut short.
const CUT: &str = "...";

/// The most bytes of docker's own line in a message, so that the words that phase
/// puts before and after it, and its last quotation mark, stay below
/// [`MOST_DOCKER_MESSAGE_BYTES`].
const MOST_SAID_BYTES: usize = MOST_DOCKER_MESSAGE_BYTES - 512;

/// Returns `line`, which docker, an image or a registry wrote, in quotation
/// marks, with as much of its start as [`MOST_SAID_BYTES`] bytes hold.
pub(crate) fn said(line: &str) -> String {
    let mut shown = in_quotes(line);
    let mut end = line.len();
    while shown.len() > MOST_SAID_BYTES {
        end = line.floor_char_boundary(end.saturating_sub(shown.len() - MOST_SAID_BYTES));
        shown = in_quotes(&format!("{}{CUT}", line.get(..end).unwrap_or_default()));
    }
    shown
}

/// Returns `message`, kept to [`MOST_DOCKER_MESSAGE_BYTES`] bytes.
///
/// Docker's messages may echo the arguments of the command that failed,
/// such as a container's name or id, a volume's name or a path. phase
/// never puts a value of a variable in an argument, a compose file or a
/// label: a value reaches only the environment of a `docker compose up`
/// child, under a private reference that the compose file names. So a
/// message that echoes what phase sent holds no value.
pub(crate) fn bounded(mut message: String) -> String {
    if message.len() <= MOST_DOCKER_MESSAGE_BYTES {
        return message;
    }
    let mut end = MOST_DOCKER_MESSAGE_BYTES - CUT.len();
    while !message.is_char_boundary(end) {
        end -= 1;
    }
    message.truncate(end);
    message.push_str(CUT);
    message
}

impl DockerError {
    /// Returns the failure of a Docker that did not answer, which `message`
    /// describes, kept to [`MOST_DOCKER_MESSAGE_BYTES`] bytes. Its cause is
    /// [`DockerCause::DaemonUnavailable`].
    #[must_use]
    pub fn unavailable(message: String) -> Self {
        Self {
            kind: DockerFailure::Unavailable,
            message: bounded(message),
            cause: DockerCause::DaemonUnavailable,
            context: Box::default(),
        }
    }

    /// Returns the failure of a Docker that answered and refused, with its
    /// answer `message`, kept to [`MOST_DOCKER_MESSAGE_BYTES`] bytes. Its
    /// cause is [`DockerCause::Refused`].
    #[must_use]
    pub fn refused(message: String) -> Self {
        Self {
            kind: DockerFailure::Refused,
            message: bounded(message),
            cause: DockerCause::Refused,
            context: Box::default(),
        }
    }

    /// Returns this failure with the cause `cause`. Its message stays.
    #[must_use]
    pub(crate) const fn with_cause(mut self, cause: DockerCause) -> Self {
        self.cause = cause;
        self
    }

    /// Returns whether Docker did not answer or answered and refused.
    #[must_use]
    pub const fn kind(&self) -> DockerFailure {
        self.kind
    }

    /// Returns what failed, without the words that [`fmt::Display`] puts
    /// before it.
    #[must_use]
    pub fn message(&self) -> &str {
        &self.message
    }

    /// Returns what kind of failure this is.
    #[must_use]
    pub const fn cause(&self) -> DockerCause {
        self.cause
    }

    /// Returns what phase was doing when Docker failed.
    #[must_use]
    pub const fn context(&self) -> &DockerContext {
        &self.context
    }

    /// Returns the docker command or step that failed, as phase names it,
    /// such as `pull`, `compose up`, `stop`, `rm`, `container inspect`,
    /// `logs` or `secret write`, or `None` when phase did not name one.
    #[must_use]
    pub fn operation(&self) -> Option<&str> {
        self.context().operation.as_deref()
    }

    /// Returns the compose service of the container that the failed
    /// command worked on, which is its process's name, or `None`.
    #[must_use]
    pub fn service(&self) -> Option<&str> {
        self.context().service.as_deref()
    }

    /// Returns the id of the container that the failed command worked on,
    /// or `None`.
    #[must_use]
    pub fn container_id(&self) -> Option<&str> {
        self.context().container_id.as_deref()
    }

    /// Returns the object whose labels do not name phase's scope, for a
    /// failure whose cause is [`DockerCause::Foreign`], or `None`.
    #[must_use]
    pub const fn foreign(&self) -> Option<&ForeignObject> {
        self.context().foreign.as_ref()
    }

    /// Returns the line that Docker printed for its own error, apart from
    /// phase's sentence, such as `Error response from daemon: ... port is
    /// already allocated`, or `None`. [`DockerContext::docker_line`] says
    /// which lines it can be.
    #[must_use]
    pub fn docker_line(&self) -> Option<&str> {
        self.context().docker_line.as_deref()
    }

    /// Returns this failure with `line` as Docker's own error line, kept
    /// to [`MOST_DOCKER_MESSAGE_BYTES`] bytes. Its message and cause stay.
    /// The caller passes only a line that [`DockerContext::docker_line`]
    /// allows.
    #[must_use]
    pub(crate) fn with_docker_line(mut self, line: Option<String>) -> Self {
        self.context.docker_line = line.map(bounded);
        self
    }

    /// Returns this failure as one of the docker command or step
    /// `operation` on the container of the compose service `service`. Its
    /// message and cause stay.
    #[must_use]
    pub(crate) fn during(mut self, operation: &'static str, service: Option<&str>) -> Self {
        let context = &mut self.context;
        context.operation = Some(Cow::Borrowed(operation));
        context.service = service.map(str::to_owned);
        self
    }

    /// Returns this failure as one of the docker command or step
    /// `operation` on the container whose id is `id`. Its message and cause
    /// stay.
    #[must_use]
    pub(crate) fn during_on_id(mut self, operation: &'static str, id: Option<&str>) -> Self {
        let context = &mut self.context;
        context.operation = Some(Cow::Borrowed(operation));
        context.container_id = id.map(str::to_owned);
        self
    }

    /// Returns this failure as one about the foreign object of `kind`
    /// named `name`. Its message and cause stay.
    #[must_use]
    pub(crate) fn about_foreign(mut self, kind: DockerKind, name: &str) -> Self {
        self.context.foreign = Some(ForeignObject {
            kind,
            name: name.to_owned(),
        });
        self
    }
}

impl fmt::Display for DockerError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let message = &self.message;
        match self.kind {
            DockerFailure::Unavailable => write!(formatter, "Docker did not answer: {message}"),
            DockerFailure::Refused => write!(formatter, "Docker refused: {message}"),
        }
    }
}

impl std::error::Error for DockerError {}
