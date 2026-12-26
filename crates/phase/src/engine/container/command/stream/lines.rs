//! Queueing the pieces of a program's output for the calling thread, and
//! cutting them into lines.

use std::ops::ControlFlow;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender, TrySendError};
use std::time::Duration;

use super::MOST_LINE_BYTES;

/// A piece of output that the run read, with whether it came from standard
/// error.
type Piece = (bool, Vec<u8>);

/// How many pieces of output the queue between the run and the calling
/// thread holds before a copy waits for room. A piece is one read of a
/// pipe, at most 8 KiB, so the queue holds at most 16 MiB.
pub(super) const QUEUE_PIECES: usize = 2048;

/// What the queue between the run and the calling thread has held: the
/// bytes it holds now, the most it has held, and whether a send has
/// waited for room. The tests read the last two to show the bound.
#[derive(Debug, Default)]
pub(super) struct Gauge {
    queued: AtomicUsize,
    peak: AtomicUsize,
    waited: AtomicBool,
}

impl Gauge {
    /// Returns the most bytes that the queue has held, counting the piece
    /// that a send holds while it waits and the piece that the receiver
    /// has just taken.
    #[cfg(test)]
    pub(super) fn peak(&self) -> usize {
        self.peak.load(Ordering::Relaxed)
    }

    /// Returns true once a send has waited for room in the queue.
    #[cfg(test)]
    pub(super) fn waited(&self) -> bool {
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
pub(super) fn queue() -> (QueueSender, QueueReceiver) {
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
pub(super) struct QueueSender {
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
pub(super) struct QueueReceiver {
    receiver: Receiver<Piece>,
    pub(super) gauge: Arc<Gauge>,
}

impl QueueReceiver {
    /// Takes the next piece, waiting at most `wait`, or with no limit for
    /// `None`.
    pub(super) fn recv(&self, wait: Option<Duration>) -> Result<Piece, RecvTimeoutError> {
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

/// Returns the copy function of one output stream, which sends each piece
/// to `sender` marked with `is_stderr`, and drops it once the receiver is
/// gone.
pub(super) fn copy_to(
    is_stderr: bool,
    sender: QueueSender,
) -> impl Fn(&[u8]) + Send + Sync + 'static {
    move |piece| sender.send((is_stderr, piece.to_vec()))
}

/// The bytes of one stream that do not yet make a whole line.
#[derive(Debug, Default)]
pub(super) struct Lines {
    /// The bytes after the last line passed.
    pending: Vec<u8>,
}

impl Lines {
    /// Adds `bytes` to the pending bytes and passes each whole line to
    /// `line`, without its line ending, until `line` breaks. A line longer
    /// than [`MOST_LINE_BYTES`] goes in parts. At the stream's `end`, the
    /// pending bytes pass as the last line.
    pub(super) fn pass(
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
