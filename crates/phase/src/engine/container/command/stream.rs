//! Streaming the lines that a `docker` command prints, such as `docker
//! logs`, to a caller that acts on each line as it arrives.

use std::ffi::OsStr;
use std::ops::ControlFlow;
use std::process::{Command, ExitStatus};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender, TrySendError};
use std::thread;
use std::time::Duration;

use crumbkit_process::{Capture, ChildFinished, Outcome, RunError, RunOptions, Scope};

use super::answer::{run_cause, start_failure};
use crate::cancel::Cancel;
use crate::clock::now;
use crate::engine::container::ContainerError as Error;
use crate::exit::exit_status;

#[cfg(test)]
mod tests;

/// What [`stream_with_ticks`] passes its caller: a line with whether it
/// came from standard error, or `None` when the program printed nothing
/// for the tick.
pub(crate) type StreamEvent<'a> = Option<(bool, &'a str)>;

/// What ends and paces a [`stream_with_ticks`] besides the program's own
/// exit and the caller's break.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Watch<'a> {
    /// How long the program may print nothing before phase stops it, or
    /// `None` for no limit.
    pub(crate) idle: Option<Duration>,
    /// How long the program may print nothing before the caller hears of
    /// it, or `None` for never.
    pub(crate) tick: Option<Duration>,
    /// The caller's flag, which stops the program once it is set.
    pub(crate) cancel: Option<&'a Cancel>,
}

/// The most bytes of one line that [`stream_with_ticks`] passes at once. A
/// longer line comes out in parts of at most this many bytes, as the host
/// log follower splits one. A part never ends inside a UTF-8 character:
/// the bytes of a character that the bound cuts start the next part.
pub(crate) const MOST_LINE_BYTES: usize = 1024 * 1024;

/// How often [`stream_with_ticks`] looks at the caller's cancel flag when
/// it has no tick.
const CANCEL_POLL: Duration = Duration::from_millis(250);

/// A piece of output that the run read, with whether it came from standard
/// error.
type Piece = (bool, Vec<u8>);

/// How many pieces of output the queue between the run and the calling
/// thread holds before a copy waits for room. A piece is one read of a
/// pipe, at most 8 KiB, so the queue holds at most 16 MiB.
const QUEUE_PIECES: usize = 2048;

/// What the queue between the run and the calling thread has held: the
/// bytes it holds now, the most it has held, and whether a send has
/// waited for room. The tests read the last two to show the bound.
#[derive(Debug, Default)]
struct Gauge {
    queued: AtomicUsize,
    peak: AtomicUsize,
    waited: AtomicBool,
}

impl Gauge {
    /// Returns the most bytes that the queue has held, counting the piece
    /// that a send holds while it waits and the piece that the receiver
    /// has just taken.
    #[cfg(test)]
    fn peak(&self) -> usize {
        self.peak.load(Ordering::Relaxed)
    }

    /// Returns true once a send has waited for room in the queue.
    #[cfg(test)]
    fn waited(&self) -> bool {
        self.waited.load(Ordering::Relaxed)
    }

    /// Counts `bytes` more in the queue.
    fn add(&self, bytes: usize) {
        let queued = self.queued.fetch_add(bytes, Ordering::Relaxed) + bytes;
        self.peak.fetch_max(queued, Ordering::Relaxed);
    }

    /// Counts `bytes` fewer in the queue.
    fn take(&self, bytes: usize) {
        self.queued.fetch_sub(bytes, Ordering::Relaxed);
    }
}

/// Returns the two ends of the queue that carries pieces of output from the
/// run to the calling thread.
fn queue() -> (QueueSender, QueueReceiver) {
    let (sender, receiver) = mpsc::sync_channel(QUEUE_PIECES);
    let gauge = Arc::new(Gauge::default());
    (
        QueueSender {
            sender,
            gauge: Arc::clone(&gauge),
        },
        QueueReceiver { receiver, gauge },
    )
}

/// The end of the queue that the run's copies send to.
#[derive(Clone, Debug)]
struct QueueSender {
    sender: SyncSender<Piece>,
    gauge: Arc<Gauge>,
}

impl QueueSender {
    /// Sends `piece`, waiting while the queue is full, and drops it once
    /// the receiver is gone.
    fn send(&self, piece: Piece) {
        let bytes = piece.1.len();
        self.gauge.add(bytes);
        let sent = match self.sender.try_send(piece) {
            Ok(()) => Ok(()),
            Err(TrySendError::Full(piece)) => {
                self.gauge.waited.store(true, Ordering::Relaxed);
                self.sender.send(piece).map_err(drop)
            }
            Err(TrySendError::Disconnected(_)) => Err(()),
        };
        if sent.is_err() {
            self.gauge.take(bytes);
        }
    }
}

/// The end of the queue that the calling thread takes pieces from.
#[derive(Debug)]
struct QueueReceiver {
    receiver: Receiver<Piece>,
    gauge: Arc<Gauge>,
}

impl QueueReceiver {
    /// Takes the next piece, waiting at most `wait`, or with no limit for
    /// `None`.
    fn recv(&self, wait: Option<Duration>) -> Result<Piece, RecvTimeoutError> {
        let piece = match wait {
            Some(wait) => self.receiver.recv_timeout(wait),
            None => self
                .receiver
                .recv()
                .map_err(|_| RecvTimeoutError::Disconnected),
        }?;
        self.gauge.take(piece.1.len());
        Ok(piece)
    }
}

/// Runs `<program> <args>`, where `program` is the `docker` program, with
/// no input, and passes each line it prints to `event` as `Some`, with
/// whether it printed it on standard error, until it exits or `event`
/// breaks. It returns how the program exited, or `None` when `event`
/// broke. A line is read as UTF-8, with each byte that is not replaced,
/// and without its line ending. With `watch.idle`, phase stops the program
/// when it prints nothing for that long, as docker does when its daemon
/// hangs. A follow of a container's log passes no `idle`, because it lasts
/// as long as the container runs or the reader reads.
///
/// With `watch.tick`, it also passes `None` to `event` each time the
/// program prints nothing for that long, so the caller can act on a quiet
/// stream, such as by passing a line that it held back.
///
/// `event` runs on the calling thread only. `crumbkit_process::run` runs
/// the program on a thread of its own and hands each piece of output to
/// the calling thread, which cuts it into lines.
///
/// The program leads a process group of its own, so a signal that the
/// terminal sends to the caller's foreground group, such as SIGINT from
/// Ctrl-C, does not reach it; the caller sets `watch.cancel` instead. When
/// `event` breaks, the idle time passes, `watch.cancel` is set or `event`
/// panics, crumbkit-process kills the program's group, which holds a child
/// that a `docker` wrapper started without exec, reaps the program, and
/// reads its output for at most one second more. A process that leaves the
/// group, as one that calls `setsid` does, is not stopped.
///
/// # Errors
///
/// Returns [`Error::Missing`] when `program` does not exist,
/// [`Error::Failed`] with the timed-out cause when the program was idle for
/// `idle`, [`Error::Cancelled`] once `watch.cancel` is set, and
/// [`Error::Failed`] when it cannot start or cannot be waited for.
pub(crate) fn stream_with_ticks<I, S>(
    program: &OsStr,
    args: I,
    operation: &'static str,
    watch: Watch<'_>,
    event: &mut dyn FnMut(StreamEvent<'_>) -> ControlFlow<()>,
) -> Result<Option<ExitStatus>, Error>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    #[expect(
        clippy::disallowed_methods,
        reason = "crates/phase/src/engine/container/command/stream.rs belongs to the module that runs docker (PROC-1)"
    )]
    let mut command = Command::new(program);
    command.args(args).env("LC_ALL", "C");
    let mut streaming = Streaming::start(command)
        .map_err(|source| Error::failed(operation, None, source.to_string()))?;
    let ended = streaming.pass(watch, event);
    let ran = streaming.finish(ended != Ended::Exited);
    let ran = match ran {
        Ok(ran) => ran,
        Err(_) => {
            return Err(Error::failed(
                operation,
                None,
                "phase's run of docker stopped unexpectedly".to_owned(),
            ));
        }
    };
    match (ended, ran) {
        (Ended::Idled, _) => Err(Error::timed_out(
            operation,
            format!(
                "docker printed nothing for {} seconds, so phase stopped it",
                watch.idle.unwrap_or_default().as_secs()
            ),
        )),
        (Ended::Cancelled, _) => Err(Error::Cancelled { operation }),
        (_, Err(RunError::Start(source))) => Err(start_failure(operation, source)),
        (_, Err(error)) => Err(Error::failed(operation, None, run_cause(&error))),
        (Ended::Broke, Ok(_)) => Ok(None),
        (Ended::Exited, Ok(finished)) => match finished.outcome() {
            Outcome::Ended(status) => Ok(Some(exit_status(status))),
            // The run has no deadline, and only `finish` stops it.
            Outcome::TimedOut | Outcome::Stopped(_) => Err(Error::Cancelled { operation }),
            _ => Err(Error::Cancelled { operation }),
        },
    }
}

/// How the calling thread stopped passing lines.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ended {
    /// The program exited and the run read all of its output.
    Exited,
    /// The caller's `event` broke.
    Broke,
    /// The program printed nothing for the idle time.
    Idled,
    /// The caller's cancel flag was set.
    Cancelled,
}

/// The run of a streamed program on a thread of its own, which
/// [`Streaming::finish`] ends, or dropping it ends when the caller unwinds.
struct Streaming {
    /// The pieces of output that the run reads, until `finish` drops it.
    receiver: Option<QueueReceiver>,
    /// The cancel that stops the run.
    stop: crumbkit_process::Cancel,
    /// The thread that runs the program, until `finish` joins it.
    runner: Option<thread::JoinHandle<Result<ChildFinished, RunError>>>,
}

/// The run's result as the thread that ran it ended: `Err` when it
/// panicked.
type Joined = thread::Result<Result<ChildFinished, RunError>>;

impl Streaming {
    /// Starts the thread that runs `command` in a process group of its own,
    /// and copies each piece of its output to the receiver.
    ///
    /// The queue between the run and the calling thread holds at most
    /// [`QUEUE_PIECES`] pieces, 16 MiB. While it is full, a copy waits, so
    /// the program waits on its full pipe and phase's memory stays bounded
    /// however slowly the caller takes lines. The bound loses no output:
    /// when a copy waits past crumbkit-process's drain deadline, one second
    /// after the program exits, each reader then takes what its pipe still
    /// holds, up to 1 MiB, which covers a pipe of the default 64 KiB.
    fn start(command: Command) -> std::io::Result<Self> {
        let (sender, receiver) = queue();
        let stop = crumbkit_process::Cancel::new();
        // no limit: a follow of a container's log lasts as long as the
        // container runs or the reader reads, and `finish` stops the program
        // when the idle time passes, the caller cancels or the reader stops.
        let options = RunOptions::new()
            .stdout(Capture::tail(0))
            .stderr(Capture::tail(0))
            .stdout_copy(copy_to(false, sender.clone()))
            .stderr_copy(copy_to(true, sender))
            .scope(Scope::Group)
            .cancel(&stop);
        let runner = thread::Builder::new()
            .name("phase-docker-stream".to_owned())
            .spawn(move || {
                #[expect(
                    clippy::disallowed_methods,
                    reason = "crates/phase/src/engine/container/command/stream.rs belongs to the module that runs docker (PROC-1)"
                )]
                let ran = crumbkit_process::run(command, &options);
                // The copies hold the senders, so the receiver ends once the
                // settings drop here.
                drop(options);
                ran
            })?;
        Ok(Self {
            receiver: Some(receiver),
            stop,
            runner: Some(runner),
        })
    }

    /// Passes the lines of the program's output to `event` until the
    /// program's output ends, `event` breaks, the idle time passes or the
    /// caller's flag is set, and returns which.
    fn pass(
        &self,
        watch: Watch<'_>,
        event: &mut dyn FnMut(StreamEvent<'_>) -> ControlFlow<()>,
    ) -> Ended {
        let Some(receiver) = &self.receiver else {
            return Ended::Exited;
        };
        let cancelled = || watch.cancel.is_some_and(Cancel::is_cancelled);
        // The unfinished lines of standard output and of standard error.
        let (mut out, mut err) = (Lines::default(), Lines::default());
        let mut last_line = now();
        loop {
            if cancelled() {
                return Ended::Cancelled;
            }
            let wait = [
                watch
                    .idle
                    .map(|idle| idle.saturating_sub(last_line.elapsed())),
                watch.tick,
                watch.cancel.map(|_| CANCEL_POLL),
            ]
            .into_iter()
            .flatten()
            .min();
            let waited_from = now();
            let received = receiver.recv(wait);
            let passed = match received {
                Ok((is_stderr, piece)) => {
                    let lines = if is_stderr { &mut err } else { &mut out };
                    lines.pass(&piece, false, &mut |text| {
                        last_line = now();
                        event(Some((is_stderr, text)))
                    })
                }
                Err(RecvTimeoutError::Timeout) => {
                    if cancelled() {
                        return Ended::Cancelled;
                    }
                    if watch.idle.is_some_and(|idle| last_line.elapsed() >= idle) {
                        return Ended::Idled;
                    }
                    if watch.tick.is_some_and(|tick| waited_from.elapsed() >= tick) {
                        event(None)
                    } else {
                        ControlFlow::Continue(())
                    }
                }
                Err(RecvTimeoutError::Disconnected) => {
                    // The output has ended, so each unfinished line is
                    // whole.
                    for (is_stderr, lines) in [(false, &mut out), (true, &mut err)] {
                        let flushed =
                            lines.pass(&[], true, &mut |text| event(Some((is_stderr, text))));
                        if flushed.is_break() {
                            return Ended::Broke;
                        }
                    }
                    return Ended::Exited;
                }
            };
            if passed.is_break() {
                return Ended::Broke;
            }
        }
    }

    /// Drops the receiver, so that each later copy drops its piece, stops the program's group when `stop`, and joins the thread that
    /// runs it, which returns once the program is reaped and its output
    /// read.
    fn finish(&mut self, stop: bool) -> Joined {
        drop(self.receiver.take());
        if stop {
            self.stop.cancel();
        }
        self.runner.take().map_or_else(
            || Ok(Err(RunError::Run(std::io::Error::other("joined twice")))),
            thread::JoinHandle::join,
        )
    }
}

impl Drop for Streaming {
    fn drop(&mut self) {
        if self.runner.is_some() {
            let _ = self.finish(true);
        }
    }
}

/// Returns the copy function of one output stream, which sends each piece
/// to `sender` marked with `is_stderr`, and drops it once the receiver is
/// gone.
fn copy_to(is_stderr: bool, sender: QueueSender) -> impl Fn(&[u8]) + Send + Sync + 'static {
    move |piece| sender.send((is_stderr, piece.to_vec()))
}

/// The bytes of one stream that do not yet make a whole line.
#[derive(Debug, Default)]
struct Lines {
    /// The bytes after the last line passed.
    pending: Vec<u8>,
}

impl Lines {
    /// Adds `bytes` to the pending bytes and passes each whole line to
    /// `line`, without its line ending, until `line` breaks. A line longer
    /// than [`MOST_LINE_BYTES`] goes in parts. At the stream's `end`, the
    /// pending bytes pass as the last line.
    fn pass(
        &mut self,
        bytes: &[u8],
        end: bool,
        line: &mut dyn FnMut(&str) -> ControlFlow<()>,
    ) -> ControlFlow<()> {
        self.pending.extend_from_slice(bytes);
        let mut start = 0;
        let flow = loop {
            let rest = self.pending.get(start..).unwrap_or_default();
            let window = rest.get(..MOST_LINE_BYTES).unwrap_or(rest);
            let (part, used) = if let Some(at) = window.iter().position(|byte| *byte == b'\n') {
                let part = rest.get(..at).unwrap_or_default();
                (part.strip_suffix(b"\r").unwrap_or(part), at + 1)
            } else if rest.len() >= MOST_LINE_BYTES {
                let cut = cut_character_start(window);
                (window.get(..cut).unwrap_or(window), cut)
            } else if end && !rest.is_empty() {
                (rest, rest.len())
            } else {
                break ControlFlow::Continue(());
            };
            start += used;
            if line(&String::from_utf8_lossy(part)).is_break() {
                break ControlFlow::Break(());
            }
        };
        self.pending.drain(..start);
        flow
    }
}

/// Returns where the UTF-8 character that `bytes` ends inside starts, or
/// the length of `bytes` when it ends with a whole character or with bytes
/// that are not UTF-8.
fn cut_character_start(bytes: &[u8]) -> usize {
    let from = bytes.len().saturating_sub(3);
    let Some((lead, &byte)) = bytes
        .iter()
        .enumerate()
        .skip(from)
        .rev()
        .find(|(_, byte)| *byte & 0b1100_0000 != 0b1000_0000)
    else {
        return bytes.len();
    };
    let width = match byte {
        0b1100_0000..=0b1101_1111 => 2,
        0b1110_0000..=0b1110_1111 => 3,
        0b1111_0000..=0b1111_0111 => 4,
        _ => 1,
    };
    if lead + width > bytes.len() && lead > 0 {
        lead
    } else {
        bytes.len()
    }
}
