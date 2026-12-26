//! The keeper's own start: it takes a session of its own, reads its
//! specification and then `go`, starts its signal thread, its log and its
//! record writer, and hands over to the supervision of the app.

use std::io::{BufReader, Read, Write};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;

use signal_hook::consts::{SIGINT, SIGPIPE, SIGTERM};
use signal_hook::iterator::Signals;

use super::{Event, Supervisor};
use crate::clock::now;
use crate::engine::keeper::logfile::{Diagnostics, diagnostic_log, open_append};
use crate::engine::keeper::recorder::{Hurry, RECORD_LOCK_WAIT, Recorder};
use crate::engine::keeper::spec::{
    Handshake, KeeperSpec, keeper_group, read_go, read_spec, write_handshake,
};
use crate::engine::keeper::{KeeperArgs, KeeperEnvironment, KeeperExit};
use crate::env::EnvironmentSource;
use crate::printable::in_quotes;

/// Runs the keeper in a session of its own, as
/// [`crate::engine::keeper::run`] says.
pub(crate) fn run(
    args: &KeeperArgs,
    environment: KeeperEnvironment,
    source: &dyn EnvironmentSource,
    input: impl Read,
    output: impl Write,
) -> KeeperExit {
    // A new session leaves the group and the terminal of the engine that
    // started the keeper, so a hangup or Ctrl-C there never reaches it.
    // The engine starts the keeper as no group's leader, so it succeeds.
    // A keeper that already leads a group, such as one started by hand
    // from a shell, cannot lead a new session, and refuses to run.
    if let Err(error) = rustix::process::setsid() {
        write_handshake(
            output,
            &Handshake::Refused(format!(
                "the keeper cannot start a session of its own: {error}"
            )),
        );
        return KeeperExit::BadInput;
    }
    // The engine closes its end of the keeper's standard output once it
    // stops reading, and the end line may come after that. With `SIGPIPE`
    // at its default, that write would end the keeper. A handler of its
    // own makes the write fail with `EPIPE` instead, which the keeper
    // ignores, and unlike an ignored signal it reverts to the default in
    // the app when the app's program starts. signal-hook chains a SIGPIPE
    // handler that the program linking phase installed earlier, so that
    // handler still runs, but the program should not rely on it to change
    // what a write to a closed pipe does in the keeper.
    if let Err(error) = signal_hook::flag::register(SIGPIPE, Arc::new(AtomicBool::new(false))) {
        write_handshake(
            output,
            &Handshake::Unstartable(format!("the keeper cannot handle SIGPIPE: {error}")),
        );
        return KeeperExit::Unstartable;
    }
    keep(args, environment, source, input, output)
}

/// Runs the keeper in the session it has, which a test can call within its
/// own process.
pub(crate) fn keep(
    args: &KeeperArgs,
    mut environment: KeeperEnvironment,
    source: &dyn EnvironmentSource,
    input: impl Read,
    output: impl Write,
) -> KeeperExit {
    let mut input = BufReader::new(input);
    let spec = match read_spec(&mut input) {
        Ok(spec) => spec,
        Err(reason) => {
            write_handshake(output, &Handshake::Refused(reason));
            return KeeperExit::BadInput;
        }
    };
    environment.retain(&spec.resolved);
    let diagnostics = Diagnostics::open(&diagnostic_log(&spec.log, args.app(), args.process()));
    diagnostics.note(&format!(
        "keeper {} started for {}/{} in group {}",
        std::process::id(),
        args.app(),
        args.process(),
        keeper_group()
    ));
    // The engine writes `go` once the run record names this keeper, so
    // that no app exists that the record does not lead back to. A keeper
    // whose engine died first sees the end of its input and starts nothing.
    if read_go(&mut input).is_err() {
        diagnostics.note("the engine did not say go, so the keeper starts no app");
        return KeeperExit::Withheld;
    }
    drop(input);
    let exit = start_and_supervise(args, &environment, source, &spec, &diagnostics, output);
    diagnostics.note(&format!("keeper exits with {exit:?} ({})", exit.code()));
    exit
}

/// Starts the signal thread, the app's log and the record writer, then
/// supervises the app.
fn start_and_supervise(
    args: &KeeperArgs,
    environment: &KeeperEnvironment,
    source: &dyn EnvironmentSource,
    spec: &KeeperSpec,
    diagnostics: &Diagnostics,
    output: impl Write,
) -> KeeperExit {
    let (sender, events) = mpsc::channel();
    if let Err(error) = watch_signals(sender.clone()) {
        let reason = format!("the keeper cannot receive signals: {error}");
        diagnostics.note(&reason);
        write_handshake(output, &Handshake::Unstartable(reason));
        return KeeperExit::Unstartable;
    }
    let log = match open_append(&spec.log) {
        Ok(log) => log,
        Err(error) => {
            let reason = format!(
                "the log {} cannot be opened: {error}",
                in_quotes(&spec.log.display())
            );
            diagnostics.note(&reason);
            write_handshake(output, &Handshake::Unstartable(reason));
            return KeeperExit::Unstartable;
        }
    };
    let recorded = sender.clone();
    let recorder = Recorder::start(args, diagnostics.clone(), move || {
        let _ = recorded.send(Event::Recorded);
    });
    let mut supervisor = Supervisor {
        args,
        environment,
        source,
        spec,
        log,
        sender,
        events,
        recorder: &recorder,
        diagnostics,
    };
    let exit = supervisor.supervise(output);
    let Supervisor { events, .. } = supervisor;
    let hurry = recorder.close();
    await_records(&events, exit, &hurry, diagnostics);
    exit
}

/// Waits for the record writer to write its last changes. A stop request
/// comes from an operation such as `down`, which usually holds the
/// lifecycle lock and records the stop itself. So after one the keeper
/// tells the writer to hurry: the writer tries the lock once more without
/// waiting, writes its changes when the lock is free, and drops them when
/// another operation holds it. After any other end nothing else records
/// how the app ended, so the keeper waits as long as the writer waits for
/// the lock, unless a stop request comes meanwhile.
fn await_records(
    events: &Receiver<Event>,
    exit: KeeperExit,
    hurry: &Hurry,
    diagnostics: &Diagnostics,
) {
    diagnostics.note("the keeper waits for its last record writes");
    if exit == KeeperExit::Stopped {
        hurry.now();
    }
    let deadline = now() + RECORD_LOCK_WAIT;
    loop {
        match events.recv_timeout(deadline.saturating_duration_since(now())) {
            Ok(Event::Recorded) | Err(RecvTimeoutError::Disconnected) => return,
            Ok(Event::Stop) => hurry.now(),
            Ok(Event::Ended(_)) => {}
            Err(RecvTimeoutError::Timeout) => {
                diagnostics.note("the keeper exits before its last record writes");
                return;
            }
        }
    }
}

/// Starts the thread that turns the keeper's `TERM` and `INT` into stop
/// requests.
fn watch_signals(sender: Sender<Event>) -> std::io::Result<()> {
    let mut signals = Signals::new([SIGTERM, SIGINT])?;
    thread::spawn(move || {
        for _ in signals.forever() {
            if sender.send(Event::Stop).is_err() {
                break;
            }
        }
    });
    Ok(())
}
