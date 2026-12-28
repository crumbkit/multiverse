//! What is wrong with one process of a plan, and the text that says so.

use std::fmt;
use std::path::PathBuf;

use crate::name::{PortName, ProcessName};
use crate::plan::probe::{JsonPointer, MOST_EXPECTED_STRING_BYTES, MOST_JSON_EXPECTATIONS};
use crate::printable::in_quotes;

/// What is wrong with a process in a plan.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ProcessProblem {
    /// A host process's command is empty.
    EmptyCommand,
    /// A host process's program, the first word of its command, is empty.
    EmptyProgram,
    /// The process's working directory is absolute or leaves its app's
    /// directory.
    CwdOutsideApp,
    /// The command names `{program}`, but the app runs from a checkout
    /// without a build, so it has no program.
    ProgramWithoutBuild,
    /// The process depends on a process its app does not have.
    #[non_exhaustive]
    UnknownDependency(ProcessName),
    /// The process receives a variable whose name a process cannot receive.
    #[non_exhaustive]
    BadVariableName(String),
    /// The process receives a variable whose name starts with `LD_` or
    /// `DYLD_`, which phase gives no process.
    #[non_exhaustive]
    LoaderVariable(String),
    /// The process marks a variable optional that it does not receive.
    #[non_exhaustive]
    UndeclaredOptional(String),
    /// The process compares the value of a variable that it does not
    /// receive.
    #[non_exhaustive]
    UndeclaredCompared(String),
    /// The process compares the value of a variable that its app's
    /// permissions name as a secret.
    #[non_exhaustive]
    SecretCompared(String),
    /// The ready timeout is zero or longer than
    /// [`MOST_READY_TIMEOUT`](crate::plan::MOST_READY_TIMEOUT).
    ReadyTimeoutOutOfRange,
    /// The stop grace is longer than [`MOST_STOP_GRACE`](crate::plan::MOST_STOP_GRACE).
    StopGraceOutOfRange,
    /// A container process's `tcp` probe has a timeout shorter than
    /// [`LEAST_PUBLISHED_PROBE_TIMEOUT`](crate::plan::probe::LEAST_PUBLISHED_PROBE_TIMEOUT), which leaves no time to tell the
    /// container's listener from Docker's port proxy.
    PublishedProbeTimeoutTooShort,
    /// The process, or its probe, names a port its app does not have.
    #[non_exhaustive]
    UnknownPort(PortName),
    /// A host process publishes a port, mounts a volume, asks for its
    /// secrets in its container's environment or names the owner of its
    /// secret files, which only a container process does.
    ContainerFieldOnHost,
    /// A volume is mounted at a relative path inside the container.
    #[non_exhaustive]
    RelativeContainerPath(PathBuf),
    /// The process's `secret_owner` is not a numeric `uid:gid`.
    #[non_exhaustive]
    BadSecretOwner(String),
    /// The process has an HTTP probe but no port.
    HttpProbeWithoutPort,
    /// A container process's HTTP or TCP probe asks a port that the
    /// process does not publish, so phase cannot reach it from the host.
    #[non_exhaustive]
    ProbePortUnpublished(PortName),
    /// The HTTP probe's path does not start with `/`.
    HttpPathWithoutSlash,
    /// The HTTP probe's path holds a space, a control character, a
    /// character outside ASCII or `#`, so phase cannot send it as written.
    HttpPathUnsendable,
    /// The HTTP probe's expected status is outside 100 to 599.
    #[non_exhaustive]
    HttpStatusOutOfRange(u16),
    /// A JSON pointer of the HTTP probe is not empty and does not start
    /// with `/`, or holds a `~` followed by anything other than `0` or `1`.
    #[non_exhaustive]
    BadJsonPointer(JsonPointer),
    /// The HTTP probe has more than [`MOST_JSON_EXPECTATIONS`] JSON
    /// expectations.
    TooManyJsonExpectations,
    /// The HTTP probe expects the field at the pointer given to equal a
    /// string longer than [`MOST_EXPECTED_STRING_BYTES`] bytes.
    #[non_exhaustive]
    JsonStringTooLong(JsonPointer),
    /// The log probe's pattern is empty.
    EmptyLogPattern,
    /// The log probe's pattern is not a regular expression.
    #[non_exhaustive]
    BadLogPattern {
        /// The regular expression compiler's one-line reason.
        reason: String,
    },
    /// The command probe's command is empty.
    EmptyProbeCommand,
    /// The probe's period or timeout is zero.
    ZeroProbeTime,
    /// A oneshot process has a readiness probe, but it is ready when it
    /// exits with status 0.
    OneshotWithProbe,
    /// A oneshot process has a restart policy other than `no`. phase never
    /// restarts a oneshot: a failed oneshot fails its app, and the next
    /// `up` or `restart` runs it again.
    OneshotRestarts,
    /// A oneshot process listens on a port. It runs to completion, so
    /// nothing could connect to it.
    OneshotWithPort,
}

impl fmt::Display for ProcessProblem {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyCommand => formatter.write_str("its command is empty"),
            Self::EmptyProgram => {
                formatter.write_str("its program, the first word of its command, is empty")
            }
            Self::CwdOutsideApp => {
                formatter.write_str("its working directory is outside its app's directory")
            }
            Self::ProgramWithoutBuild => {
                formatter.write_str("it names `{program}` but its checkout has no build")
            }
            Self::UnknownDependency(process) => {
                write!(formatter, "it depends on {process}, which its app lacks")
            }
            Self::BadVariableName(name) => write!(
                formatter,
                "it receives the variable {name}, which a process cannot receive", name = in_quotes(&name)
            ),
            Self::LoaderVariable(name) => write!(
                formatter,
                "it receives the variable {name}, which phase gives no process, because names that start with LD_ or DYLD_ configure the dynamic loader; remove it, or set it inside the command that the process runs", name = in_quotes(&name)
            ),
            Self::UndeclaredOptional(name) => write!(
                formatter,
                "it marks the variable {name} optional, which it does not receive", name = in_quotes(&name)
            ),
            Self::UndeclaredCompared(name) => write!(
                formatter,
                "it compares the value of the variable {name}, which it does not receive", name = in_quotes(&name)
            ),
            Self::SecretCompared(name) => write!(
                formatter,
                "it compares the value of the variable {name}, which its app's permissions name as a secret", name = in_quotes(&name)
            ),
            Self::StopGraceOutOfRange => {
                formatter.write_str("its stop grace is longer than an hour")
            }
            Self::PublishedProbeTimeoutTooShort => formatter.write_str(
                "its container's tcp probe has a timeout shorter than one second",
            ),
            Self::ReadyTimeoutOutOfRange => {
                formatter.write_str("its ready timeout is zero or longer than an hour")
            }
            Self::UnknownPort(port) => write!(formatter, "it names the unknown port {port}"),
            Self::ContainerFieldOnHost => {
                formatter.write_str(
                "it runs on the host but publishes a port, mounts a volume or sets secret_delivery or secret_owner",
            )
            }
            Self::RelativeContainerPath(path) => {
                write!(
                    formatter,
                    "it mounts a volume at the relative path {}",
                    in_quotes(&path.display())
                )
            }
            Self::BadSecretOwner(owner) => write!(
                formatter,
                "its secret_owner {owner} is not a numeric uid:gid such as 999:999", owner = in_quotes(&owner)
            ),
            Self::HttpProbeWithoutPort => formatter.write_str("it has an http probe but no port"),
            Self::ProbePortUnpublished(port) => write!(
                formatter,
                "its probe asks the port {port}, which its container does not publish"
            ),
            Self::HttpPathWithoutSlash => {
                formatter.write_str("its http probe's path does not start with `/`")
            }
            Self::HttpPathUnsendable => formatter.write_str(
                "its http probe's path holds a space, a control character, a character outside ASCII or `#`",
            ),
            Self::HttpStatusOutOfRange(status) => write!(
                formatter,
                "its http probe expects the status {status}, which is outside 100 to 599"
            ),
            Self::BadJsonPointer(pointer) => write!(
                formatter,
                "its http probe's JSON pointer {} is not empty and does not start with `/`, or holds a `~` that is not `~0` or `~1`",
                in_quotes(&pointer.as_str())
            ),
            Self::TooManyJsonExpectations => write!(
                formatter,
                "its http probe has more than {MOST_JSON_EXPECTATIONS} JSON expectations"
            ),
            Self::JsonStringTooLong(pointer) => write!(
                formatter,
                "its http probe expects the JSON field {pointer} to equal a string longer than {MOST_EXPECTED_STRING_BYTES} bytes", pointer = in_quotes(&pointer)
            ),
            Self::EmptyLogPattern => formatter.write_str("its log probe's pattern is empty"),
            Self::BadLogPattern { reason } => write!(
                formatter,
                "its log probe's pattern is not a regular expression: {reason}", reason = in_quotes(&reason)
            ),
            Self::EmptyProbeCommand => formatter.write_str("its probe's command is empty"),
            Self::ZeroProbeTime => formatter.write_str("its probe's period or timeout is zero"),
            Self::OneshotWithProbe => formatter.write_str("it is a oneshot with a probe"),
            Self::OneshotRestarts => {
                formatter.write_str("it is a oneshot with a restart policy other than `no`")
            }
            Self::OneshotWithPort => formatter.write_str("it is a oneshot that listens on a port"),
        }
    }
}
