//! Finds and signals a host process that the run record names. A recorded
//! process is the process with its pid whose start time equals the
//! recorded one, so a pid that the system gave to another process is never
//! mistaken for it.
//!
//! This module signals process groups and processes for `sweep` and for
//! mxv, and its `stop` module orders the signals of a stop. The calls into
//! libproc are in the `darwin` module. Beside that module, only phase's
//! `sandbox::launch` and mxv's `admission` hold unsafe code in shipped code.

use std::io;

use rustix::process::{Pid, Signal};

use crate::error::PhaseError;
use crate::record::run::HostProcess;

#[cfg(target_os = "macos")]
pub(crate) mod darwin;
mod error;
mod id;
mod members;
mod start_time;
mod stop;
mod table;

pub use error::ProcessError;
#[cfg(target_os = "macos")]
pub(crate) use error::darwin_error;
use id::checked;
pub use id::{BadProcessId, ProcessGroup, ProcessId};
pub use members::{Member, group_exists, live_members};
#[cfg(test)]
pub(crate) use members::{bsd_info_member, stat_member};
#[cfg(any(target_os = "linux", test))]
pub(crate) use start_time::stat_field;
#[cfg(target_os = "linux")]
pub(crate) use start_time::{ProcRead, read_proc};
pub use start_time::{RawStart, raw_start, started_at};
pub(crate) use start_time::{Start, child_start_time, start_time, started_at_ms};
#[cfg(test)]
pub(crate) use start_time::{
    bsd_info_since, bsd_info_start, stat_start_ticks, ticks_to_micros, uptime,
};
#[cfg(any(target_os = "macos", test))]
pub(crate) use start_time::{read_i32, read_u64};
pub(crate) use stop::begin_stop;
pub use table::{TableEntry, process_table};
#[cfg(test)]
pub(crate) use table::{bsd_info_entry, stat_entry, status_resident, task_resident, vnode_dir};

/// Sends `signal` to the process group `group`.
///
/// # Errors
///
/// Returns the failure of `kill(2)`, such as ESRCH when the group is gone.
pub fn signal_group(group: ProcessGroup, signal: Signal) -> io::Result<()> {
    rustix::process::kill_process_group(group.0, signal).map_err(io::Error::from)
}

/// Reaps `pid` when it is an ended child of this process, because an
/// unreaped child keeps its pid and stays a member of its group. A pid
/// that is not this process's child is left alone.
///
/// A caller that holds a [`std::process::Child`] for the same pid loses its
/// exit status to this call: the child's own `wait` then fails with ECHILD.
pub fn reap(pid: ProcessId) {
    let _ = rustix::process::waitpid(Some(pid.0), rustix::process::WaitOptions::NOHANG);
}

/// The calls that `sweep` makes on the process table, behind a trait so
/// that tests can supply processes that a real system cannot, such as one
/// that survives `KILL`. [`System`] is the real one.
pub(crate) trait Processes {
    /// Returns what the process table holds at `pid`, as [`fn@start_time`]
    /// says.
    ///
    /// # Errors
    ///
    /// Returns [`PhaseError::ProcessTable`] when the table cannot be read.
    fn start_time(&self, pid: u32) -> Result<Start, PhaseError>;

    /// Returns the id of the current boot on Linux, or `None` on a system
    /// whose start times do not depend on the boot.
    ///
    /// # Errors
    ///
    /// Returns [`PhaseError::ProcessTable`] when the id cannot be read.
    fn boot_id(&self) -> Result<Option<String>, PhaseError>;

    /// Reports whether the process group `group` still has a member. A
    /// group that phase may not signal still exists.
    fn group_exists(&self, group: u32) -> bool;

    /// Reaps `pid` when it is an ended child of this process, because an
    /// unreaped child keeps its pid and stays a member of its group. A pid
    /// that is not this process's child is left alone.
    fn reap(&self, pid: u32);

    /// Sends `signal` to the recorded process `host`: to its group when it
    /// leads its group, and to the process alone otherwise, so phase never
    /// signals a group that it did not create. A process that has already
    /// gone is no failure.
    ///
    /// # Errors
    ///
    /// Returns [`PhaseError::ProcessTable`] when the signal cannot be sent
    /// for another reason, such as EPERM.
    fn signal(&self, host: &HostProcess, signal: Signal) -> Result<(), PhaseError>;
}

/// The process table of this machine.
#[derive(Clone, Copy, Debug)]
pub(crate) struct System;

impl Processes for System {
    fn start_time(&self, pid: u32) -> Result<Start, PhaseError> {
        start_time(pid)
    }

    fn boot_id(&self) -> Result<Option<String>, PhaseError> {
        boot_id()
    }

    fn group_exists(&self, group: u32) -> bool {
        ProcessGroup::new(group).is_ok_and(group_exists)
    }

    fn reap(&self, pid: u32) {
        if let Ok(pid) = ProcessId::new(pid) {
            reap(pid);
        }
    }

    fn signal(&self, host: &HostProcess, signal: Signal) -> Result<(), PhaseError> {
        let process = checked(host.pid).map_err(|refused| PhaseError::ProcessTable {
            message: refused.to_string(),
        })?;
        // A group keeps its id while it has a member. Between sweep's check
        // and this signal, the id can name another group only if every
        // member ended and a new process took the id in that time.
        let sent = if host.group == host.pid {
            rustix::process::kill_process_group(process, signal)
        } else {
            signal_process(process, host, signal)
        };
        match sent {
            Ok(()) => Ok(()),
            Err(error) if error == rustix::io::Errno::SRCH => Ok(()),
            // macOS refuses a signal to a group whose members have all
            // ended and wait to be reaped, with EPERM. Nothing in such a
            // group runs, so the signal has nothing left to do.
            Err(error)
                if error == rustix::io::Errno::PERM
                    && host.group == host.pid
                    && ProcessGroup::new(host.group)
                        .ok()
                        .and_then(live_members)
                        .is_some_and(|members| members.is_empty()) =>
            {
                Ok(())
            }
            Err(error) => Err(PhaseError::ProcessTable {
                message: format!(
                    "cannot send {signal:?} to the process {}: {error}",
                    host.pid
                ),
            }),
        }
    }
}

/// Sends `signal` to `process` alone. On Linux it opens a pidfd, checks the
/// start time again through the open pidfd's process, and signals the
/// pidfd, so a pid that the system reuses after the check is never
/// signalled. A Linux kernel older than 5.3 has no `pidfd_open` and fails
/// it with ENOSYS, and there `kill(2)` signals the pid after the check.
/// Elsewhere `kill(2)` signals the pid. There, if the recorded
/// process ends and the system gives its pid to a new process between
/// sweep's check and the signal, the new process receives the signal. The
/// system hands out pids in order, so that needs the pid numbers to wrap
/// around within that time.
#[cfg(target_os = "linux")]
fn signal_process(process: Pid, host: &HostProcess, signal: Signal) -> rustix::io::Result<()> {
    let pidfd = match rustix::process::pidfd_open(process, rustix::process::PidfdFlags::empty()) {
        Ok(pidfd) => Some(pidfd),
        Err(rustix::io::Errno::NOSYS) => None,
        Err(error) => return Err(error),
    };
    match start_time(host.pid) {
        Ok(Start::At(started)) if started == host.started_at_us => match pidfd {
            Some(pidfd) => rustix::process::pidfd_send_signal(&pidfd, signal),
            None => rustix::process::kill_process(process, signal),
        },
        _ => Err(rustix::io::Errno::SRCH),
    }
}

/// Sends `signal` to `process` alone, as the Linux version says.
#[cfg(not(target_os = "linux"))]
fn signal_process(process: Pid, _host: &HostProcess, signal: Signal) -> rustix::io::Result<()> {
    rustix::process::kill_process(process, signal)
}

/// Returns the id of the current boot from
/// `/proc/sys/kernel/random/boot_id`, which changes at every boot, so a
/// start time since boot from an earlier boot is never matched.
#[cfg(target_os = "linux")]
fn boot_id() -> Result<Option<String>, PhaseError> {
    use std::io::Read as _;

    let path = "/proc/sys/kernel/random/boot_id";
    let mut text = String::new();
    crate::record::store::open(path)
        .and_then(|file| file.take(128).read_to_string(&mut text))
        .map_err(|error| PhaseError::ProcessTable {
            message: format!("cannot read {path}: {error}"),
        })?;
    Ok(Some(text.trim().to_owned()))
}

/// Returns `None`: macOS gives start times since the epoch, which do not
/// depend on the boot.
#[cfg(not(target_os = "linux"))]
#[expect(
    clippy::unnecessary_wraps,
    reason = "the Linux version of boot_id can fail, and both share one signature"
)]
const fn boot_id() -> Result<Option<String>, PhaseError> {
    Ok(None)
}

/// What a recorded host process is now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Identity {
    /// The recorded process, or a member of its group, is running.
    Ours,
    /// Another process has the pid.
    Reused,
    /// phase may not read the process that has the pid, so it cannot tell
    /// whether it is the recorded one.
    Unknown,
    /// The recorded process led its group and has gone, and a group with
    /// its id still has a live member. That group may be the one phase
    /// started, or a stranger's: another program may have taken the free
    /// pid and made it the leader of a new group with `setsid`. phase
    /// treats it as its own only when something proves it, such as its own
    /// keeper still running, or an earlier look in the same stop that found
    /// the leader.
    LeaderGone,
    /// Nothing of the recorded process is left.
    Gone,
}

/// Returns what the recorded process `host` is now, as `processes` shows
/// it. A leader whose pid has no process may have left members in its
/// group, and the group is then [`Identity::LeaderGone`], because nothing
/// here proves that the group was never empty since the leader ended. It
/// reaps nothing.
///
/// A start time counts from the boot on a system that has a boot id, so a
/// process recorded in another boot is gone, and a process recorded there
/// without a boot id cannot be matched and is unknown.
///
/// # Errors
///
/// Returns [`PhaseError::ProcessTable`] when the process table cannot be
/// read.
pub(crate) fn identify(
    processes: &dyn Processes,
    host: &HostProcess,
) -> Result<Identity, PhaseError> {
    match (&host.boot_id, processes.boot_id()?) {
        (Some(recorded), current) if current.as_ref() != Some(recorded) => {
            return Ok(Identity::Gone);
        }
        (None, Some(_)) => return Ok(Identity::Unknown),
        _ => {}
    }
    Ok(match processes.start_time(host.pid)? {
        Start::At(started) if started == host.started_at_us => Identity::Ours,
        Start::At(_) => Identity::Reused,
        Start::Unreadable => Identity::Unknown,
        Start::Absent if host.group == host.pid && processes.group_exists(host.group) => {
            Identity::LeaderGone
        }
        Start::Absent => Identity::Gone,
    })
}

/// Reports whether phase may signal the recorded process `host`: its pid
/// and its group are both ids that [`ProcessId`] and [`ProcessGroup`]
/// accept, which refuse 0, 1 and ids past `i32::MAX`. The stop checks this
/// first so that it reports such a record as not ours rather than failing
/// at the signal. A signal to group 0 reaches the sender's own group, and `kill(-1)` reaches every process the user may
/// signal, so phase never sends either.
pub(crate) fn signallable(host: &HostProcess) -> bool {
    ProcessId::new(host.pid).is_ok() && ProcessGroup::new(host.group).is_ok()
}

/// Returns what the app is, given that its keeper is `keeper`. A keeper
/// that phase proved its own started the app, recorded the app's group,
/// and reaps the app when it ends, so while the keeper runs, a group of
/// the app's whose leader has gone is the app's own group.
pub(crate) fn vouched(keeper: Identity, app: Identity) -> Identity {
    if keeper == Identity::Ours && app == Identity::LeaderGone {
        Identity::Ours
    } else {
        app
    }
}
