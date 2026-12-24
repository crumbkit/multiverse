#![expect(clippy::disallowed_methods, reason = "the tests read the real clock")]

use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use super::{CleanSummary, DEFAULT_IDLE, Holder, busy, over_limit, within_limit_reason};
use crate::question::results_tests::check_text;
use crate::units::Size;

const DAY: Duration = Duration::from_secs(24 * 60 * 60);

fn days_ago(now: SystemTime, days: u32) -> Option<SystemTime> {
    Some(now - DAY * days)
}

#[test]
fn a_workspace_whose_processes_run_is_never_idle() {
    let now = SystemTime::now();
    let reason = busy(
        &["web".to_owned()],
        &[],
        days_ago(now, 30),
        now,
        DEFAULT_IDLE,
    )
    .unwrap();
    assert!(reason.contains("web"), "{reason}");
}

#[test]
fn a_workspace_that_an_outside_process_works_in_is_never_idle() {
    let now = SystemTime::now();
    let users = [(4242, PathBuf::from("/work/app"))];
    let reason = busy(&[], &users, days_ago(now, 30), now, DEFAULT_IDLE).unwrap();
    assert!(reason.contains("4242"), "{reason}");
}

#[test]
fn a_workspace_changed_within_the_idle_age_is_not_idle() {
    let now = SystemTime::now();
    let reason = busy(&[], &[], days_ago(now, 2), now, DEFAULT_IDLE).unwrap();
    assert!(reason.contains("2d ago"), "{reason}");
    assert!(reason.contains("1w"), "{reason}");
}

#[test]
fn a_workspace_unchanged_for_the_idle_age_or_never_changed_is_idle() {
    let now = SystemTime::now();
    assert_eq!(busy(&[], &[], days_ago(now, 8), now, DEFAULT_IDLE), None);
    assert_eq!(busy(&[], &[], None, now, DEFAULT_IDLE), None);
    assert_eq!(busy(&[], &[], Some(now), now, Duration::ZERO), None);
}

#[test]
fn over_the_limit_the_oldest_idle_workspaces_are_cleaned_until_the_total_fits() {
    let now = SystemTime::now();
    let candidates = [
        (days_ago(now, 10), 30, true),
        (days_ago(now, 40), 20, true),
        (days_ago(now, 1), 50, false),
        (days_ago(now, 20), 25, true),
    ];
    // 125 bytes in all against a limit of 80: the oldest, 20 bytes, leaves
    // 105, and the next oldest, 25 bytes, leaves 80.
    assert_eq!(over_limit(&candidates, 125, 80), [1, 3]);
}

#[test]
fn under_the_limit_nothing_is_cleaned() {
    let now = SystemTime::now();
    let candidates = [(days_ago(now, 10), 30, true)];
    assert!(over_limit(&candidates, 30, 30).is_empty());
}

#[test]
fn over_the_limit_a_busy_or_empty_workspace_is_never_cleaned() {
    let now = SystemTime::now();
    let candidates = [(days_ago(now, 50), 90, false), (days_ago(now, 40), 0, true)];
    assert!(over_limit(&candidates, 90, 10).is_empty());
}

#[test]
fn a_workspace_changed_after_the_current_time_is_busy_and_says_why() {
    let now = SystemTime::now();
    let reason = busy(&[], &[], Some(now + DAY), now, Duration::ZERO).unwrap();
    assert!(reason.contains("after the current time"), "{reason}");
    assert!(!reason.contains("0s ago"), "{reason}");
}

#[test]
fn a_workspace_kept_under_the_limit_says_whether_the_total_was_within_it() {
    assert!(within_limit_reason(30, 40).contains("take 30 B, within the limit of 40 B"));
    assert!(within_limit_reason(50, 40).contains("unchanged longer"));
}

#[test]
fn a_dry_run_within_the_limit_says_that_mxv_would_delete_nothing() {
    let summary = CleanSummary {
        freed: Size(0),
        disposable: Size(10),
        limit: Some(Size(20)),
        planned: true,
    };
    let text = summary.to_string();
    assert!(text.contains("would delete nothing"), "{text}");
    assert!(!text.contains("deleted nothing"), "{text}");
}

#[test]
fn the_clean_row_keeps_only_its_name_uncut() {
    assert_eq!(<super::CleanRow as crumbkit::Row>::UNCUT_COLUMNS, &["name"]);
}

#[test]
fn a_path_that_no_person_confirmed_names_the_look_and_the_persons_command_with_the_age_given() {
    let hour = Some(Duration::from_secs(3600));
    for (holder, command) in [
        (Holder::Clean(None), "mxv clean own"),
        (Holder::Clean(hour), "mxv clean own --idle 3600s"),
        (
            Holder::Reclaim(1024, None),
            "mxv reclaim --need disk=1024B --disposable",
        ),
        (
            Holder::Reclaim(1024, hour),
            "mxv reclaim --need disk=1024B --idle 3600s --disposable",
        ),
    ] {
        let text = holder.repair("own");
        check_text(&text);
        assert!(
            text.starts_with(&format!("`{command} --dry-run` names")),
            "{text}"
        );
        assert!(
            text.contains(&format!(
                "let a person run `{command}`, because the command"
            )),
            "{text}"
        );
    }
}
