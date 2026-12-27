#![expect(clippy::disallowed_methods, reason = "the tests read the real clock")]

use super::Cancel;
use crate::name::AppName;
use crate::record::testing::app;

#[test]
fn a_new_cancel_is_not_cancelled() {
    assert!(!Cancel::new().is_cancelled());
}

#[test]
fn cancelling_a_clone_cancels_the_original() {
    let cancel = Cancel::new();
    let handler = cancel.clone();

    handler.cancel();

    assert!(cancel.is_cancelled());
}

/// Returns a `/bin/sh -c` command that runs `script`.
fn shell(script: &str) -> std::process::Command {
    #[expect(
        clippy::disallowed_methods,
        reason = "the test prepares a command for the probe's bounded runner"
    )]
    let mut command = std::process::Command::new("/bin/sh");
    command.args(["-c", script]);
    command
}

#[test]
fn a_cancel_stops_a_run_that_started_before_it() {
    use std::time::{Duration, Instant};

    use crate::engine::probe::{CommandEnd, run_bounded};

    let cancel = Cancel::new();
    let canceller = cancel.clone();
    let setter = std::thread::spawn(move || {
        crate::clock::pause(Duration::from_millis(200));
        canceller.cancel();
    });
    let begun = Instant::now();
    let end = run_bounded(shell("exec sleep 20"), Duration::from_secs(30), &cancel).unwrap();
    let took = begun.elapsed();
    setter.join().unwrap();
    assert_eq!(end, CommandEnd::Cancelled);
    assert!(took < Duration::from_secs(3), "took {took:?}");
}

#[test]
fn a_run_that_starts_after_the_cancel_starts_no_child() {
    use std::time::Duration;

    use crate::engine::probe::{CommandEnd, run_bounded};

    let dir = tempfile::tempdir().unwrap();
    let mark = dir.path().join("started");
    let cancel = Cancel::new();
    cancel.cancel();
    let end = run_bounded(
        shell(&format!("touch '{}'", mark.display())),
        Duration::from_secs(30),
        &cancel,
    )
    .unwrap();
    assert_eq!(end, CommandEnd::Cancelled);
    assert!(!mark.exists());
}

/// Runs `script` as a child that may end by itself for `patience` after
/// `cancel` is set, and returns how it ended and how long it took.
fn patient_child(
    cancel: &Cancel,
    patience: std::time::Duration,
    script: &str,
) -> (crumbkit_process::Outcome, std::time::Duration) {
    let begun = std::time::Instant::now();
    let ran = cancel.patiently(&app("db"), patience, |late| {
        #[expect(
            clippy::disallowed_methods,
            reason = "the test runs a child of its own through the library's runner"
        )]
        crumbkit_process::run(
            shell(script),
            &crumbkit_process::RunOptions::new().cancel(late),
        )
        .unwrap()
    });
    (ran.outcome(), begun.elapsed())
}

/// Calls `act` with a clone of `cancel` after 200 ms, on a thread.
fn soon(cancel: &Cancel, act: impl FnOnce(&Cancel) + Send + 'static) {
    let clone = cancel.clone();
    std::thread::spawn(move || {
        crate::clock::pause(std::time::Duration::from_millis(200));
        act(&clone);
    });
}

const LONG: std::time::Duration = std::time::Duration::from_secs(20);

#[test]
fn a_patient_child_that_ends_after_the_cancel_keeps_its_own_end() {
    let cancel = Cancel::new();
    soon(&cancel, Cancel::cancel);
    let (outcome, _) = patient_child(&cancel, LONG, "sleep 1; exit 7");
    assert!(cancel.is_cancelled());
    assert_eq!(
        outcome,
        crumbkit_process::Outcome::Ended(crumbkit_process::Status::Code(7))
    );
}

#[test]
fn a_patient_child_that_outlasts_the_patience_is_stopped() {
    let cancel = Cancel::new();
    soon(&cancel, Cancel::cancel);
    let patience = std::time::Duration::from_secs(1);
    let (outcome, took) = patient_child(&cancel, patience, "exec sleep 20");
    assert!(
        matches!(outcome, crumbkit_process::Outcome::Stopped(_)),
        "{outcome:?}"
    );
    assert!(took >= patience, "{took:?}");
    assert!(took < std::time::Duration::from_secs(8), "{took:?}");
}

#[test]
fn insisting_ends_a_patient_child_and_returns_once_it_is_gone() {
    let cancel = Cancel::new();
    soon(&cancel, |cancel| {
        cancel.cancel();
        cancel.insist();
    });
    let (outcome, took) = patient_child(&cancel, LONG, "exec sleep 20");
    assert!(
        matches!(outcome, crumbkit_process::Outcome::Stopped(_)),
        "{outcome:?}"
    );
    assert!(took < std::time::Duration::from_secs(5), "{took:?}");
    assert!(cancel.patient.state().running.is_empty());
}

#[test]
fn a_patient_child_without_a_cancel_ends_at_once() {
    let (_, took) = patient_child(&Cancel::new(), LONG, "exit 0");
    assert!(took < std::time::Duration::from_secs(5), "{took:?}");
}

#[test]
fn a_cancel_names_each_app_that_it_waits_for_once_and_only_while_it_waits() {
    let names = |cancel: &Cancel| -> Vec<String> {
        cancel.waits_for().iter().map(AppName::to_string).collect()
    };
    let cancel = Cancel::new();
    cancel.patiently(&app("db"), LONG, |_| {
        cancel.patiently(&app("cache"), LONG, |_| {
            cancel.patiently(&app("db"), LONG, |_| {
                assert!(names(&cancel).is_empty(), "nothing is cancelled yet");
                cancel.cancel();
                assert_eq!(names(&cancel), ["db", "cache"]);
            });
            assert_eq!(names(&cancel), ["db", "cache"]);
        });
        assert_eq!(names(&cancel), ["db"]);
    });
    assert!(names(&cancel).is_empty(), "every child has ended");
}
