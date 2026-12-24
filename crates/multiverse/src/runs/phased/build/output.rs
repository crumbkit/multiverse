//! The queue that carries a build's output from phase's readers to the
//! admission's stream, as the build module's docs describe.

use std::collections::VecDeque;
use std::io::{self, Write};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, mpsc};
use std::time::{Duration, Instant};

use phase::Cancel;

use crate::clock;

/// How long a build's output may take to reach the admission's stream once
/// phase has returned. It passes only when the stream has stopped
/// accepting writes.
pub(super) const OUTPUT_GRACE: Duration = Duration::from_secs(2);

/// The most bytes of a build's output that wait for the admission's stream.
pub(super) const MOST_QUEUED: usize = 1024 * 1024;

/// How often a reader that waits for room in a full queue checks the
/// deadline and the cancel flag.
const ROOM_CHECK: Duration = Duration::from_millis(50);

/// The queue between phase's readers of a build's output and the thread
/// that writes it to the admission's stream, as the module docs describe.
pub(super) struct BuildOutput {
    /// The output that waits for the stream.
    queue: Mutex<Queued>,
    /// Signalled when output is added, taken or the queue closes.
    changed: Condvar,
    /// Closes when the thread ends.
    ended: Mutex<mpsc::Receiver<()>>,
}

/// The output that waits for the admission's stream.
#[derive(Default)]
struct Queued {
    /// The chunks, oldest first.
    chunks: VecDeque<Vec<u8>>,
    /// The bytes of all the chunks.
    bytes: usize,
    /// Whether no more output comes.
    closed: bool,
}

impl BuildOutput {
    /// Starts the thread that writes the queue's output to `writer`.
    ///
    /// # Errors
    ///
    /// Returns the error of spawning the thread.
    pub(super) fn start(writer: Box<dyn Write + Send>) -> io::Result<Arc<Self>> {
        let (done, ended) = mpsc::channel::<()>();
        let output = Arc::new(Self {
            queue: Mutex::new(Queued::default()),
            changed: Condvar::new(),
            ended: Mutex::new(ended),
        });
        let queue = Arc::clone(&output);
        std::thread::Builder::new()
            .name("mxv-build-output".to_owned())
            .spawn(move || {
                queue.write_all(writer);
                drop(done);
            })?;
        Ok(output)
    }

    /// Returns the queue, whose data stays usable after a panic.
    fn queued(&self) -> MutexGuard<'_, Queued> {
        // BASE-50: each holder adds or takes one whole chunk together with
        // its count, or sets `closed`, in one step, so a panic while the
        // lock is held leaves no half-changed queue.
        self.queue.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Adds `bytes` to the queue. While the queue is full it waits for room
    /// until `deadline` passes or `cancel` is set, and then drops `bytes`.
    pub(super) fn add(&self, bytes: Vec<u8>, deadline: Instant, cancel: &Cancel) {
        let mut queued = self.queued();
        loop {
            if queued.closed {
                return;
            }
            if queued.bytes == 0 || queued.bytes.saturating_add(bytes.len()) <= MOST_QUEUED {
                queued.bytes = queued.bytes.saturating_add(bytes.len());
                queued.chunks.push_back(bytes);
                self.changed.notify_all();
                return;
            }
            if clock::now() >= deadline || cancel.is_cancelled() {
                return;
            }
            // BASE-50: as in `queued`.
            queued = self
                .changed
                .wait_timeout(queued, ROOM_CHECK)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    /// Closes the queue, and waits for the thread to write what it holds,
    /// for at most [`OUTPUT_GRACE`]. A stream that has stopped accepting
    /// writes keeps the thread, which goes on until mxv exits.
    pub(super) fn finish(&self) {
        self.queued().closed = true;
        self.changed.notify_all();
        // BASE-50: the lock guards only the receiver, which a panic cannot
        // leave half-changed.
        let ended = self.ended.lock().unwrap_or_else(PoisonError::into_inner);
        let _ = ended.recv_timeout(OUTPUT_GRACE);
    }

    /// Writes each chunk of the queue to `writer`, oldest first, until the
    /// queue is closed and empty. A write that fails is ignored, so a
    /// closed standard error does not end the build.
    fn write_all(&self, mut writer: Box<dyn Write + Send>) {
        loop {
            let chunk = {
                let mut queued = self.queued();
                while queued.chunks.is_empty() && !queued.closed {
                    // BASE-50: as in `queued`.
                    queued = self
                        .changed
                        .wait(queued)
                        .unwrap_or_else(PoisonError::into_inner);
                }
                let Some(chunk) = queued.chunks.pop_front() else {
                    return;
                };
                queued.bytes = queued.bytes.saturating_sub(chunk.len());
                self.changed.notify_all();
                chunk
            };
            drop(writer.write_all(&chunk));
            drop(writer.flush());
        }
    }
}
