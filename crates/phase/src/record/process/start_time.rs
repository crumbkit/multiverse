//! Reads when one process started, and the bytes of the process table that
//! the start comes from.
//!
//! [`raw_start`] reads `/proc/<pid>/stat` on Linux and calls
//! `proc_pidinfo` on macOS. This module is the one place in phase and mxv
//! that reads a process's start: [`start_time`] gives it to `sweep` in
//! microseconds, [`child_start_time`] gives it to a caller whose own child
//! may have ended, and mxv keeps it in the form that its run records hold.
//!
//! The `table` module beside this one lists every process with its parent,
//! group, directory and memory, and no start. The calls into libproc are in
//! the `darwin` module, which returns bytes that this module reads.

#[cfg(target_os = "linux")]
use std::io;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::ProcessError;
#[cfg(target_os = "macos")]
use super::{darwin, darwin_error};
use crate::error::PhaseError;

/// The most bytes of a `/proc` file that this module and the host
/// runner's listener lookup read. A busy host's socket table may need
/// several megabytes.
#[cfg(target_os = "linux")]
pub(crate) const MOST_PROC_BYTES: u64 = 16 * 1024 * 1024;

/// A process's start as the process table gives it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum RawStart {
    /// No process has the pid.
    Absent,
    /// A process of another user has the pid, and its start may not be
    /// read. Every process that phase or mxv records is the caller's, so it
    /// is never a recorded process.
    Unreadable,
    /// The process started this many clock ticks after the machine booted,
    /// as field 22 of `/proc/<pid>/stat` gives on Linux.
    Ticks(u64),
    /// The process started this many seconds and microseconds after the
    /// Unix epoch, as `proc_pidinfo` gives on macOS.
    Since {
        /// The whole seconds.
        seconds: u64,
        /// The microseconds after them.
        microseconds: u64,
    },
}

/// Returns the start of the process `pid` as the process table gives it.
///
/// # Errors
///
/// Returns [`ProcessError::Table`] when the process table cannot be read,
/// or this system is neither Linux nor macOS, and
/// [`ProcessError::Unsupported`] when macOS's struct differs from the one
/// that phase reads.
pub fn raw_start(pid: u32) -> Result<RawStart, ProcessError> {
    #[cfg(target_os = "macos")]
    {
        macos_raw_start(pid, darwin::bsd_info)
    }
    #[cfg(target_os = "linux")]
    {
        linux_raw_start(pid)
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let _ = pid;
        Err(ProcessError::table(
            "phase reads process start times only on Linux and macOS".to_owned(),
        ))
    }
}

/// What the process table holds at a pid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Start {
    /// No process has the pid.
    Absent,
    /// A process has the pid and started at this time, in the unit that
    /// [`start_time`] gives.
    At(u64),
    /// A process of another user has the pid, and phase may not read its
    /// start. Every process that phase records is the caller's, so it is
    /// never a recorded process.
    Unreadable,
}

/// Returns the start time of the process `pid`, in microseconds: since the
/// Unix epoch on macOS, and since the machine booted on Linux, where the
/// kernel counts the start in clock ticks. phase only compares it with a
/// start time that this function gave before.
///
/// # Errors
///
/// Returns [`PhaseError::ProcessTable`] when the process table cannot be
/// read.
pub(crate) fn start_time(pid: u32) -> Result<Start, PhaseError> {
    in_micros(pid, raw_start(pid)?)
}

/// Returns the start time of `pid`, a child that the caller has not reaped,
/// as [`start_time`] gives it, also when the child has already ended. On
/// macOS [`start_time`] finds no process at the pid of such a child.
///
/// # Errors
///
/// Returns [`PhaseError::ProcessTable`] when the process table cannot be
/// read.
pub(crate) fn child_start_time(pid: u32) -> Result<Start, PhaseError> {
    #[cfg(target_os = "macos")]
    let start = macos_raw_start(pid, darwin::bsd_info_until_reaped)?;
    #[cfg(not(target_os = "macos"))]
    let start = raw_start(pid)?;
    in_micros(pid, start)
}

/// Returns `start`, the start of the process `pid`, in the unit that
/// [`start_time`] gives.
fn in_micros(pid: u32, start: RawStart) -> Result<Start, PhaseError> {
    let overflow = || ProcessError::table(format!("the start time of the process {pid} overflows"));
    Ok(match start {
        RawStart::Absent => Start::Absent,
        RawStart::Unreadable => Start::Unreadable,
        RawStart::Ticks(ticks) => {
            Start::At(ticks_to_micros(ticks, clock_ticks_per_second()).ok_or_else(overflow)?)
        }
        RawStart::Since {
            seconds,
            microseconds,
        } => Start::At(
            seconds
                .checked_mul(1_000_000)
                .and_then(|micros| micros.checked_add(microseconds))
                .ok_or_else(overflow)?,
        ),
    })
}

/// Returns the clock ticks in a second, in which Linux counts a process's
/// start.
#[cfg(target_os = "linux")]
fn clock_ticks_per_second() -> u64 {
    rustix::param::clock_ticks_per_second()
}

/// Returns 0: only Linux counts a process's start in clock ticks.
#[cfg(not(target_os = "linux"))]
const fn clock_ticks_per_second() -> u64 {
    0
}

/// Returns the start that `proc_pidinfo(PROC_PIDTBSDINFO)` reports for
/// `pid`, whose struct `bsd_info` reads.
#[cfg(target_os = "macos")]
fn macos_raw_start(
    pid: u32,
    bsd_info: fn(i32) -> Result<[u8; darwin::BSDINFO_BYTES], darwin::Failure>,
) -> Result<RawStart, ProcessError> {
    let Ok(id) = i32::try_from(pid) else {
        return Ok(RawStart::Absent);
    };
    match bsd_info(id) {
        Ok(info) => bsd_info_since(&info).ok_or_else(|| {
            ProcessError::table(format!("libproc gave no start time for the process {pid}"))
        }),
        Err(failure) if failure.errno() == Some(libc::ESRCH) => Ok(RawStart::Absent),
        Err(failure) if failure.errno() == Some(libc::EPERM) => Ok(RawStart::Unreadable),
        Err(failure) => Err(darwin_error(&failure, pid)),
    }
}

/// Returns the start in `info`, the bytes of `struct proc_bsdinfo`, whose
/// `pbi_start_tvsec` and `pbi_start_tvusec` are 64-bit fields at offsets
/// 120 and 128.
#[cfg(any(target_os = "macos", test))]
pub(crate) fn bsd_info_since(info: &[u8]) -> Option<RawStart> {
    Some(RawStart::Since {
        seconds: read_u64(info, 120)?,
        microseconds: read_u64(info, 128)?,
    })
}

/// Returns the start time in `info`, the bytes of `struct proc_bsdinfo`, as
/// microseconds since the epoch.
#[cfg(test)]
pub(crate) fn bsd_info_start(info: &[u8]) -> Option<u64> {
    match bsd_info_since(info)? {
        RawStart::Since {
            seconds,
            microseconds,
        } => seconds.checked_mul(1_000_000)?.checked_add(microseconds),
        RawStart::Absent | RawStart::Unreadable | RawStart::Ticks(_) => None,
    }
}

/// Returns the native-endian `u64` at `offset` of `bytes`, or `None` when
/// `bytes` ends first.
#[cfg(any(target_os = "macos", test))]
pub(crate) fn read_u64(bytes: &[u8], offset: usize) -> Option<u64> {
    let field = bytes.get(offset..offset.checked_add(8)?)?;
    Some(u64::from_ne_bytes(field.try_into().ok()?))
}

/// Returns the native-endian `i32` at `offset` of `bytes`, or `None` when
/// `bytes` ends first.
#[cfg(any(target_os = "macos", test))]
pub(crate) fn read_i32(bytes: &[u8], offset: usize) -> Option<i32> {
    let field = bytes.get(offset..offset.checked_add(4)?)?;
    Some(i32::from_ne_bytes(field.try_into().ok()?))
}

/// What a read of a `/proc` file gave.
#[cfg(target_os = "linux")]
#[derive(Debug)]
pub(crate) enum ProcRead {
    /// The file's text.
    Text(String),
    /// The file does not exist or gives ESRCH, as for a process that ends
    /// meanwhile.
    Absent,
    /// The file gives EACCES, as some files of another user's process do.
    Denied,
}

/// Reads up to [`MOST_PROC_BYTES`] of the `/proc` file at `path`.
///
/// # Errors
///
/// Returns [`ProcessError::Table`] for any other failure.
#[cfg(target_os = "linux")]
pub(crate) fn read_proc(path: &str) -> Result<ProcRead, ProcessError> {
    use std::io::Read as _;

    let mut text = String::new();
    let read = crate::record::store::open(path)
        .and_then(|file| file.take(MOST_PROC_BYTES).read_to_string(&mut text));
    match read {
        Ok(_) => Ok(ProcRead::Text(text)),
        Err(error)
            if error.kind() == io::ErrorKind::NotFound
                || error.raw_os_error() == Some(rustix::io::Errno::SRCH.raw_os_error()) =>
        {
            Ok(ProcRead::Absent)
        }
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => Ok(ProcRead::Denied),
        Err(error) => Err(ProcessError::table(format!("cannot read {path}: {error}"))),
    }
}

/// Returns the start in field 22 of `/proc/<pid>/stat`, in clock ticks.
#[cfg(target_os = "linux")]
fn linux_raw_start(pid: u32) -> Result<RawStart, ProcessError> {
    let path = format!("/proc/{pid}/stat");
    match read_proc(&path)? {
        ProcRead::Text(text) => stat_start_ticks(&text)
            .map(RawStart::Ticks)
            .ok_or_else(|| ProcessError::table(format!("{path} holds no start time"))),
        ProcRead::Absent => Ok(RawStart::Absent),
        ProcRead::Denied => Ok(RawStart::Unreadable),
    }
}

/// Returns field 22 of `text`, the contents of `/proc/<pid>/stat`, which is
/// the process's start in clock ticks after boot. The command name in
/// field 2 may hold spaces and parentheses, so the fields are counted from
/// the last `)`, after which field 3 comes.
#[cfg(any(target_os = "linux", test))]
pub(crate) fn stat_start_ticks(text: &str) -> Option<u64> {
    stat_field(text, 22)
}

/// Returns the numeric field `field` of `text`, the contents of
/// `/proc/<pid>/stat`, counted from the last `)` as [`stat_start_ticks`]
/// counts. Field 4 is the parent and field 5 the process group.
#[cfg(any(target_os = "linux", test))]
pub(crate) fn stat_field<T: std::str::FromStr>(text: &str, field: usize) -> Option<T> {
    let fields = text.rfind(')').and_then(|end| text.get(end + 1..))?;
    fields
        .split_whitespace()
        .nth(field.checked_sub(3)?)?
        .parse()
        .ok()
}

/// Returns `ticks` clock ticks, of which a second holds `per_second`, as
/// microseconds, or `None` when the result overflows or `per_second` is 0.
pub(crate) fn ticks_to_micros(ticks: u64, per_second: u64) -> Option<u64> {
    ticks.checked_mul(1_000_000)?.checked_div(per_second)
}

/// Returns when a process whose start is `start` started, or `None` when
/// phase cannot tell. On macOS the start counts from the epoch. On Linux it
/// counts in clock ticks from the boot, whose time is the current time less
/// the uptime of `/proc/uptime`, so the result can be off by a few
/// hundredths of a second.
#[must_use]
pub fn started_at(start: RawStart) -> Option<SystemTime> {
    match start {
        RawStart::Since {
            seconds,
            microseconds,
        } => UNIX_EPOCH
            .checked_add(Duration::from_secs(seconds))?
            .checked_add(Duration::from_micros(microseconds)),
        RawStart::Ticks(ticks) => {
            let since_boot = ticks_to_micros(ticks, clock_ticks_per_second())?;
            boot_time()?.checked_add(Duration::from_micros(since_boot))
        }
        RawStart::Absent | RawStart::Unreadable => None,
    }
}

/// Returns when this machine booted, from `/proc/uptime`, or `None` off
/// Linux.
fn boot_time() -> Option<SystemTime> {
    #[cfg(target_os = "linux")]
    {
        let ProcRead::Text(text) = read_proc("/proc/uptime").ok()? else {
            return None;
        };
        crate::clock::wall_now().checked_sub(uptime(&text)?)
    }
    #[cfg(not(target_os = "linux"))]
    {
        None
    }
}

/// Returns the uptime in the first field of the text of `/proc/uptime`,
/// such as `12345.67 54321.00`.
#[cfg(any(target_os = "linux", test))]
pub(crate) fn uptime(text: &str) -> Option<Duration> {
    let seconds: f64 = text.split_whitespace().next()?.parse().ok()?;
    Duration::try_from_secs_f64(seconds).ok()
}

/// Returns when a process whose recorded start is `started_at_us`
/// started, in milliseconds since the Unix epoch, or `None` when phase
/// cannot tell, as [`started_at`] says.
pub(crate) fn started_at_ms(started_at_us: u64) -> Option<u64> {
    let since = Duration::from_micros(started_at_us);
    let started = if cfg!(target_os = "macos") {
        UNIX_EPOCH.checked_add(since)?
    } else {
        boot_time()?.checked_add(since)?
    };
    u64::try_from(started.duration_since(UNIX_EPOCH).ok()?.as_millis()).ok()
}
