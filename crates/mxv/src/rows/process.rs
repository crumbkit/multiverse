//! The row of a unit in `up`, `down` and `status`, of a line of its log and
//! of a port that it holds.

use crumbkit::{Children, Line, Row};
use multiverse::{Kind, ProcessNote, ProcessState, ProcessStatus};
use schemars::JsonSchema;
use serde::Serialize;

/// One unit of a workspace, as `up`, `down`, `restart`
/// and `status` print it.
#[derive(Debug, Serialize, JsonSchema)]
pub(crate) struct ProcessRow {
    /// The unit's name in the manifest.
    pub(super) name: String,
    /// `process` or `container`.
    pub(super) kind: KindName,
    /// `running`, `exited` when it ended on its own or something other
    /// than `mxv down` stopped it, `created` for a container that docker
    /// created and did not start, `stopped`, `starting` while it is not
    /// ready yet, `stopping`, `restarting` while docker restarts a
    /// container, or `unknown` when mxv cannot tell.
    pub(super) state: StateName,
    /// Whether the unit has been ready since it last started: true
    /// once its readiness check passed, or once a unit without one
    /// outlasted its start grace, and false while it runs and has not,
    /// such as after its keeper or docker restarted it. It is null when it
    /// does not run.
    pub(super) ready: Option<bool>,
    /// The process id, which is also its process group's id, while a
    /// process runs, and null for a container.
    pub(super) pid: Option<u32>,
    /// The exit code of an exited unit, or null when a signal ended it
    /// or it has not exited. A container's code is the one docker reports,
    /// such as 137 for a container that SIGKILL ended.
    pub(super) code: Option<i32>,
    /// The number of the signal that ended an exited unit, such as 15
    /// for SIGTERM, or null.
    pub(super) signal: Option<i32>,
    /// Why mxv cannot tell the state of an `unknown` unit, or why it
    /// does not know the exit code of an exited unit, or null when it
    /// knows.
    pub(super) reason: Option<String>,
    /// The ports that a process receives, as `VARIABLE=port`, or that a
    /// container publishes, as `port-name=port`.
    pub(super) ports: Vec<String>,
    /// The unit's log file, which `mxv logs` prints, or null for a
    /// container, whose output docker keeps and `mxv logs` also prints.
    pub(super) log: Option<String>,
    /// Whether phase runs a host process under its sandbox, as phase
    /// describes it: `seatbelt (partial: <what it leaves open>)` on macOS,
    /// or `unsandboxed (<reason>)`, such as `unsandboxed (its app declares
    /// no permissions)` for a process whose manifest has no `permissions`
    /// table. It is null for a container and for a process that phase
    /// does not run.
    pub(super) sandbox: Option<String>,
    /// What `up` and `restart` found about the unit beside its state:
    /// a warning when the unit's running container still has its
    /// earlier secret files, because `up` could not rewrite them, an info
    /// line when `up` rewrote them, an info line when `up` restarted a
    /// running host process because its part of the plan or a value it
    /// uses changed, a
    /// warning for each secret variable that could not be read and that
    /// the unit started without, a warning on a unit that did not
    /// start because a unit it depends on lacks a secret, and a warning
    /// of `up` on `mxv-postgres` while an extension that a service names
    /// is installed in a version with a known fault. Every other command
    /// prints none.
    pub(super) notes: Vec<NoteRow>,
}

/// Something that `up` or `restart` found about a unit, as its row
/// prints it.
#[derive(Debug, Serialize, JsonSchema)]
pub(crate) struct NoteRow {
    /// `warning` when something did not happen as asked, or `info`.
    level: NoteLevel,
    /// phase's sentence, which names the unit and holds no value.
    message: String,
}

/// How much a note matters.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub(crate) enum NoteLevel {
    /// Something did not happen as asked, such as a rewrite of secret
    /// files that failed.
    Warning,
    /// Something happened that the person may want to know, such as a
    /// rewrite of secret files.
    Info,
}

impl From<&ProcessNote> for NoteRow {
    fn from(note: &ProcessNote) -> Self {
        Self {
            level: if note.is_warning() {
                NoteLevel::Warning
            } else {
                NoteLevel::Info
            },
            message: note.message().to_owned(),
        }
    }
}

/// Whether a row is a process or a container.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub(crate) enum KindName {
    /// A process that mxv starts on the host.
    Process,
    /// A container that mxv runs with docker.
    #[expect(dead_code, reason = "kept for released CLI JSON schema compatibility")]
    Container,
}

/// The state of a unit, as a row prints it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub(crate) enum StateName {
    /// The unit runs.
    Running,
    /// The unit ended.
    Exited,
    /// docker created the container and did not start it.
    #[expect(dead_code, reason = "kept for released CLI JSON schema compatibility")]
    Created,
    /// The unit is not started.
    Stopped,
    /// The unit started and is not ready yet.
    Starting,
    /// The unit is stopping.
    Stopping,
    /// docker is restarting the container.
    Restarting,
    /// mxv cannot tell the unit's state.
    Unknown,
}

impl ProcessRow {
    /// Returns the state as the word that a row prints, such as `running`.
    pub(crate) const fn state_text(&self) -> &'static str {
        self.state.as_str()
    }
}

impl StateName {
    /// Returns the word that a row prints for the state.
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Exited => "exited",
            Self::Created => "created",
            Self::Stopped => "stopped",
            Self::Starting => "starting",
            Self::Stopping => "stopping",
            Self::Restarting => "restarting",
            Self::Unknown => "unknown",
        }
    }
}

impl ProcessRow {
    /// An exited unit reports a problem unless it exited with code 0.
    pub(crate) fn is_problem(&self) -> bool {
        self.state == StateName::Exited && self.code != Some(0)
    }

    /// Returns the state with what ended the unit, such as `exited with 1`,
    /// or `running, not ready` for a unit that runs and is not ready.
    pub(super) fn state_and_end(&self) -> String {
        match (self.state, self.code, self.signal) {
            (StateName::Exited, Some(code), _) => format!("exited with {code}"),
            (StateName::Exited, None, Some(signal)) => format!("ended by signal {signal}"),
            (StateName::Running, _, _) if self.ready == Some(false) => {
                "running, not ready".to_owned()
            }
            (state, _, _) => state.as_str().to_owned(),
        }
    }

    /// Returns the line that says why mxv cannot tell the state or the exit
    /// code, or `None` when it can.
    pub(super) fn reason_line(&self) -> Option<String> {
        self.reason
            .as_ref()
            .map(|reason| format!("reason: {reason}"))
    }

    /// Returns one line for each note, which starts with `warning:` or
    /// `info:`.
    pub(crate) fn child_lines(&self) -> Vec<String> {
        self.notes
            .iter()
            .map(|note| match note.level {
                NoteLevel::Warning => format!("warning: {}", note.message),
                NoteLevel::Info => format!("info: {}", note.message),
            })
            .collect()
    }
}

impl Row for ProcessRow {
    const COLUMNS: &'static [&'static str] = &[
        "name", "kind", "state", "ready", "pid", "code", "signal", "reason", "ports", "sandbox",
    ];
    const LONG_COLUMNS: &'static [&'static str] = &["log"];
    const PROBLEM: Option<crumbkit::Problem<Self>> =
        Some(crumbkit::Problem::by("state", Self::is_problem));
    const CHILDREN: Option<Children<Self>> = Some(
        Children::field("notes")
            .lines(Self::child_lines)
            .help(
                "one indented line under a unit for each note of `up` or `restart`, which starts with `warning:` or `info:`.",
            ),
    );
    // A person copies the name into `mxv logs`.
    const UNCUT_COLUMNS: &'static [&'static str] = &["name"];
}

impl From<&ProcessStatus> for ProcessRow {
    fn from(status: &ProcessStatus) -> Self {
        let (state, pid, code, signal, reason) = match status.state {
            ProcessState::Running { pid } => (StateName::Running, pid, None, None, None),
            ProcessState::Exited {
                code,
                signal,
                reason,
            } => (
                StateName::Exited,
                None,
                code,
                signal,
                reason.map(|reason| reason.describe()),
            ),
            ProcessState::Stopped => (StateName::Stopped, None, None, None, None),
            ProcessState::Starting { pid } => (StateName::Starting, pid, None, None, None),
            ProcessState::Stopping { pid } => (StateName::Stopping, pid, None, None, None),
            ProcessState::Restarting => (StateName::Restarting, None, None, None, None),
            ProcessState::Unknown { reason } => {
                (StateName::Unknown, None, None, None, Some(reason))
            }
        };
        Self {
            name: status.name.clone(),
            kind: match status.kind {
                Kind::Process => KindName::Process,
            },
            state,
            ready: status.ready,
            pid,
            code,
            signal,
            reason: reason.map(str::to_owned),
            ports: status
                .ports
                .iter()
                .map(|(variable, number)| format!("{variable}={number}"))
                .collect(),
            log: status.log.as_ref().map(|log| log.display().to_string()),
            sandbox: status.sandbox.clone(),
            notes: status.notes.iter().map(NoteRow::from).collect(),
        }
    }
}

/// One line of a unit's log, as `mxv logs` prints it.
#[derive(Debug, Serialize, JsonSchema)]
pub(crate) struct LogLine {
    /// The line's text, without its line feed.
    line: String,
}

impl LogLine {
    /// Returns the log line `line`.
    pub(crate) const fn new(line: String) -> Self {
        Self { line }
    }
}

impl LogLine {
    /// Returns the line's text.
    #[expect(
        clippy::unnecessary_wraps,
        reason = "Line takes a function that returns an Option"
    )]
    fn text_line(&self) -> Option<String> {
        Some(self.line.clone())
    }
}

impl Row for LogLine {
    const COLUMNS: &'static [&'static str] = &["line"];
    const LINE: Option<Line<Self>> = Some(Line::new("<LINE>", Self::text_line));
}

/// One named port of a workspace and the host port that it holds, as
/// `mxv ports reset` prints it.
#[derive(Debug, Serialize, JsonSchema, Row)]
pub(crate) struct PortRow {
    /// The port's name in the manifest.
    // A person copies the name into the next command.
    #[row(column, uncut)]
    name: String,
    /// The host port that the workspace holds for it.
    #[row(column)]
    port: u16,
}

impl PortRow {
    /// Returns the row of the port `name` and its host port `port`.
    pub(crate) const fn new(name: String, port: u16) -> Self {
        Self { name, port }
    }
}
