//! Tests of the wait for a published port. They need no Docker daemon: a
//! listener of the test stands in for Docker's port proxy, and a script
//! stands in for the reads of the container's state.

use std::cell::Cell;
use std::io;
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use super::super::{Seen, Watcher};
use super::wait_for;
use crate::cancel::Cancel;
use crate::clock::now;
use crate::engine::probe::{Check, CommandEnd, Outcome, ProbeExec};
use crate::plan::probe::{Probe, ProbeCheck};

/// How long a test lets the wait run at most when the wait should end
/// before its deadline.
const PATIENCE: Duration = Duration::from_secs(30);

/// Accepts one connection as Docker's port proxy does, and holds it open
/// without data until the handle is joined. Returns the port.
fn proxy() -> (u16, JoinHandle<TcpStream>) {
    let listener = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0))).unwrap();
    let port = listener.local_addr().unwrap().port();
    (port, thread::spawn(move || listener.accept().unwrap().0))
}

/// Waits for at most `patience` until a port that a proxy holds open is
/// ready, while read number `n` of the container's state, from 0, gives
/// `states(n)`. Returns the outcome, the exit code and the number of reads.
fn wait_with(
    patience: Duration,
    cancel: &Cancel,
    states: &dyn Fn(u32) -> Seen,
) -> (Outcome, Option<i32>, u32) {
    let (port, held) = proxy();
    let reads = Cell::new(0);
    let read = || states(reads.replace(reads.get() + 1));
    let watcher = Watcher::new(read);
    let probe = Probe::new(ProbeCheck::tcp("http".parse().unwrap()));

    let outcome = wait_for(
        &probe,
        &mut Check::Published { port },
        now() + patience,
        &watcher,
        cancel,
    );

    drop(held.join().unwrap());
    (outcome, watcher.code(), reads.get())
}

// Docker's port proxy accepts a connection itself and can hold it open
// while the container behind it goes away. The read before the attempt
// still finds the container running.
#[test]
fn a_container_that_exits_while_dockers_proxy_holds_the_connection_open_has_ended_with_its_code() {
    let (outcome, code, _) = wait_with(PATIENCE, &Cancel::new(), &|read| match read {
        0 => Seen::Running,
        _ => Seen::Ended(Some(3)),
    });

    assert_eq!(outcome, Outcome::Ended);
    assert_eq!(code, Some(3));
}

// The reads after the pass fail at first, so the only read that found the
// container running began before the pass.
#[test]
fn a_read_from_before_the_port_answered_does_not_make_the_container_ready() {
    let (outcome, code, reads) = wait_with(PATIENCE, &Cancel::new(), &|read| match read {
        0 => Seen::Running,
        1 | 2 => Seen::Unsure,
        _ => Seen::Ended(Some(3)),
    });

    assert_eq!(outcome, Outcome::Ended);
    assert_eq!(code, Some(3));
    assert_eq!(reads, 4);
}

#[test]
fn a_container_whose_every_read_after_the_port_answered_fails_is_not_ready_at_the_deadline() {
    let patience = Duration::from_secs(2);

    let (outcome, _, _) = wait_with(patience, &Cancel::new(), &|read| match read {
        0 => Seen::Running,
        _ => Seen::Unsure,
    });

    // The time waited counts from the start of the wait and not from the
    // answer of the port.
    assert!(
        matches!(outcome, Outcome::NotReady { waited, .. } if waited >= patience),
        "{outcome:?}"
    );
}

#[test]
fn a_cancel_ends_the_wait_for_a_read_after_the_port_answered() {
    let cancel = Cancel::new();

    let (outcome, _, reads) = wait_with(PATIENCE, &cancel, &|read| {
        if read > 0 {
            cancel.cancel();
        }
        match read {
            0 => Seen::Running,
            _ => Seen::Unsure,
        }
    });

    assert_eq!(outcome, Outcome::Cancelled);
    assert_eq!(reads, 2);
}

#[test]
fn a_container_that_a_read_after_the_port_answered_found_running_is_ready() {
    let (outcome, _, reads) = wait_with(PATIENCE, &Cancel::new(), &|_| Seen::Running);

    assert_eq!(outcome, Outcome::Ready);
    assert_eq!(reads, 2);
}

// A port that sends data at once answers within the interval between two
// reads, and the read after its answer does not wait for that interval.
#[test]
fn a_watcher_asked_to_read_next_reads_at_once() {
    let reads = Cell::new(0);
    let read = || {
        reads.set(reads.get() + 1);
        Seen::Running
    };
    let watcher = Watcher::new(read);

    assert!(!watcher.ended());
    let answered = now();
    watcher.read_next();
    assert!(!watcher.ended());

    assert_eq!(reads.get(), 2);
    assert!(watcher.running_since().unwrap() >= answered);
}

/// A command inside the container that succeeds.
struct Succeeds;

impl ProbeExec for Succeeds {
    fn exec(&self, _: &[String], _: Duration, _: &Cancel) -> io::Result<CommandEnd> {
        Ok(CommandEnd::Exited { code: Some(0) })
    }
}

// A command, an HTTP response and a log line come from inside the
// container, so they need no read after the pass.
#[test]
fn a_command_that_passed_inside_the_container_makes_it_ready_without_another_read() {
    let reads = Cell::new(0);
    let read = || {
        reads.set(reads.get() + 1);
        Seen::Running
    };
    let watcher = Watcher::new(read);
    let run = ["true".to_owned()];
    let probe = Probe::new(ProbeCheck::Command { run: run.to_vec() });

    let outcome = wait_for(
        &probe,
        &mut Check::Command {
            run: &run,
            exec: &Succeeds,
        },
        now() + PATIENCE,
        &watcher,
        &Cancel::new(),
    );

    assert_eq!(outcome, Outcome::Ready);
    assert_eq!(reads.get(), 1);
}
