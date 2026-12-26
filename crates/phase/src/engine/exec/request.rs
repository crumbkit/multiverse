//! What a caller asks `exec` to run, and with which streams.

use std::fmt;
use std::time::Instant;

use crate::name::{AppName, ProcessName, VariableName};

/// The command that [`Phase::exec`](crate::Phase::exec) runs, and the
/// process whose context it runs in.
#[derive(Debug)]
#[non_exhaustive]
pub struct ExecRequest {
    /// The app.
    pub app: AppName,
    /// The process of the app whose context the command runs in.
    pub process: ProcessName,
    /// The command's program and arguments, each a separate value that no
    /// shell reads.
    pub run: Vec<String>,
    /// The command's standard streams.
    pub io: ExecIo,
    /// The variables that the command receives beside the process's own,
    /// such as the thread counts that a job gets from a machine-wide
    /// scheduler. A variable that the process's plan already declares keeps
    /// its declared value. A value here is passed on `docker exec`'s command
    /// line for a container process, so it must hold no secret.
    pub variables: Vec<(VariableName, String)>,
    /// The time at which phase stops the command, with its process group
    /// or session, and reports it as [`ExecOutcome::TimedOut`], or `None`
    /// for a command that may run as long as it likes.
    ///
    /// [`ExecOutcome::TimedOut`]: crate::ExecOutcome::TimedOut
    pub deadline: Option<Instant>,
}

impl ExecRequest {
    /// Returns the request to run `run` in the context of `process` of
    /// `app`, with `io` as its streams.
    #[must_use]
    pub const fn new(app: AppName, process: ProcessName, run: Vec<String>, io: ExecIo) -> Self {
        Self {
            app,
            process,
            run,
            io,
            variables: Vec::new(),
            deadline: None,
        }
    }

    /// Returns the request with `variables` added to the command's
    /// environment, as [`ExecRequest::variables`] describes.
    #[must_use]
    pub fn with_variables(mut self, variables: Vec<(VariableName, String)>) -> Self {
        self.variables = variables;
        self
    }

    /// Returns the request with `deadline` as the time at which phase stops
    /// the command, as [`ExecRequest::deadline`] describes.
    #[must_use]
    pub const fn with_deadline(mut self, deadline: Instant) -> Self {
        self.deadline = Some(deadline);
        self
    }
}

/// The function that receives the copied output of an `exec`'s command,
/// as [`ExecIo::Copied`] describes.
pub type ExecOutput = Box<dyn Fn(&[u8]) + Send + Sync>;

/// The standard streams of an `exec`'s command.
#[non_exhaustive]
pub enum ExecIo {
    /// The command shares the caller's standard input, output and error.
    ///
    /// An unsandboxed host command, and the `docker exec` of a container
    /// command, run in the caller's process group when any of the caller's
    /// standard streams is a terminal, when `terminal` holds, or when the
    /// caller's session has a controlling terminal. When the
    /// caller runs in the foreground of that terminal, the command does
    /// too, so the terminal sends Ctrl-C and Ctrl-Z to the caller and the
    /// command alike, and the command may read the terminal. A container's
    /// `docker exec` passes them on. The caller should then catch `SIGINT`
    /// rather than ignore it, because a command inherits an ignored
    /// signal, and should not set the cancel flag from that handler,
    /// because the command has received the Ctrl-C itself. A cancel or the
    /// deadline then stops only the command's own process, so processes
    /// that it started may survive it.
    ///
    /// When none of the caller's standard streams is a terminal and the
    /// caller has no controlling terminal, such as a command whose caller
    /// runs under a service, an agent or a CI job, the command runs in a
    /// process group of its own, which [`exec_runs_in_own_group`] reports.
    /// A cancel or the deadline then ends the whole group, and so does the
    /// command's own exit: a process that it left running in its group is
    /// killed with `KILL` when it exits, with no `TERM` first, and
    /// [`ExecFinished::survivors`] reports that one was. No signal to the
    /// caller's process group reaches such a command, so the caller should
    /// set the cancel flag on `SIGINT`, `SIGHUP` and `SIGQUIT` as well as
    /// on `SIGTERM`.
    ///
    /// A sandboxed host command runs in a session of its own, which its
    /// launcher starts before it applies the sandbox, so the command has no
    /// controlling terminal and cannot push input into the caller's shell.
    /// The terminal's Ctrl-C then reaches only the caller, so the caller
    /// should set the cancel flag on `SIGINT`, and `exec` ends the process
    /// group that the session's leader leads. [`Phase::exec_sandboxed`] tells the
    /// caller which case applies. `exec` refuses a sandboxed host command
    /// with [`PhaseError::ExecNeedsTerminal`] when `terminal` holds, or
    /// when any of the caller's standard input, output and error is a
    /// terminal, which `exec` checks itself. A sandboxed command that
    /// inherited the terminal could read what the user types into it, and
    /// one that runs without it would not get the terminal it expects.
    ///
    /// A command that the cancel flag kills may leave the terminal in the
    /// raw mode that it set, which the caller can reset.
    ///
    /// [`Phase::exec_sandboxed`]: crate::Phase::exec_sandboxed
    /// [`exec_runs_in_own_group`]: crate::exec_runs_in_own_group
    /// [`ExecFinished::survivors`]: crate::ExecFinished::survivors
    /// [`PhaseError::ExecNeedsTerminal`]: crate::PhaseError::ExecNeedsTerminal
    Inherit {
        /// Whether the caller's standard input is a terminal. A container
        /// command then runs with a terminal of its own, through `docker
        /// exec --tty`, and a sandboxed host command is refused. The host
        /// program knows this. phase reads no standard stream, and checks
        /// only whether each is a terminal.
        terminal: bool,
    },
    /// The command reads the null device, and phase sends both of its
    /// output streams to `output`, from a pipe each, so no terminal reaches
    /// the command. It runs in a process group of its own, which no
    /// terminal signals, or a sandboxed host command in a session of its
    /// own. A cancel, the deadline and the command's own exit end the whole
    /// group.
    ///
    /// phase gives `output` whole lines, one or more at a time, so a line
    /// of standard output never splits a line of standard error. A line
    /// that grows past 64 KiB without its end is given in parts. Each
    /// stream's last line without an end is given with an end added, once
    /// the command has ended. A line of standard output and a line of standard error can
    /// reach `output` in another order than the command wrote them, because
    /// each stream has a pipe of its own. phase calls `output` from one
    /// thread at a time.
    Copied {
        /// The function that receives the command's output.
        output: ExecOutput,
    },
}

impl ExecIo {
    /// Returns streams that send the command's output to `output`, as
    /// [`ExecIo::Copied`] describes.
    #[must_use]
    pub fn copied(output: impl Fn(&[u8]) + Send + Sync + 'static) -> Self {
        Self::Copied {
            output: Box::new(output),
        }
    }
}

impl fmt::Debug for ExecIo {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Inherit { terminal } => formatter
                .debug_struct("Inherit")
                .field("terminal", terminal)
                .finish(),
            Self::Copied { .. } => formatter.debug_struct("Copied").finish_non_exhaustive(),
        }
    }
}
