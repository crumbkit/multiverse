//! Helpers for the tests of the run record and `sweep`: real processes that
//! the tests start and record. The `fakes` module holds a fake process table
//! and a fake Docker.

use std::io::{BufRead as _, BufReader};
use std::os::unix::process::CommandExt as _;
use std::process::{Command, Stdio};

use rustix::process::Signal;

use crate::name::{AppName, ProcessName, WorkspaceId};
use crate::record::process::{Processes, Start, System};
use crate::record::run::{HostProcess, PlanHash, RunRecord};

mod fakes;

pub(crate) use fakes::{FakeDocker, FakeProcesses, Unreachable};

/// Returns the workspace id of the tests.
pub(crate) fn workspace() -> WorkspaceId {
    "0b9f3c8e".parse().unwrap()
}

/// Returns the app name `name`.
pub(crate) fn app(name: &str) -> AppName {
    name.parse().unwrap()
}

/// Returns the process name `name`.
pub(crate) fn process(name: &str) -> ProcessName {
    name.parse().unwrap()
}

/// Returns an empty record of [`workspace`].
pub(crate) fn empty_record() -> RunRecord {
    RunRecord::new(workspace(), PlanHash::new([7; 32]))
}

/// Returns the recorded process `pid`, which leads its group and started
/// at `started_at_us` in no particular boot.
pub(crate) fn host_at(pid: u32, started_at_us: u64) -> HostProcess {
    HostProcess {
        pid,
        started_at_us,
        group: pid,
        boot_id: None,
    }
}

/// Reports whether a process has the pid `pid`.
pub(crate) fn alive(pid: u32) -> bool {
    !matches!(System.start_time(pid).unwrap(), Start::Absent)
}

/// A process that a test started in a group of its own. Dropping it kills
/// the group and reaps the process.
#[derive(Debug)]
pub(crate) struct Spawned {
    /// The child.
    #[expect(
        clippy::disallowed_types,
        reason = "own limit: dropping the value kills the child that the test started"
    )]
    child: std::process::Child,
    /// The lines that the script printed before the test went on.
    pub(crate) lines: Vec<String>,
}

impl Spawned {
    /// Starts `sh -c script` in a new process group, and waits until it
    /// prints `lines` lines, the last of which it prints once it is ready.
    pub(crate) fn shell_lines(script: &str, lines: usize) -> Self {
        Self::shell_in_group(script, lines, 0)
    }

    /// Starts `sh -c script` in the process group `group`, or in a new one
    /// when `group` is 0, and waits until it prints `lines` lines.
    pub(crate) fn shell_in_group(script: &str, lines: usize, group: u32) -> Self {
        #[expect(
            clippy::disallowed_methods,
            reason = "the test starts a real process for sweep to stop"
        )]
        let mut command = Command::new("/bin/sh");
        command
            .args(["-c", script])
            .process_group(i32::try_from(group).unwrap())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        #[expect(
            clippy::disallowed_methods,
            reason = "own limit: the test starts a real process for sweep to stop, and dropping the value kills it"
        )]
        let mut child = command.spawn().unwrap();
        let mut reader = BufReader::new(child.stdout.take().unwrap());
        let mut printed = Vec::new();
        for _ in 0..lines {
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            printed.push(line.trim().to_owned());
        }
        Self {
            child,
            lines: printed,
        }
    }

    /// Starts `sh -c script`, and waits until it prints one line.
    pub(crate) fn shell(script: &str) -> Self {
        Self::shell_lines(script, 1)
    }

    /// Starts a shell that prints a line and then sleeps for 30 seconds.
    pub(crate) fn sleeper() -> Self {
        Self::shell("echo ready; exec sleep 30")
    }

    /// Returns the process's pid.
    pub(crate) fn pid(&self) -> u32 {
        self.child.id()
    }

    /// Returns the process as phase records it.
    pub(crate) fn host(&self) -> HostProcess {
        recorded(self.pid(), self.pid())
    }

    /// Reports whether the process is still running. A process that
    /// `sweep` has reaped is no longer this test's child, and is not.
    pub(crate) fn running(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    /// Reports whether the process ends within two seconds, and reaps it
    /// when it does. A test asks this after phase found the process gone,
    /// because macOS stops listing a process that a signal ended a moment
    /// before its parent can reap it.
    pub(crate) fn ends_soon(&mut self) -> bool {
        let deadline = crate::clock::deadline_in(std::time::Duration::from_secs(2));
        while self.running() {
            if crate::clock::now() >= deadline {
                return false;
            }
            crate::clock::pause(crate::clock::POLL_INTERVAL);
        }
        true
    }

    /// Waits up to five seconds for the process, a member of `group`, to
    /// end, and leaves it unreaped, so that it stays in the group as a
    /// zombie.
    pub(crate) fn wait_for_end_unreaped(&self, group: u32) {
        let group = super::process::ProcessGroup::new(group).unwrap();
        let deadline = crate::clock::deadline_in(std::time::Duration::from_secs(5));
        while super::process::live_members(group)
            .unwrap()
            .iter()
            .any(|member| member.pid == self.pid())
        {
            assert!(
                crate::clock::now() < deadline,
                "the process {} did not end",
                self.pid()
            );
            crate::clock::pause(crate::clock::POLL_INTERVAL);
        }
    }

    /// Waits for the process to end and reaps it.
    pub(crate) fn wait_for_exit(&mut self) {
        self.child.wait().unwrap();
    }
}

impl Drop for Spawned {
    fn drop(&mut self) {
        let host = host_at(self.pid(), 0);
        let _ = System.signal(&host, Signal::KILL);
        let _ = self.child.wait();
    }
}

/// Returns the running process `pid` in the group `group`, as phase records
/// it.
pub(crate) fn recorded(pid: u32, group: u32) -> HostProcess {
    let Start::At(started_at_us) = System.start_time(pid).unwrap() else {
        panic!("the process {pid} has no start time");
    };
    HostProcess {
        pid,
        started_at_us,
        group,
        boot_id: System.boot_id().unwrap(),
    }
}

/// Writes `text` to the file at `path`, as a damaged or foreign record
/// would be.
pub(crate) fn write_file(path: &std::path::Path, text: &str) {
    #[expect(
        clippy::disallowed_methods,
        reason = "the test writes a record that phase did not write"
    )]
    std::fs::write(path, text).unwrap();
}
