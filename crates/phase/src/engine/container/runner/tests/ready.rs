//! Tests of the wait for a container that `up` looks at in turns. They need
//! no Docker daemon: a script stands in for the reads of its state.

use std::cell::Cell;
use std::num::NonZeroU16;
use std::sync::mpsc;
use std::time::Duration;

use super::{Readiness, Waiting};
use crate::cancel::Cancel;
use crate::clock::{now, skip};
use crate::engine::container::names::ContainerId;
use crate::engine::container::runner::watch::{Seen, Watcher};
use crate::engine::wait_notice::{Notices, WaitNotice};
use crate::plan::probe::{Probe, ProbeCheck};
use crate::plan::{AppPlan, ProcessPlan, RunnerKind};
use crate::report::StartProblem;
use crate::source::Source;

/// The start grace, and half the ready timeout.
const WAIT: Duration = Duration::from_secs(60);

/// Returns a container app whose process has `ready` as its probe.
fn app(ready: Option<Probe>) -> AppPlan {
    let mut process = ProcessPlan::new("server".parse().unwrap(), Vec::new());
    process.ready = ready;
    process.ready_timeout = WAIT * 2;
    let mut app = AppPlan::new(
        "db".parse().unwrap(),
        RunnerKind::Container,
        Source::image("store:1".parse().unwrap()),
    );
    // Nothing listens on port 1, so a probe of it fails at once.
    app.ports
        .insert("db".parse().unwrap(), NonZeroU16::new(1).unwrap());
    app.processes.push(process);
    app
}

/// Returns the wait for the container of `app`, whose reads `read` answers,
/// with a deadline that no test reaches.
fn waiting<'a>(app: &'a AppPlan, read: impl Fn() -> Seen + 'a) -> Waiting<'a> {
    let id = ContainerId::new(&"c0".repeat(32)).unwrap();
    Waiting::new(
        app,
        &app.processes[0],
        (&id, Watcher::new(read)),
        now() + WAIT * 1000,
        WAIT,
    )
}

#[test]
fn the_start_grace_goes_on_while_a_wait_is_put_off() {
    let app = app(None);
    let mut wait = waiting(&app, || Seen::Running);
    let cancel = Cancel::new();
    assert!(wait.look(&cancel).is_none());

    skip(WAIT / 2);
    wait.put_off(WAIT / 2);
    assert!(wait.look(&cancel).is_none());

    // The ready timeout leaves out the longer launch, and the grace ends
    // during it.
    skip(WAIT * 10);
    wait.put_off(WAIT * 10);
    assert!(matches!(wait.look(&cancel), Some(Readiness::Ready)));
}

#[test]
fn the_time_that_a_wait_was_put_off_does_not_count_towards_the_ready_timeout() {
    let app = app(Some(Probe::new(ProbeCheck::tcp("db".parse().unwrap()))));
    let mut wait = waiting(&app, || Seen::Running);
    let cancel = Cancel::new();

    skip(WAIT * 10);
    wait.put_off(WAIT * 10);
    assert!(wait.look(&cancel).is_none());

    skip(WAIT * 2);
    let Some(Readiness::Failed(StartProblem::NotReady { waited, .. })) = wait.look(&cancel) else {
        panic!("the wait outlasted its ready timeout");
    };
    assert!(waited < WAIT * 3, "{waited:?}");
}

#[test]
fn a_container_that_exited_while_its_wait_was_put_off_fails_with_its_exit_code() {
    let app = app(None);
    let exited = Cell::new(false);
    let mut wait = waiting(&app, || {
        if exited.get() {
            Seen::Ended(Some(3))
        } else {
            Seen::Running
        }
    });
    let cancel = Cancel::new();
    assert!(wait.look(&cancel).is_none());

    exited.set(true);
    skip(WAIT * 10);
    wait.put_off(WAIT * 10);

    let Some(Readiness::Failed(problem)) = wait.look(&cancel) else {
        panic!("the wait missed the exit");
    };
    assert_eq!(problem, StartProblem::exited(Some(3), None));
}

#[test]
fn a_wait_that_goes_on_tells_once_of_the_time_it_took_without_the_time_it_was_put_off() {
    let app = app(Some(Probe::new(ProbeCheck::tcp("db".parse().unwrap()))));
    let mut wait = waiting(&app, || Seen::Running);
    let (sender, receiver) = mpsc::channel();
    let notices = Notices::new(WaitNotice::new(WAIT / 2, move |wait| {
        sender
            .send((wait.app.to_string(), wait.process.to_string(), wait.limit))
            .unwrap();
    }));

    skip(WAIT * 10);
    wait.put_off(WAIT * 10);
    wait.tell(Some(&notices));
    assert!(receiver.try_recv().is_err());

    skip(WAIT);
    wait.tell(Some(&notices));
    wait.tell(Some(&notices));
    assert_eq!(
        receiver.try_iter().collect::<Vec<_>>(),
        [("db".to_owned(), "server".to_owned(), WAIT * 2)]
    );
}

#[test]
fn the_time_that_a_notice_took_does_not_count_towards_the_ready_timeout() {
    let app = app(Some(Probe::new(ProbeCheck::tcp("db".parse().unwrap()))));
    let mut wait = waiting(&app, || Seen::Running);
    let notices = Notices::new(WaitNotice::new(WAIT / 2, |_| skip(WAIT * 10)));
    let cancel = Cancel::new();

    skip(WAIT);
    assert!(wait.look(&cancel).is_none());
    wait.tell(Some(&notices));

    assert!(notices.took() >= WAIT * 10);
    assert!(wait.look(&cancel).is_none());
}
