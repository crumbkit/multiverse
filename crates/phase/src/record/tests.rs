#![expect(clippy::disallowed_methods, reason = "the tests read the real clock")]

use super::{Handle, Role, SweepOutcome, Swept, SweptItem};

#[test]
fn a_sweep_result_survives_a_trip_through_json() {
    let swept = Swept::new(vec![SweptItem::new(
        "api".parse().unwrap(),
        "server".parse().unwrap(),
        Role::Keeper,
        Some(Handle::pid(4242, 1_793_000_000_000_000)),
        SweepOutcome::PidReused,
    )]);

    let json = serde_json::to_string(&swept).unwrap();

    assert_eq!(serde_json::from_str::<Swept>(&json).unwrap(), swept);
}

#[test]
fn a_linux_start_time_is_field_22_of_stat_counted_after_the_command_name() {
    let stat =
        "4242 (my (odd) app) S 1 4242 4242 0 -1 4194560 100 0 0 0 1 2 0 0 20 0 1 0 98765 1000 10";

    assert_eq!(super::process::stat_start_ticks(stat), Some(98_765));
    assert_eq!(super::process::stat_start_ticks("4242 (cut"), None);
}

#[test]
fn the_parent_and_group_of_a_linux_stat_are_fields_4_and_5_counted_after_the_command_name() {
    let line = "4242 (my (odd) app) S 1 4200 4200 0 -1 4194560\n";
    assert_eq!(super::process::stat_field::<u32>(line, 4), Some(1));
    assert_eq!(super::process::stat_field::<u32>(line, 5), Some(4200));
    assert_eq!(super::process::stat_field::<u32>("4242 (short) S", 5), None);
    assert_eq!(super::process::stat_field::<u32>(line, 2), None);
}

#[test]
fn a_bsd_info_gives_its_start_as_seconds_and_microseconds() {
    let mut info = [0_u8; 136];
    info[120..128].copy_from_slice(&1_793_809_711_u64.to_ne_bytes());
    info[128..136].copy_from_slice(&5_u64.to_ne_bytes());
    assert_eq!(
        super::process::bsd_info_since(&info),
        Some(super::process::RawStart::Since {
            seconds: 1_793_809_711,
            microseconds: 5
        })
    );
    assert_eq!(super::process::bsd_info_since(&info[..130]), None);
}

#[test]
fn the_raw_start_of_this_process_is_readable_and_a_free_pid_has_none() {
    let me = super::process::raw_start(std::process::id()).unwrap();
    assert!(
        matches!(
            me,
            super::process::RawStart::Ticks(_) | super::process::RawStart::Since { .. }
        ),
        "{me:?}"
    );
    assert_eq!(
        super::process::raw_start(0x7fff_fff0).unwrap(),
        super::process::RawStart::Absent
    );
}

#[test]
fn a_process_table_failure_keeps_its_message_and_an_unsupported_struct_names_its_sizes() {
    use super::process::ProcessError;
    let table = ProcessError::table("cannot read /proc: denied".to_owned());
    assert_eq!(table.to_string(), "cannot read /proc: denied");
    let unsupported = ProcessError::Unsupported {
        call: "proc_pidinfo(PROC_PIDTBSDINFO)",
        pid: 42,
        written: 120,
        expected: 136,
    };
    assert_eq!(
        unsupported.to_string(),
        "proc_pidinfo(PROC_PIDTBSDINFO) for the process 42 wrote 120 bytes, and phase reads a struct of 136"
    );
    assert!(matches!(
        crate::error::PhaseError::from(unsupported),
        crate::error::PhaseError::ProcessTable { message } if message.contains("wrote 120 bytes")
    ));
}

// These tests check the refusal of 0 and 1 at construction and never pass
// either id to a call that signals, because a group of 1 would make
// `kill(2)` signal every process that the test may signal.
#[test]
fn an_id_of_0_or_1_or_past_i32_max_is_refused_before_any_signal() {
    use super::process::{BadProcessId, ProcessGroup, ProcessId};
    let past = u32::try_from(i32::MAX).unwrap() + 1;
    for id in [0, 1, past, u32::MAX] {
        assert_eq!(ProcessId::new(id), Err(BadProcessId { id }));
        assert_eq!(ProcessGroup::new(id), Err(BadProcessId { id }));
    }
    let most = u32::try_from(i32::MAX).unwrap();
    for id in [2, most] {
        assert_eq!(ProcessId::new(id).unwrap().get(), id);
        assert_eq!(ProcessGroup::new(id).unwrap().get(), id);
    }
}

#[test]
fn a_refused_id_becomes_an_invalid_input_error_that_names_the_id() {
    use super::process::ProcessGroup;
    let refused = ProcessGroup::new(1).unwrap_err();
    assert_eq!(
        refused.to_string(),
        "phase refuses to signal the id 1, because 0, 1 and ids past 2147483647 name no single process or group"
    );
    let error = std::io::Error::from(refused);
    assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);
    assert_eq!(error.to_string(), refused.to_string());
}

#[test]
fn the_process_table_reports_no_group_at_0_or_1_and_reaps_neither() {
    use super::process::{Processes, System};
    // Neither call signals: `group_exists` sends no signal, and `reap`
    // waits only for an ended child.
    assert!(!System.group_exists(0));
    assert!(!System.group_exists(1));
    System.reap(0);
    System.reap(1);
}

#[test]
fn a_group_that_names_no_process_does_not_exist() {
    use super::process::{ProcessGroup, group_exists};
    let unused = 0x7fff_fff0;
    assert!(!group_exists(ProcessGroup::new(unused).unwrap()));
    let own = u32::try_from(rustix::process::getpgrp().as_raw_nonzero().get()).unwrap();
    assert!(group_exists(ProcessGroup::new(own).unwrap()));
}

#[test]
fn clock_ticks_become_microseconds() {
    assert_eq!(
        super::process::ticks_to_micros(98_765, 100),
        Some(987_650_000)
    );
    assert_eq!(super::process::ticks_to_micros(1, 0), None);
    assert_eq!(super::process::ticks_to_micros(u64::MAX, 100), None);
}

#[test]
fn a_macos_start_time_joins_the_seconds_and_microseconds_of_proc_bsdinfo() {
    let mut info = [0_u8; 136];
    info[120..128].copy_from_slice(&1_793_809_711_u64.to_ne_bytes());
    info[128..136].copy_from_slice(&139_785_u64.to_ne_bytes());

    assert_eq!(
        super::process::bsd_info_start(&info),
        Some(1_793_809_711_139_785)
    );
    assert_eq!(super::process::bsd_info_start(&info[..130]), None);
}

#[test]
fn the_start_time_of_this_process_is_readable_and_a_free_pid_has_none() {
    let me = std::process::id();

    assert!(matches!(
        super::process::start_time(me).unwrap(),
        super::process::Start::At(_)
    ));
    assert_eq!(
        super::process::start_time(0x7fff_fff0).unwrap(),
        super::process::Start::Absent
    );
}

#[test]
fn the_start_time_of_a_child_that_ended_is_readable_until_it_is_reaped() {
    use rustix::process::{Pid, WaitId, WaitIdOptions, waitid};

    use super::process::{Start, child_start_time, start_time};

    let mut child = std::process::Command::new("cat")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let pid = child.id();
    let running = start_time(pid).unwrap();
    assert!(matches!(running, Start::At(_)), "{running:?}");
    assert_eq!(child_start_time(pid).unwrap(), running);

    // `cat` ends with its input. NOWAIT waits for the end and reaps nothing.
    drop(child.stdin.take());
    waitid(
        WaitId::Pid(Pid::from_child(&child)),
        WaitIdOptions::EXITED | WaitIdOptions::NOWAIT,
    )
    .unwrap();

    assert_eq!(child_start_time(pid).unwrap(), running);
    if cfg!(target_os = "macos") {
        assert_eq!(start_time(pid).unwrap(), Start::Absent);
    }
    assert!(child.wait().unwrap().success());
}

#[test]
fn the_uptime_is_the_first_field_of_proc_uptime() {
    assert_eq!(
        super::process::uptime("12345.67 54321.00\n"),
        Some(std::time::Duration::from_millis(12_345_670))
    );
    assert_eq!(super::process::uptime(""), None);
    assert_eq!(super::process::uptime("-1 2\n"), None);
}

#[test]
fn a_linux_stat_gives_a_live_member_of_its_group_and_leaves_out_ended_ones() {
    let live =
        "4242 (my (odd) app) S 1 4200 4200 0 -1 4194560 100 0 0 0 1 2 0 0 20 0 1 0 98765 1000 10";
    assert_eq!(
        super::process::stat_member(live, 4242, 4200),
        Some(super::process::Member {
            pid: 4242,
            start: super::process::RawStart::Ticks(98_765)
        })
    );
    assert_eq!(super::process::stat_member(live, 4242, 4201), None);
    let zombie = live.replacen(") S ", ") Z ", 1);
    assert_eq!(super::process::stat_member(&zombie, 4242, 4200), None);
    let dead = live.replacen(") S ", ") X ", 1);
    assert_eq!(super::process::stat_member(&dead, 4242, 4200), None);
}

#[test]
fn a_bsd_info_gives_a_live_member_of_its_group_and_leaves_out_zombies() {
    let mut info = [0_u8; 136];
    info[4..8].copy_from_slice(&2_i32.to_ne_bytes());
    info[100..104].copy_from_slice(&4200_i32.to_ne_bytes());
    info[120..128].copy_from_slice(&1_793_809_711_u64.to_ne_bytes());
    info[128..136].copy_from_slice(&5_u64.to_ne_bytes());
    assert_eq!(
        super::process::bsd_info_member(&info, 4242, 4200),
        Some(super::process::Member {
            pid: 4242,
            start: super::process::RawStart::Since {
                seconds: 1_793_809_711,
                microseconds: 5
            }
        })
    );
    assert_eq!(super::process::bsd_info_member(&info, 4242, 4201), None);
    info[4..8].copy_from_slice(&5_i32.to_ne_bytes());
    assert_eq!(super::process::bsd_info_member(&info, 4242, 4200), None);
}

#[test]
fn a_start_since_the_epoch_is_that_wall_clock_time() {
    let start = super::process::RawStart::Since {
        seconds: 1_793_809_711,
        microseconds: 5,
    };
    assert_eq!(
        super::process::started_at(start),
        Some(
            std::time::UNIX_EPOCH
                + std::time::Duration::from_secs(1_793_809_711)
                + std::time::Duration::from_micros(5)
        )
    );
    assert_eq!(
        super::process::started_at(super::process::RawStart::Absent),
        None
    );
}

#[test]
fn this_process_started_before_now() {
    let start = super::process::raw_start(std::process::id()).unwrap();
    let started = super::process::started_at(start).unwrap();
    assert!(started <= std::time::SystemTime::now());
}

#[test]
fn a_linux_stat_gives_the_parent_and_the_group_of_a_live_process() {
    let live =
        "4242 (my (odd) app) S 17 4200 4200 0 -1 4194560 100 0 0 0 1 2 0 0 20 0 1 0 98765 1000 10";
    assert_eq!(
        super::process::stat_entry(live, 4242),
        Some(super::process::TableEntry {
            pid: 4242,
            parent: 17,
            group: 4200,
            dir: None,
            resident: None,
        })
    );
    let zombie = live.replacen(") S ", ") Z ", 1);
    assert_eq!(super::process::stat_entry(&zombie, 4242), None);
}

#[test]
fn a_linux_status_gives_the_resident_bytes_of_vm_rss() {
    let status = "Name:\tsleep\nVmPeak:\t  9000 kB\nVmRSS:\t    1536 kB\nThreads:\t1\n";
    assert_eq!(super::process::status_resident(status), Some(1536 * 1024));
    assert_eq!(super::process::status_resident("Name:\tkthreadd\n"), None);
}

#[test]
fn a_bsd_info_gives_the_parent_and_the_group_and_leaves_out_zombies() {
    let mut info = [0_u8; 136];
    info[4..8].copy_from_slice(&2_i32.to_ne_bytes());
    info[16..20].copy_from_slice(&17_u32.to_ne_bytes());
    info[100..104].copy_from_slice(&4200_i32.to_ne_bytes());
    assert_eq!(
        super::process::bsd_info_entry(&info, 4242),
        Some(super::process::TableEntry {
            pid: 4242,
            parent: 17,
            group: 4200,
            dir: None,
            resident: None,
        })
    );
    info[4..8].copy_from_slice(&5_i32.to_ne_bytes());
    assert_eq!(super::process::bsd_info_entry(&info, 4242), None);
}

#[test]
fn a_vnode_path_info_gives_the_working_directory_up_to_its_nul() {
    let mut info = vec![0_u8; 2352];
    let path = b"/Users/agent/work/triage/app";
    info[152..152 + path.len()].copy_from_slice(path);
    assert_eq!(
        super::process::vnode_dir(&info),
        Some(std::path::PathBuf::from("/Users/agent/work/triage/app"))
    );
    assert_eq!(super::process::vnode_dir(&[0_u8; 2352]), None);
}

#[test]
fn a_task_info_gives_the_resident_bytes() {
    let mut info = [0_u8; 96];
    info[8..16].copy_from_slice(&4_194_304_u64.to_ne_bytes());
    assert_eq!(super::process::task_resident(&info), Some(4_194_304));
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn the_process_table_holds_this_process_with_its_working_directory_and_resident_memory() {
    let table = super::process::process_table().unwrap();
    let pid = std::process::id();
    let own = table.iter().find(|entry| entry.pid == pid).unwrap();
    #[expect(
        clippy::disallowed_methods,
        reason = "the test compares the table's working directory of this process with the one the process reports"
    )]
    let current = std::env::current_dir().unwrap();
    assert_eq!(
        own.dir.as_deref().map(|dir| dir.canonicalize().unwrap()),
        Some(current.canonicalize().unwrap())
    );
    assert!(own.resident.is_some_and(|bytes| bytes > 0), "{own:?}");
    assert!(own.parent > 0, "{own:?}");
}
