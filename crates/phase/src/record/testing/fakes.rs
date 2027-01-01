//! The fake process table of the tests.

use std::cell::RefCell;
use std::collections::BTreeMap;

use rustix::process::Signal;

use crate::engine::host::{Holder, HostRunner, HostStop, HostStopping};
use crate::engine::keeper::{BeforeGo, Failed, Kept, Launch};
use crate::engine::probe::FollowedLog;
use crate::error::PhaseError;
use crate::record::process::{self, Identity, Processes, Start};
use crate::record::run::HostProcess;

/// A process of the fake process table.
#[derive(Clone, Debug)]
pub(crate) struct FakeProcess {
    /// What the table holds at its pid.
    pub(crate) start: Start,
    /// The signal that ends it, or `None` for a process that no signal
    /// ends. `KILL` ends a process that `TERM` ends.
    pub(crate) ends_on: Option<Signal>,
    /// For a group leader, whether it leaves members in its group when it
    /// ends, and the signal to the group that ends them, as in
    /// [`FakeProcesses::leaderless`].
    pub(crate) leaves: Option<Option<Signal>>,
}

/// A fake process table.
#[derive(Debug, Default)]
pub(crate) struct FakeProcesses {
    /// The processes by pid.
    pub(crate) processes: RefCell<BTreeMap<u32, FakeProcess>>,
    /// The id of the current boot.
    pub(crate) boot_id: Option<String>,
    /// Each pid that was signalled, with the signal, in order.
    pub(crate) signals: RefCell<Vec<(u32, Signal)>>,
    /// The groups whose leader has ended and that still have members, by
    /// id, with the signal that ends the members, or `None` when no signal
    /// does.
    pub(crate) leaderless: RefCell<BTreeMap<u32, Option<Signal>>>,
}

impl FakeProcesses {
    /// Adds the process `pid`, whose table entry is `start`, which `ends_on`
    /// ends.
    pub(crate) fn with(self, pid: u32, start: Start, ends_on: Option<Signal>) -> Self {
        self.processes.borrow_mut().insert(
            pid,
            FakeProcess {
                start,
                ends_on,
                leaves: None,
            },
        );
        self
    }

    /// Adds the group leader `pid`, as [`FakeProcesses::with`] does, which
    /// leaves members in its group when it ends, and `KILL` to the group
    /// ends them.
    pub(crate) fn with_leaving(self, pid: u32, start: Start, ends_on: Signal) -> Self {
        self.processes.borrow_mut().insert(
            pid,
            FakeProcess {
                start,
                ends_on: Some(ends_on),
                leaves: Some(Some(Signal::KILL)),
            },
        );
        self
    }

    /// Adds the group `group`, whose leader has ended and whose members
    /// `ends_on` ends.
    pub(crate) fn with_leaderless(self, group: u32, ends_on: Option<Signal>) -> Self {
        self.leaderless.borrow_mut().insert(group, ends_on);
        self
    }
}

impl Processes for FakeProcesses {
    fn start_time(&self, pid: u32) -> Result<Start, PhaseError> {
        Ok(self
            .processes
            .borrow()
            .get(&pid)
            .map_or(Start::Absent, |found| found.start))
    }

    fn boot_id(&self) -> Result<Option<String>, PhaseError> {
        Ok(self.boot_id.clone())
    }

    fn group_exists(&self, group: u32) -> bool {
        self.processes.borrow().contains_key(&group)
            || self.leaderless.borrow().contains_key(&group)
    }

    fn reap(&self, _pid: u32) {}

    fn signal(&self, host: &HostProcess, signal: Signal) -> Result<(), PhaseError> {
        self.signals.borrow_mut().push((host.pid, signal));
        let mut processes = self.processes.borrow_mut();
        let ends = processes.get(&host.pid).is_some_and(|found| {
            found.ends_on == Some(signal) || (signal == Signal::KILL && found.ends_on.is_some())
        });
        if ends && let Some(ended) = processes.remove(&host.pid) {
            if let Some(members) = ended.leaves {
                self.leaderless.borrow_mut().insert(host.pid, members);
            }
            return Ok(());
        }
        let mut leaderless = self.leaderless.borrow_mut();
        let members_end = leaderless
            .get(&host.group)
            .is_some_and(|ends_on| *ends_on == Some(signal));
        if host.group == host.pid && members_end {
            leaderless.remove(&host.group);
        }
        Ok(())
    }
}

/// The fake process table stops and identifies processes as the system
/// runner does, and starts, follows and finds nothing.
impl HostRunner for FakeProcesses {
    fn launch(&self, launch: &Launch<'_>, _before_go: BeforeGo<'_>) -> Result<Kept, Failed> {
        Err(PhaseError::KeeperUnstartable {
            app: launch.args.app().clone(),
            process: launch.args.process().clone(),
            reason: "the fake process table starts nothing".to_owned(),
        }
        .into())
    }

    fn begin_stop<'a>(
        &'a self,
        stop: HostStop<'a>,
        deadline: std::time::Instant,
    ) -> Result<Box<dyn HostStopping + 'a>, PhaseError> {
        process::begin_stop(self, stop, deadline)
    }

    fn identity(&self, host: &HostProcess) -> Result<Identity, PhaseError> {
        process::identify(self, host)
    }

    fn follow_log(&self, _: &std::path::Path, _: u64) -> Result<FollowedLog, PhaseError> {
        Err(PhaseError::ProcessTable {
            message: "the fake process table follows no log".to_owned(),
        })
    }

    fn port_in_use(&self, _port: u16) -> Result<bool, PhaseError> {
        Ok(false)
    }

    fn listener(&self, _group: u32, _port: u16) -> Result<Option<Holder>, PhaseError> {
        Ok(None)
    }
}
