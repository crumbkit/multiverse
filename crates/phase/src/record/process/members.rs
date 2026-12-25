//! Lists the members of a process group that have not ended, and tells
//! whether the group still has one.

#[cfg(target_os = "macos")]
use super::darwin;
#[cfg(doc)]
use super::raw_start;
#[cfg(any(target_os = "macos", test))]
use super::read_i32;
#[cfg(any(target_os = "macos", test))]
use super::start_time::bsd_info_since;
#[cfg(any(target_os = "linux", test))]
use super::stat_field;
#[cfg(target_os = "linux")]
use super::{ProcRead, read_proc};
use super::{ProcessGroup, RawStart};

/// Reports whether the process group `group` still has a member that has
/// not ended. A group that the caller may not signal still exists. A
/// member that has ended and that its parent has not reaped yet, a zombie,
/// runs nothing and no signal ends it, so a group of only such members
/// counts as gone. When the members cannot be listed, a group that
/// `kill(2)` finds counts as existing.
#[must_use]
pub fn group_exists(group: ProcessGroup) -> bool {
    match rustix::process::test_kill_process_group(group.0) {
        Err(error) if error == rustix::io::Errno::SRCH => false,
        Ok(()) | Err(_) => live_members(group).is_none_or(|members| !members.is_empty()),
    }
}

/// A member of a process group that has not ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Member {
    /// The member's pid.
    pub pid: u32,
    /// Its start, as [`raw_start`] gives it.
    pub start: RawStart,
}

/// Returns the members of `group` that have not ended and that phase may
/// read, or `None` when this system gives no way to list them or the
/// process table cannot be read. A member of another user that phase may
/// not read is left out.
#[must_use]
pub fn live_members(group: ProcessGroup) -> Option<Vec<Member>> {
    #[cfg(target_os = "linux")]
    {
        let mut members = Vec::new();
        for entry in crate::record::store::read_dir("/proc").ok()? {
            let Some(pid) = entry
                .ok()
                .and_then(|entry| entry.file_name().to_str()?.parse::<u32>().ok())
            else {
                continue;
            };
            if let ProcRead::Text(text) = read_proc(&format!("/proc/{pid}/stat")).ok()? {
                members.extend(stat_member(&text, pid, group.get()));
            }
        }
        Some(members)
    }
    #[cfg(target_os = "macos")]
    {
        let mut members = Vec::new();
        for pid in darwin::all_processes().ok()? {
            match darwin::bsd_info(pid) {
                Ok(info) => {
                    members.extend(bsd_info_member(&info, pid.cast_unsigned(), group.get()));
                }
                Err(failure) if matches!(failure.errno(), Some(libc::ESRCH | libc::EPERM)) => {}
                Err(_) => return None,
            }
        }
        Some(members)
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let _ = group;
        None
    }
}

/// Returns the member `pid` of `group` that the text of its
/// `/proc/<pid>/stat` describes, or `None` when it is in another group or
/// has ended: its state, field 3, is `Z` for a zombie or `X` for a dead
/// process.
#[cfg(any(target_os = "linux", test))]
pub(crate) fn stat_member(text: &str, pid: u32, group: u32) -> Option<Member> {
    let state: char = stat_field(text, 3)?;
    if stat_field::<u32>(text, 5)? != group || matches!(state, 'Z' | 'X') {
        return None;
    }
    let start = stat_field(text, 22).map_or(RawStart::Unreadable, RawStart::Ticks);
    Some(Member { pid, start })
}

/// `SZOMB` of `<sys/proc.h>`: the `pbi_status` of a zombie.
#[cfg(any(target_os = "macos", test))]
pub(super) const SZOMB: i32 = 5;

/// Returns the member `pid` of `group` that `info`, the bytes of its
/// `struct proc_bsdinfo`, describes, or `None` when it is in another group
/// or is a zombie: `pbi_status` at offset 4 is `SZOMB`, and `pbi_pgid` is
/// at offset 100.
#[cfg(any(target_os = "macos", test))]
pub(crate) fn bsd_info_member(info: &[u8], pid: u32, group: u32) -> Option<Member> {
    let status = read_i32(info, 4)?;
    if read_i32(info, 100)?.cast_unsigned() != group || status == SZOMB {
        return None;
    }
    Some(Member {
        pid,
        start: bsd_info_since(info)?,
    })
}
