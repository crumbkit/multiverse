//! The request for a process's log, and the lines and notes that a reader of
//! the log receives.

use std::ops::ControlFlow;
use std::time::Duration;

use crate::cancel::Cancel;
use crate::name::{AppName, ProcessName};

/// Which log `logs` reads, and how.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct LogRequest {
    /// The app.
    pub app: AppName,
    /// The app's process.
    pub process: ProcessName,
    /// Whether `logs` keeps passing new lines after the existing ones, until
    /// the sink breaks.
    pub follow: bool,
    /// How far back the log starts, or `None` for the whole log.
    pub since: Option<Duration>,
    /// How many of the log's last lines `logs` passes before it follows,
    /// or `None` for every line from the log's start. Every line asked for
    /// is passed, however long the log is, unless the sink's
    /// [`LineSink::room`] has no room for them all. A host process's unfinished last
    /// line counts as one of them, and a follow, even one with `lines` set
    /// to 0, passes it once it is finished. A line longer than
    /// [`MOST_FOLLOW_BYTES`](crate::host::MOST_FOLLOW_BYTES) is passed in
    /// parts, each as soon as it is read.
    pub lines: Option<usize>,
    /// The flag that stops the read, or `None` for a read that only the
    /// sink ends. Once it is set, a host process's follow stops at its next
    /// read of the log, and a container's `docker logs` is stopped with
    /// every process that it started, and `logs` then returns.
    pub cancel: Option<Cancel>,
}

impl LogRequest {
    /// Returns the request for the whole log of `process` of `app`, without
    /// following it.
    #[must_use]
    pub const fn new(app: AppName, process: ProcessName) -> Self {
        Self {
            app,
            process,
            follow: false,
            since: None,
            lines: None,
            cancel: None,
        }
    }
}

/// Receives the lines of a log, one at a time.
pub trait LineSink {
    /// Receives one line. Returning [`ControlFlow::Break`] ends the read,
    /// which is how a caller stops following a log.
    fn line(&mut self, line: &LogLine<'_>) -> ControlFlow<()>;

    /// Returns the most that the last lines of a host process's log may cost
    /// in all, as [`LineSink::cost`] counts, or `None` for no limit. When the
    /// request's last lines cost more, the sink receives
    /// [`LogNote::Shortened`] and then only the newest of them that fit, and
    /// always the last one. A container's lines and the lines of a follow
    /// are not counted.
    fn room(&self) -> Option<usize> {
        None
    }

    /// Returns what `line` takes of the sink's [`LineSink::room`], which is
    /// at least the length of its text and one more. A sink that does not
    /// override it counts exactly that.
    fn cost(&self, line: &LogLine<'_>) -> usize {
        line.text.len() + 1
    }

    /// Receives a note about the log that is not a line of it, such as
    /// that its container is gone. A sink that does not override it
    /// ignores notes.
    fn note(&mut self, _note: LogNote) {}
}

/// Something that [`crate::Phase::logs`] tells a [`LineSink`] besides the
/// log's lines, which says why the log passed no lines or fewer than the
/// request asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum LogNote {
    /// The run record names a container that docker no longer has, such
    /// as one that someone removed by hand, so the container has no log.
    ContainerGone,
    /// The run record names the container before docker created it, so it
    /// has no log yet.
    NotStarted,
    /// phase stopped and removed the container, so its log is gone.
    Stopped,
    /// The run record names the container by a service name or container
    /// id that phase cannot use, so phase did not ask docker for its log.
    EntryUnusable,
    /// Something emptied a host process's log while phase read its last
    /// lines, so it passed only those that it had read by then.
    Emptied,
    /// The last lines of a host process's log cost more than the sink's
    /// [`LineSink::room`], so phase passes only the newest of them.
    Shortened,
}

impl LogNote {
    /// Returns what the note says, as a sentence without a final stop.
    #[must_use]
    pub const fn message(self) -> &'static str {
        match self {
            Self::ContainerGone => {
                "docker no longer has the container that the run record names, so it has no log"
            }
            Self::NotStarted => "the container has not started yet, so it has no log",
            Self::Stopped => "phase stopped and removed the container, so its log is gone",
            Self::EntryUnusable => {
                "the run record names the container by a name or id that phase cannot use, so phase read no log"
            }
            Self::Emptied => {
                "the log was emptied while phase read it, so some of its last lines are missing"
            }
            Self::Shortened => {
                "the last lines asked for take more room than there is, so only the newest of them follow"
            }
        }
    }
}

impl std::fmt::Display for LogNote {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.message())
    }
}

/// One line of a process's log, without its line ending.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct LogLine<'a> {
    /// The stream the process wrote the line to, or `None` when the log
    /// does not say, as a host process's log file, which receives both
    /// streams, does not.
    pub stream: Option<LogStream>,
    /// The line's text.
    pub text: &'a str,
}

impl<'a> LogLine<'a> {
    /// Returns the line `text` that the process wrote to `stream`.
    #[must_use]
    pub const fn new(stream: LogStream, text: &'a str) -> Self {
        Self {
            stream: Some(stream),
            text,
        }
    }

    /// Returns the line `text` of a log that does not say which stream the
    /// process wrote it to.
    #[must_use]
    pub const fn merged(text: &'a str) -> Self {
        Self { stream: None, text }
    }
}

/// The stream a process wrote a log line to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LogStream {
    /// Standard output.
    Stdout,
    /// Standard error.
    Stderr,
}
