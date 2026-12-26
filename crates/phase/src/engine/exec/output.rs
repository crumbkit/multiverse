//! Joining the pieces of a command's output into whole lines.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};

use super::request::ExecOutput;

/// The most bytes of one stream that [`Joiner`] holds while it waits for
/// the end of a line. A longer line is given in parts.
const MOST_PENDING: usize = 64 * 1024;

/// One output stream of a command.
#[derive(Clone, Copy, Debug)]
pub(super) enum Stream {
    /// Standard output.
    Out,
    /// Standard error.
    Err,
}

/// Joins the chunks of a command's two output streams into whole lines,
/// and gives them to one output function, one call at a time.
///
/// A call of the output function that panics is caught, and the joiner
/// calls the function no more, so the command runs to its end with its
/// output dropped, and [`run`] reports the panic once it has been reaped.
///
/// [`run`]: super::run
pub(super) struct Joiner {
    /// The output function, which the lock lets one thread call at a time.
    output: Mutex<ExecOutput>,
    /// Whether a call of the output function panicked.
    panicked: AtomicBool,
    /// The bytes of standard output after its last line end.
    out: Mutex<Vec<u8>>,
    /// The bytes of standard error after its last line end.
    err: Mutex<Vec<u8>>,
}

impl Joiner {
    /// Returns a joiner that gives its lines to `output`.
    pub(super) fn new(output: ExecOutput) -> Self {
        Self {
            output: Mutex::new(output),
            panicked: AtomicBool::new(false),
            out: Mutex::new(Vec::new()),
            err: Mutex::new(Vec::new()),
        }
    }

    /// Adds `chunk` of `stream`, and gives the output function every line
    /// of the stream that has ended, or the whole pending text once it
    /// passes [`MOST_PENDING`].
    pub(super) fn add(&self, stream: Stream, chunk: &[u8]) {
        let mut pending = self.pending(stream);
        pending.extend_from_slice(chunk);
        let whole = if pending.len() > MOST_PENDING {
            pending.len()
        } else {
            match pending.iter().rposition(|byte| *byte == b'\n') {
                Some(last) => last + 1,
                None => return,
            }
        };
        let lines: Vec<u8> = pending.drain(..whole).collect();
        drop(pending);
        self.give(&lines);
    }

    /// Gives the output function what each stream holds after its last
    /// line end, with a line end added, standard output first, so the last
    /// lines of the two streams do not run together.
    pub(super) fn finish(&self) {
        for stream in [Stream::Out, Stream::Err] {
            let mut rest = std::mem::take(&mut *self.pending(stream));
            if !rest.is_empty() {
                rest.push(b'\n');
                self.give(&rest);
            }
        }
    }

    /// Returns the pending bytes of `stream`.
    fn pending(&self, stream: Stream) -> std::sync::MutexGuard<'_, Vec<u8>> {
        let pending = match stream {
            Stream::Out => &self.out,
            Stream::Err => &self.err,
        };
        // BASE-50: each holder appends or takes bytes in one step, so a
        // panic of the output function, which runs after the lock is
        // released, leaves no half-changed buffer.
        pending.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Reports whether a call of the output function panicked.
    pub(super) fn panicked(&self) -> bool {
        self.panicked.load(Ordering::SeqCst)
    }

    /// Calls the output function with `bytes`, while no other thread does,
    /// unless an earlier call panicked. A call that panics is caught and
    /// recorded.
    fn give(&self, bytes: &[u8]) {
        // BASE-50: the lock guards no data, only the order of the calls, so
        // a call that panicked leaves nothing to repair.
        let output = self.output.lock().unwrap_or_else(PoisonError::into_inner);
        if self.panicked() {
            return;
        }
        // The function is not called again after a panic, so no state that
        // the panic left half-changed is seen again.
        if catch_unwind(AssertUnwindSafe(|| output(bytes))).is_err() {
            self.panicked.store(true, Ordering::SeqCst);
        }
    }
}
