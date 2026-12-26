//! Reads an HTTP answer within a deadline: its status line, and for a check
//! with JSON expectations its headers and a bounded body, decoding chunked
//! transfer coding itself.

use std::io::{self, Read};
use std::net::TcpStream;
use std::time::{Duration, Instant};

use super::{exchange, left};
use crate::cancel::Cancel;
use crate::engine::probe::{Failure, MOST_BODY_BYTES, MOST_RESPONSE_BYTES};

/// The longest that one read of a response blocks, so the read notices a
/// cancel or its deadline in good time.
pub(super) const READ_SLICE: Duration = Duration::from_millis(50);

/// The most bytes of one chunk-size line of a chunked body, with its
/// extensions and line end. A longer line fails the attempt with
/// [`Failure::BadBody`].
const MOST_CHUNK_LINE_BYTES: usize = 1024;

/// The most bytes that one read of a response asks for.
const READ_PIECE: usize = 4096;

/// How the body of a response ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Framing {
    /// The body is the number of bytes that `Content-Length` gives.
    Length(usize),
    /// The body is in chunked transfer coding.
    Chunked,
    /// The body ends when the server closes the connection.
    Close,
}

/// A response that a status line is read from, whose reads can be told how
/// long to block.
pub(in crate::engine::probe) trait Response: Read {
    /// Makes each later read block for at most `slice`, which is more than
    /// zero, and then fail with a timeout.
    ///
    /// # Errors
    ///
    /// Returns the error that kept the limit from being set.
    fn set_slice(&mut self, slice: Duration) -> io::Result<()>;
}

impl Response for TcpStream {
    fn set_slice(&mut self, slice: Duration) -> io::Result<()> {
        self.set_read_timeout(Some(slice))
    }
}

/// Reads `response` until the end of its status line, at most
/// [`MOST_RESPONSE_BYTES`] bytes, before `deadline` and until `cancel` is
/// set. The line may end with CRLF or a bare LF, and the line returned
/// holds neither. Each read is bounded as [`Reader::more`] describes.
pub(super) fn status_line(
    response: &mut impl Response,
    deadline: Instant,
    cancel: &Cancel,
) -> Result<Vec<u8>, Failure> {
    Reader::new(response, deadline, cancel).line(MOST_RESPONSE_BYTES, Failure::BadResponse)
}

/// A response being read, with the bytes read and not yet taken.
pub(super) struct Reader<'a, R> {
    /// The response.
    response: &'a mut R,
    /// The time by which the attempt ends.
    deadline: Instant,
    /// The caller's cancel.
    cancel: &'a Cancel,
    /// The bytes read and not yet taken.
    buffered: Vec<u8>,
    /// The count of bytes taken so far.
    taken: usize,
}

impl<'a, R: Response> Reader<'a, R> {
    /// Returns a reader of `response` that has read nothing.
    pub(super) const fn new(response: &'a mut R, deadline: Instant, cancel: &'a Cancel) -> Self {
        Self {
            response,
            deadline,
            cancel,
            buffered: Vec::new(),
            taken: 0,
        }
    }

    /// Reads at most `most` more bytes, which is more than zero, onto the
    /// buffered bytes, and returns how many it read, or 0 once the server
    /// has closed the connection. Before each read it limits the read to
    /// [`READ_SLICE`] or the time left, whichever is shorter, so it notices
    /// a cancel in good time and never reads past the deadline. A read
    /// that times out is tried again until the deadline.
    fn more(&mut self, most: usize) -> Result<usize, Failure> {
        let mut piece = [0_u8; READ_PIECE];
        let into = piece
            .get_mut(..most.clamp(1, READ_PIECE))
            .ok_or(Failure::BadResponse)?;
        loop {
            if self.cancel.is_cancelled() {
                return Err(Failure::Cancelled);
            }
            let slice = READ_SLICE.min(left(self.deadline)?);
            self.response.set_slice(slice).map_err(exchange)?;
            match self.response.read(into) {
                Ok(count) => {
                    self.buffered.extend(into.iter().take(count));
                    return Ok(count);
                }
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::Interrupted
                            | io::ErrorKind::WouldBlock
                            | io::ErrorKind::TimedOut
                    ) => {}
                Err(error) => return Err(exchange(error)),
            }
        }
    }

    /// Takes the first `count` buffered bytes.
    fn take(&mut self, count: usize) -> Vec<u8> {
        self.taken += count;
        self.buffered.drain(..count).collect()
    }

    /// Takes the next line, which ends with CRLF or a bare LF within `most`
    /// bytes, and returns it without its end. It fails with `failure` when
    /// no line end comes within `most` bytes or the server closes first.
    pub(super) fn line(&mut self, most: usize, failure: Failure) -> Result<Vec<u8>, Failure> {
        loop {
            if let Some(end) = self.buffered.iter().position(|byte| *byte == b'\n') {
                if end >= most {
                    return Err(failure);
                }
                let mut line = self.take(end + 1);
                line.pop();
                if line.last() == Some(&b'\r') {
                    line.pop();
                }
                return Ok(line);
            }
            if self.buffered.len() >= most || self.more(most - self.buffered.len())? == 0 {
                return Err(failure);
            }
        }
    }

    /// Takes exactly `count` bytes of body, reading no further than them,
    /// and fails with [`Failure::BadBody`] when the server closes first.
    fn exactly(&mut self, count: usize) -> Result<Vec<u8>, Failure> {
        while self.buffered.len() < count {
            if self.more(count - self.buffered.len())? == 0 {
                return Err(Failure::BadBody);
            }
        }
        Ok(self.take(count))
    }

    /// Reads the headers up to the blank line that ends them, within what
    /// is left of [`MOST_RESPONSE_BYTES`] after the status line, and
    /// returns how the body ends. A `Transfer-Encoding` whose last coding
    /// is `chunked` wins over `Content-Length`.
    pub(super) fn framing(&mut self) -> Result<Framing, Failure> {
        let mut length = None;
        let mut coded = None;
        loop {
            let room = MOST_RESPONSE_BYTES.saturating_sub(self.taken);
            let line = self.line(room, Failure::BadBody)?;
            if line.is_empty() {
                break;
            }
            let text = std::str::from_utf8(&line).map_err(|_| Failure::BadBody)?;
            let (name, value) = text.split_once(':').ok_or(Failure::BadBody)?;
            let value = value.trim();
            if name.eq_ignore_ascii_case("content-length") {
                if !value.bytes().all(|byte| byte.is_ascii_digit()) {
                    return Err(Failure::BadBody);
                }
                let read: usize = value.parse().map_err(|_| Failure::BadBody)?;
                if length.is_some_and(|length| length != read) {
                    return Err(Failure::BadBody);
                }
                length = Some(read);
            } else if name.eq_ignore_ascii_case("transfer-encoding") {
                let last = value.rsplit(',').next().unwrap_or_default().trim();
                coded = Some(last.eq_ignore_ascii_case("chunked"));
            }
        }
        Ok(match (coded, length) {
            (Some(true), _) => Framing::Chunked,
            (Some(false), _) | (None, None) => Framing::Close,
            (None, Some(length)) => Framing::Length(length),
        })
    }

    /// Reads the body that `framing` describes, taking at most
    /// [`MOST_BODY_BYTES`] bytes of it as sent, which for a chunked body
    /// counts each chunk-size line and line end. A `Content-Length` or a
    /// chunk that would pass the limit fails the attempt before the bytes
    /// are read, and a body that ends at the close reads at most one byte
    /// past the limit before it fails.
    pub(super) fn body(&mut self, framing: Framing) -> Result<Vec<u8>, Failure> {
        match framing {
            Framing::Length(length) if length > MOST_BODY_BYTES => Err(Failure::BodyTooLong),
            Framing::Length(length) => self.exactly(length),
            Framing::Close => loop {
                if self.buffered.len() > MOST_BODY_BYTES {
                    return Err(Failure::BodyTooLong);
                }
                if self.more(MOST_BODY_BYTES + 1 - self.buffered.len())? == 0 {
                    let all = self.buffered.len();
                    return Ok(self.take(all));
                }
            },
            Framing::Chunked => self.chunks(),
        }
    }

    /// Decodes a chunked body up to its last, empty chunk. It reads no
    /// trailer, since the connection closes after the attempt. Each
    /// chunk-size line, chunk and line end counts against
    /// [`MOST_BODY_BYTES`], so a stream of small chunks with long
    /// extensions fails with [`Failure::BodyTooLong`] once it has taken the
    /// limit.
    fn chunks(&mut self) -> Result<Vec<u8>, Failure> {
        let start = self.taken;
        let mut body = Vec::new();
        loop {
            let room = MOST_BODY_BYTES.saturating_sub(self.taken - start);
            let most = MOST_CHUNK_LINE_BYTES.min(room);
            let line = match self.line(most, Failure::BadBody) {
                Err(Failure::BadBody)
                    if most < MOST_CHUNK_LINE_BYTES && self.buffered.len() >= most =>
                {
                    return Err(Failure::BodyTooLong);
                }
                read => read?,
            };
            let size = chunk_size(&line).ok_or(Failure::BadBody)?;
            if size == 0 {
                return Ok(body);
            }
            let room = MOST_BODY_BYTES.saturating_sub(self.taken - start);
            if size.checked_add(2).is_none_or(|sent| sent > room) {
                return Err(Failure::BodyTooLong);
            }
            body.extend(self.exactly(size)?);
            if !self.line(2, Failure::BadBody)?.is_empty() {
                return Err(Failure::BadBody);
            }
        }
    }
}

/// Returns the size of a chunk-size line such as `1a` or `1a;name=value`,
/// or `None` when the size is not hexadecimal digits that fit `usize`.
pub(super) fn chunk_size(line: &[u8]) -> Option<usize> {
    let size = line.split(|byte| *byte == b';').next()?.trim_ascii();
    if size.is_empty() || !size.iter().all(u8::is_ascii_hexdigit) {
        return None;
    }
    usize::from_str_radix(std::str::from_utf8(size).ok()?, 16).ok()
}
