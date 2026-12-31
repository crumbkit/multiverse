use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, mpsc};
use std::time::Duration;

use super::{Notices, Told, WaitNotice};
use crate::clock::skip;
use crate::name::AppName;
use crate::plan::probe::{Probe, ProbeCheck};
use crate::plan::{ProcessKind, ProcessPlan};

/// How long the notices of these tests wait.
const AFTER: Duration = Duration::from_secs(3);

/// Returns a process with a readiness probe and a ready timeout of 90 seconds.
fn checked() -> ProcessPlan {
    let mut process = ProcessPlan::new("server".parse().unwrap(), vec!["./serve".to_owned()]);
    process.ready = Some(Probe::new(ProbeCheck::log("^ready$".to_owned())));
    process.ready_timeout = Duration::from_secs(90);
    process
}

/// Returns how often a wait for `process` gives its notice when phase looks at
/// it after each of `waits`.
fn told(process: &ProcessPlan, waits: &[Duration]) -> usize {
    let count = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&count);
    let notices = Notices::new(WaitNotice::new(AFTER, move |_| {
        counted.fetch_add(1, Ordering::Relaxed);
    }));
    let app: AppName = "api".parse().unwrap();
    let mut told = Told::default();
    for wait in waits {
        told.tell(Some(&notices), *wait, &app, process);
    }
    count.load(Ordering::Relaxed)
}

#[test]
fn a_wait_gives_its_notice_once_and_only_after_more_than_the_given_time() {
    let process = checked();

    assert_eq!(told(&process, &[Duration::ZERO, AFTER]), 0);
    let over = AFTER + Duration::from_nanos(1);
    assert_eq!(told(&process, &[AFTER, over, over, AFTER * 20]), 1);
}

#[test]
fn a_notice_names_the_app_and_the_process_and_gives_the_process_its_own_limit() {
    let (sender, receiver) = mpsc::channel();
    let notices = Notices::new(WaitNotice::new(AFTER, move |wait| {
        sender
            .send((wait.app.to_string(), wait.process.to_string(), wait.limit))
            .unwrap();
    }));

    Told::default().tell(
        Some(&notices),
        AFTER * 2,
        &"api".parse().unwrap(),
        &checked(),
    );

    assert_eq!(
        receiver.try_recv(),
        Ok((
            "api".to_owned(),
            "server".to_owned(),
            Duration::from_secs(90)
        ))
    );
}

#[test]
fn a_oneshot_gives_a_notice_and_a_process_that_nothing_checks_gives_none() {
    let mut oneshot = checked();
    oneshot.ready = None;
    oneshot.kind = ProcessKind::oneshot(false);
    let mut unchecked = checked();
    unchecked.ready = None;

    assert_eq!(told(&oneshot, &[AFTER * 2]), 1);
    assert_eq!(told(&unchecked, &[AFTER * 2]), 0);
}

#[test]
fn a_process_whose_ready_timeout_is_no_longer_than_the_time_before_the_notice_gives_none() {
    let mut process = checked();

    // A look that ends at the limit can end after it.
    for limit in [AFTER / 2, AFTER] {
        process.ready_timeout = limit;
        assert_eq!(told(&process, &[AFTER, AFTER * 2]), 0, "{limit:?}");
    }
    process.ready_timeout = AFTER + Duration::from_nanos(1);
    assert_eq!(told(&process, &[AFTER, AFTER * 2]), 1);
}

#[test]
fn the_notices_of_an_operation_add_up_how_long_their_calls_took() {
    let takes = Duration::from_secs(40);
    let notices = Notices::new(WaitNotice::new(AFTER, move |_| skip(takes)));
    let app: AppName = "api".parse().unwrap();
    let process = checked();
    let mut told = Told::default();

    assert_eq!(
        told.tell(Some(&notices), AFTER, &app, &process),
        Duration::ZERO
    );
    assert_eq!(notices.took(), Duration::ZERO);
    let first = told.tell(Some(&notices), AFTER * 2, &app, &process);
    assert!(first >= takes, "{first:?}");
    let second = Told::default().tell(Some(&notices), AFTER * 2, &app, &process);

    assert_eq!(notices.took(), first + second);
}
