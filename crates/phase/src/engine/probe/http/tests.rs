use std::io::{self, Read};
use std::time::{Duration, Instant};

use super::read::{READ_SLICE, Response, chunk_size, status_line};
use super::{Failure, MOST_RESPONSE_BYTES, judge_response, status};
use crate::cancel::Cancel;
use crate::engine::probe::MOST_BODY_BYTES;
use crate::plan::probe::{JsonExpectation, JsonPointer};

impl Response for &[u8] {
    fn set_slice(&mut self, _: Duration) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn a_status_line_gives_its_code() {
    assert_eq!(status(b"HTTP/1.1 204 No Content"), Some(204));
    assert_eq!(status(b"HTTP/1.0 500"), Some(500));
}

#[test]
fn a_line_that_is_not_an_http_1_status_line_gives_no_code() {
    assert_eq!(status(b"HTTP/2 200 OK"), None);
    assert_eq!(status(b"HTTP/1.1 20"), None);
    assert_eq!(status(b"HTTP/1.1 2000 OK"), None);
    assert_eq!(status(b"SSH-2.0-OpenSSH"), None);
}

/// An endless response of `x` that counts the bytes read from it.
struct Endless(usize);

impl Read for Endless {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        buffer.fill(b'x');
        self.0 += buffer.len();
        Ok(buffer.len())
    }
}

impl Response for Endless {
    fn set_slice(&mut self, _: Duration) -> io::Result<()> {
        Ok(())
    }
}

/// A response that never answers, and records the time it is told to
/// block each read and the time left until a deadline when it is told.
struct Stalled {
    deadline: Instant,
    slices: Vec<(Duration, Duration)>,
}

impl Read for Stalled {
    fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
        let slice = self
            .slices
            .last()
            .map_or(Duration::ZERO, |(slice, _)| *slice);
        crate::clock::pause(slice);
        Err(io::Error::from(io::ErrorKind::WouldBlock))
    }
}

impl Response for Stalled {
    fn set_slice(&mut self, slice: Duration) -> io::Result<()> {
        let left = self.deadline.saturating_duration_since(Instant::now());
        self.slices.push((slice, left));
        Ok(())
    }
}

#[test]
fn a_status_line_read_never_blocks_past_its_deadline() {
    let deadline = Instant::now() + READ_SLICE + READ_SLICE / 2;
    let mut response = Stalled {
        deadline,
        slices: Vec::new(),
    };

    let read = status_line(&mut response, deadline, &Cancel::new());

    assert_eq!(read, Err(Failure::TimedOut));
    assert!(!response.slices.is_empty());
    // The read sets each limit from the time left a moment before the
    // fake measures it, so a limit may exceed the measured time left by
    // that moment, which a busy machine stretches.
    let moment = Duration::from_millis(25);
    for (slice, left) in &response.slices {
        assert!(
            *slice <= *left + moment,
            "a read blocks {slice:?} with {left:?} left"
        );
    }
    // A busy machine may also run the read a little past its deadline.
    let margin = Duration::from_millis(500);
    assert!(Instant::now() < deadline + margin);
}

#[test]
fn a_status_line_read_takes_no_more_than_its_bound_from_the_response() {
    let mut response = Endless(0);
    let deadline = Instant::now() + Duration::from_secs(5);

    let read = status_line(&mut response, deadline, &Cancel::new());

    assert_eq!(read, Err(Failure::BadResponse));
    assert!(response.0 <= MOST_RESPONSE_BYTES, "read {}", response.0);
}

#[test]
fn a_status_line_may_end_with_a_bare_line_feed() {
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut bare = &b"HTTP/1.1 200 OK\nServer: x\n\n"[..];
    let mut crlf = &b"HTTP/1.1 200 OK\r\n\r\n"[..];

    assert_eq!(
        status_line(&mut bare, deadline, &Cancel::new()).unwrap(),
        b"HTTP/1.1 200 OK"
    );
    assert_eq!(
        status_line(&mut crlf, deadline, &Cancel::new()).unwrap(),
        b"HTTP/1.1 200 OK"
    );
}

/// A response of `head` followed by endless `x`, which counts the bytes
/// read from it.
struct Headed {
    head: &'static [u8],
    read: usize,
}

impl Read for Headed {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        for byte in buffer.iter_mut() {
            *byte = self.head.get(self.read).copied().unwrap_or(b'x');
            self.read += 1;
        }
        Ok(buffer.len())
    }
}

impl Response for Headed {
    fn set_slice(&mut self, _: Duration) -> io::Result<()> {
        Ok(())
    }
}

fn judge(response: &mut Headed) -> Result<(), Failure> {
    let json = [JsonExpectation::present(JsonPointer::new("/ok".to_owned()))];
    let deadline = Instant::now() + Duration::from_secs(5);
    judge_response(response, None, &json, deadline, &Cancel::new())
}

#[test]
fn a_body_read_takes_at_most_one_byte_past_its_limit_from_the_response() {
    let head = b"HTTP/1.1 200 OK\r\n\r\n";
    let mut response = Headed { head, read: 0 };

    assert_eq!(judge(&mut response), Err(Failure::BodyTooLong));
    assert!(
        response.read <= head.len().max(MOST_RESPONSE_BYTES) + MOST_BODY_BYTES + 1,
        "read {}",
        response.read
    );
}

#[test]
fn a_chunked_body_read_stops_at_a_chunk_that_passes_its_limit() {
    let mut response = Headed {
        head: b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n10001\r\n",
        read: 0,
    };

    assert_eq!(judge(&mut response), Err(Failure::BodyTooLong));
    assert!(
        response.read <= MOST_RESPONSE_BYTES,
        "read {}",
        response.read
    );
}

/// A response of `head` followed by `chunk` again and again, which
/// counts the bytes read from it.
struct Repeating {
    head: &'static [u8],
    chunk: Vec<u8>,
    read: usize,
}

impl Read for Repeating {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        for byte in buffer.iter_mut() {
            *byte = match self.read.checked_sub(self.head.len()) {
                None => self.head.get(self.read).copied().unwrap_or_default(),
                Some(at) => self
                    .chunk
                    .get(at % self.chunk.len())
                    .copied()
                    .unwrap_or_default(),
            };
            self.read += 1;
        }
        Ok(buffer.len())
    }
}

impl Response for Repeating {
    fn set_slice(&mut self, _: Duration) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn a_chunked_body_read_counts_chunk_lines_against_its_limit() {
    let head = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n";
    let extension = "e".repeat(1000);
    let mut response = Repeating {
        head,
        chunk: format!("1;{extension}\r\nx\r\n").into_bytes(),
        read: 0,
    };
    let json = [JsonExpectation::present(JsonPointer::new("/ok".to_owned()))];
    let deadline = Instant::now() + Duration::from_secs(60);

    let judged = judge_response(&mut response, None, &json, deadline, &Cancel::new());

    assert_eq!(judged, Err(Failure::BodyTooLong));
    assert!(
        response.read <= MOST_RESPONSE_BYTES + MOST_BODY_BYTES,
        "read {}",
        response.read
    );
}

/// Judges a chunked response of one chunk that holds `{"ok":1}` and
/// spaces, which with its framing takes `sent` bytes after the headers.
fn judge_one_chunk_of(sent: usize) -> Result<(), Failure> {
    // The size line, the chunk's line end and the last chunk's line.
    let framing = "xxxx\r\n".len() + "\r\n".len() + "0\r\n".len();
    let data = format!("{{\"ok\":1{}}}", " ".repeat(sent - framing - 8));
    let wire = format!("{:04x}\r\n{data}\r\n0\r\n\r\n", data.len());
    let response = format!("HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n{wire}");
    let json = [JsonExpectation::present(JsonPointer::new("/ok".to_owned()))];
    let deadline = Instant::now() + Duration::from_secs(5);
    judge_response(
        &mut response.as_bytes(),
        None,
        &json,
        deadline,
        &Cancel::new(),
    )
}

#[test]
fn a_chunked_body_passes_at_its_limit_as_sent_and_fails_one_byte_past_it() {
    assert_eq!(judge_one_chunk_of(MOST_BODY_BYTES), Ok(()));
    assert_eq!(
        judge_one_chunk_of(MOST_BODY_BYTES + 1),
        Err(Failure::BodyTooLong)
    );
}

#[test]
fn headers_longer_than_their_bound_fail_as_unreadable_headers() {
    let mut response = Headed {
        head: b"HTTP/1.1 200 OK\r\nX-Long: ",
        read: 0,
    };

    assert_eq!(judge(&mut response), Err(Failure::BadBody));
    assert!(
        response.read <= MOST_RESPONSE_BYTES,
        "read {}",
        response.read
    );
}

#[test]
fn a_close_before_the_headers_end_fails_as_unreadable_headers() {
    let json = [JsonExpectation::present(JsonPointer::new("/ok".to_owned()))];
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut response = &b"HTTP/1.1 200 OK\r\nServer: x\r\n"[..];

    let judged = judge_response(&mut response, None, &json, deadline, &Cancel::new());

    assert_eq!(judged, Err(Failure::BadBody));
}

#[test]
fn a_chunk_size_is_hexadecimal_digits_before_any_extension() {
    assert_eq!(chunk_size(b"1a"), Some(26));
    assert_eq!(chunk_size(b"1A;name=value"), Some(26));
    assert_eq!(chunk_size(b"0"), Some(0));
    assert_eq!(chunk_size(b""), None);
    assert_eq!(chunk_size(b"+1"), None);
    assert_eq!(chunk_size(b"zz"), None);
    assert_eq!(chunk_size(b"ffffffffffffffffff"), None);
}
