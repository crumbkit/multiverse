//! Reading what docker said when a command failed: what a finished command
//! printed, the line that is Docker's own error, and the failure of a
//! command that could not start or did not finish.

use std::ffi::OsStr;
use std::io;
use std::process::ExitStatus;
use std::time::Duration;

use crumbkit_process::RunError;

use super::{DOCKER, check_with};
use crate::engine::container::ContainerError as Error;
use crate::engine::container::objects::DOCKER_ERROR_PREFIXES;

/// Returns the failure of `operation` when `docker` could not start:
/// [`Error::Missing`] when no `docker` program is on `PATH`.
pub(super) fn start_failure(operation: &'static str, source: io::Error) -> Error {
    if source.kind() == io::ErrorKind::NotFound {
        Error::Missing { source }
    } else {
        Error::unexpected(operation, None, source.to_string())
    }
}

/// Returns the cause of a run that crumbkit-process could not follow to its
/// end, as text.
pub(super) fn run_cause(error: &RunError) -> String {
    match error {
        RunError::Start(cause) | RunError::Run(cause) => cause.to_string(),
        other => other.to_string(),
    }
}

/// What a finished docker command printed and how it exited.
pub(in crate::engine::container) struct Finished {
    /// The command's exit status.
    pub(in crate::engine::container) status: ExitStatus,
    /// The kept bytes of standard output, as text.
    pub(in crate::engine::container) stdout: String,
    /// The kept bytes of standard error, as text.
    pub(in crate::engine::container) stderr: String,
}

impl Finished {
    /// Returns standard output when the command succeeded, or the failure
    /// of `operation` on the object `container`.
    pub(in crate::engine::container) fn ok(
        self,
        operation: &'static str,
        container: Option<&str>,
    ) -> Result<String, Error> {
        if self.status.success() {
            Ok(self.stdout)
        } else {
            Err(Error::failed(operation, container, message(&self.stderr))
                .with_docker_line(docker_line(&self.stderr)))
        }
    }

    /// Reports whether docker's daemon answered that the object does not
    /// exist. Only the daemon's own answers count: a line that starts with
    /// `Error response from daemon:` and says `No such container`, `No
    /// such volume`, `No such object` or `network <name> not found`, or the
    /// `no such object` line that `docker inspect` prints after the daemon
    /// answered for every kind of object. Any other failure, such as an
    /// unknown context or a daemon that does not answer, is no answer
    /// about the object, so it never counts as missing.
    pub(in crate::engine::container) fn missing(&self) -> bool {
        !self.status.success() && self.stderr.lines().any(says_missing)
    }

    /// Returns standard output when the command succeeded. When it failed,
    /// it checks whether the daemon answers, and returns the failure of
    /// `operation` on `container`.
    pub(in crate::engine::container) fn checked(
        self,
        operation: &'static str,
        container: Option<&str>,
    ) -> Result<String, Error> {
        self.checked_with(DOCKER.as_ref(), operation, container)
    }

    /// Returns standard output when the command succeeded. When it failed,
    /// it checks whether the daemon of `program` answers, and returns the
    /// failure of `operation` on `container`.
    pub(in crate::engine::container) fn checked_with(
        self,
        program: &OsStr,
        operation: &'static str,
        container: Option<&str>,
    ) -> Result<String, Error> {
        if !self.status.success() {
            check_with(program)?;
        }
        self.ok(operation, container)
    }
}

/// The start of every answer that docker's daemon sends back as an error.
pub(in crate::engine::container) const DAEMON_ANSWER: &str = "Error response from daemon:";

/// Reports whether `line` of docker's standard error is the daemon's
/// answer that an object does not exist, as [`Finished::missing`]
/// describes.
pub(in crate::engine::container) fn says_missing(line: &str) -> bool {
    let line = line.trim();
    if let Some(answer) = line.strip_prefix(DAEMON_ANSWER) {
        let answer = answer.trim();
        return [
            "No such container",
            "No such image",
            "No such volume",
            "no such volume",
            "No such object",
        ]
        .iter()
        .any(|said| answer.contains(said))
            || (answer.starts_with("network ") && answer.ends_with(" not found"));
    }
    let line = line.to_ascii_lowercase();
    line.starts_with("error: no such object:") || line.starts_with("error: no such image:")
}

/// Returns the line of docker's standard error that says what failed: the
/// first line that starts with `docker:` or `Error`, which is where docker
/// puts its own message, and otherwise the last line that is not empty. It
/// keeps the line to [`crate::MOST_DOCKER_MESSAGE_BYTES`] bytes.
pub(crate) fn message(stderr: &str) -> String {
    let mut lines = stderr
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty());
    lines
        .clone()
        .find(|line| line.starts_with("docker:") || line.starts_with("Error"))
        .or_else(|| lines.next_back())
        .map(crate::record::docker::said)
        .unwrap_or_default()
}

/// The starts of the lines that the docker client prints for its own
/// errors, beyond [`DOCKER_ERROR_PREFIXES`]. Docker 29 prints `failed to
/// connect to the docker API at` where older clients print `Cannot connect
/// to the Docker daemon`.
const CLIENT_ERROR_PREFIXES: [&str; 1] = ["failed to connect to the docker API at"];

/// Reports whether `line`, as docker printed it, starts with one of
/// Docker's own error forms: [`DOCKER_ERROR_PREFIXES`] or
/// [`CLIENT_ERROR_PREFIXES`]. A line that starts with only `Error:`,
/// `docker:` or white space is not one of them, because containers print
/// such lines too.
fn is_docker_form(line: &str) -> bool {
    DOCKER_ERROR_PREFIXES
        .iter()
        .chain(CLIENT_ERROR_PREFIXES.iter())
        .any(|prefix| line.starts_with(prefix))
}

/// Returns Docker's own error line from `stderr`, the standard error of a
/// docker command other than `docker compose up` and `docker logs`: its
/// last line that is not empty, and only when every line that is not
/// empty is in one of Docker's own forms, as [`is_docker_form`] says.
///
/// The commands that reach it print only Docker's own lines on standard
/// error. A `docker exec` into a container never reaches it: phase runs
/// the secret scripts through [`secret_exec`], which discards what they
/// print, and a probe's command, whose output goes to `/dev/null`. The rule
/// that every line must be in Docker's forms keeps a line that some other
/// program wrote from becoming Docker's line all the same.
///
/// [`secret_exec`]: super::secret_exec
pub(in crate::engine::container) fn docker_line(stderr: &str) -> Option<String> {
    let mut lines = stderr.lines().filter(|line| !line.trim().is_empty());
    if !lines.clone().all(is_docker_form) {
        return None;
    }
    lines.next_back().map(|line| line.trim_end().to_owned())
}

/// Returns Docker's own error line from `stderr`, the standard error of a
/// `docker compose up --detach`: its last line that is not empty, and only
/// when that line is in one of Docker's own forms, as [`is_docker_form`]
/// says. Compose prints its progress lines first, such as ` Container
/// phase-web-1 Starting`, and Docker's error last. A detached `compose up`
/// does not pass on what a container writes.
pub(in crate::engine::container) fn compose_docker_line(stderr: &str) -> Option<String> {
    stderr
        .lines()
        .rfind(|line| !line.trim().is_empty())
        .filter(|line| is_docker_form(line))
        .map(|line| line.trim_end().to_owned())
}

/// Returns the failure of a [`run_full`] that crumbkit-process could not
/// run: the start failure when `docker` could not start, and otherwise the
/// timed-out failure, which a failed wait has always given, because the
/// run killed and reaped `docker` and its end is unknown.
///
/// [`run_full`]: super::run_full
pub(super) fn run_failure(operation: &'static str, deadline: Duration, error: RunError) -> Error {
    match error {
        RunError::Start(source) => start_failure(operation, source),
        RunError::Run(_) => timed_out(operation, deadline),
        _ => timed_out(operation, deadline),
    }
}

/// Returns the failure of a [`run_full`] whose `docker` did not finish
/// within `deadline`.
///
/// [`run_full`]: super::run_full
pub(super) fn timed_out(operation: &'static str, deadline: Duration) -> Error {
    Error::timed_out(
        operation,
        format!(
            "docker did not finish within {} seconds, so mxv stopped it",
            deadline.as_secs()
        ),
    )
}
