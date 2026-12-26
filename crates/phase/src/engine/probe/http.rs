//! The `http` and `tcp` checks, which connect to 127.0.0.1, or to ::1
//! when 127.0.0.1 does not accept, with std's `TcpStream`. An HTTP check
//! writes one minimal HTTP/1.1 request, and judges the status line and the
//! JSON body that `read` returns, so phase needs no HTTP client.

use std::io::{self, Write as _};
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream};
use std::time::{Duration, Instant};

use serde_json::Value;

use super::{Attempt, Failure, MOST_RESPONSE_BYTES};
use crate::cancel::Cancel;
use crate::clock::now;
use crate::net;
use crate::plan::probe::{JsonExpectation, JsonScalar, is_sendable_path};

mod read;

use read::{Reader, Response, status_line};

/// Connects to `port` on the loopback address within `timeout`. It tries
/// 127.0.0.1 first, and then ::1 with the time that is left when 127.0.0.1
/// refuses or fails, because a dev server such as Vite may listen only on
/// ::1. Each connection blocks in `connect_timeout`, so a cancel that comes
/// meanwhile takes effect only once the connections succeed or fail, at
/// most `timeout` later.
///
/// When both fail, it returns the failure of ::1 if that connection timed
/// out or failed for another reason than a refusal or a missing address,
/// and the failure of 127.0.0.1 otherwise.
pub(super) fn connect(port: u16, timeout: Duration) -> Result<TcpStream, Failure> {
    let deadline = now() + timeout;
    let first = match connect_to(SocketAddr::from((Ipv4Addr::LOCALHOST, port)), timeout) {
        Ok(stream) => return Ok(stream),
        Err(failure) => failure,
    };
    let Ok(rest) = left(deadline) else {
        return Err(first);
    };
    connect_to(SocketAddr::from((Ipv6Addr::LOCALHOST, port)), rest).map_err(|second| {
        let nothing_there = matches!(
            second,
            Failure::Connect(
                io::ErrorKind::ConnectionRefused
                    | io::ErrorKind::AddrNotAvailable
                    | io::ErrorKind::NetworkUnreachable
                    | io::ErrorKind::HostUnreachable
            )
        );
        if nothing_there { first } else { second }
    })
}

/// Connects to `address` within `timeout`.
fn connect_to(address: SocketAddr, timeout: Duration) -> Result<TcpStream, Failure> {
    net::connect_timeout(&address, timeout).map_err(|error| {
        #[expect(clippy::wildcard_enum_match_arm, reason = "std::io::ErrorKind is #[non_exhaustive], and stable Rust cannot name all of its variants")]
        let failure = match error.kind() {
            io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock => Failure::TimedOut,
            kind => Failure::Connect(kind),
        };
        failure
    })
}

/// Returns the request that an HTTP check sends for `path` to `port`. Its
/// `Host` header names `localhost`, which a dev server that checks the
/// header accepts whichever loopback address the connection reached.
pub(super) fn request(port: u16, path: &str) -> String {
    format!(
        "GET {path} HTTP/1.1\r\nHost: localhost:{port}\r\nUser-Agent: phase-probe\r\nAccept: */*\r\nConnection: close\r\n\r\n"
    )
}

/// One HTTP check's request and what it expects of the response.
pub(super) struct Get<'a> {
    /// The process's host port.
    pub(super) port: u16,
    /// The request path.
    pub(super) path: &'a str,
    /// The one status that passes, or `None` for any 2xx status.
    pub(super) status: Option<u16>,
    /// What the JSON body must hold. When it is empty, no body is read.
    pub(super) json: &'a [JsonExpectation],
}

/// Sends `GET path` to `port` on the loopback address that [`connect`]
/// reaches, and passes on the status and body that `get` expects, all
/// within `timeout` and until `cancel` is set. The connect step does not
/// see `cancel` until `connect_timeout` returns, which is at most `timeout`
/// later, and the read of the response sees it within
/// [`READ_SLICE`](read::READ_SLICE).
pub(super) fn attempt(get: &Get<'_>, timeout: Duration, cancel: &Cancel) -> Attempt {
    send(get, timeout, cancel).into()
}

/// Sends the request and judges the response, failing with the reason.
fn send(get: &Get<'_>, timeout: Duration, cancel: &Cancel) -> Result<(), Failure> {
    // The plan refuses such a path. This check keeps one from reaching the
    // request line if a caller builds a check without a plan.
    if !is_sendable_path(get.path) {
        return Err(Failure::BadPath);
    }
    let deadline = now() + timeout;
    let mut stream = connect(get.port, timeout)?;
    stream
        .set_write_timeout(Some(left(deadline)?))
        .map_err(exchange)?;
    stream
        .write_all(request(get.port, get.path).as_bytes())
        .map_err(exchange)?;
    if get.json.is_empty() {
        let line = status_line(&mut stream, deadline, cancel)?;
        return judge_status(&line, get.status);
    }
    judge_response(&mut stream, get.status, get.json, deadline, cancel)
}

/// Judges the status line `line` against the one status `expected`, or
/// against any 2xx status when `expected` is `None`.
fn judge_status(line: &[u8], expected: Option<u16>) -> Result<(), Failure> {
    match (status(line), expected) {
        (None, _) => Err(Failure::BadResponse),
        (Some(got), Some(expected)) if got == expected => Ok(()),
        (Some(got), Some(expected)) => Err(Failure::StatusDiffers { expected, got }),
        (Some(code), None) if (200..300).contains(&code) => Ok(()),
        (Some(code), None) => Err(Failure::Status(code)),
    }
}

/// Reads `response` and judges it: first its status against `expected`,
/// and only on a passing status its headers and body, and then the body as
/// JSON against `json`. It reads at most [`MOST_RESPONSE_BYTES`] bytes of
/// status line and headers and
/// [`MOST_BODY_BYTES`](super::MOST_BODY_BYTES) bytes of decoded body,
/// before `deadline` and until `cancel` is set.
pub(super) fn judge_response(
    response: &mut impl Response,
    expected: Option<u16>,
    json: &[JsonExpectation],
    deadline: Instant,
    cancel: &Cancel,
) -> Result<(), Failure> {
    let mut reader = Reader::new(response, deadline, cancel);
    let line = reader.line(MOST_RESPONSE_BYTES, Failure::BadResponse)?;
    judge_status(&line, expected)?;
    let framing = reader.framing()?;
    let body = reader.body(framing)?;
    judge_json(&body, json)
}

/// Judges `body` as JSON against each expectation in `json`, in order. A
/// failure names the pointer only, so no byte of the body reaches it.
fn judge_json(body: &[u8], json: &[JsonExpectation]) -> Result<(), Failure> {
    let document: Value = serde_json::from_slice(body).map_err(|_| Failure::NotJson)?;
    for expectation in json {
        let Some(field) = document.pointer(expectation.pointer.as_str()) else {
            return Err(Failure::FieldMissing(expectation.pointer.clone()));
        };
        if let Some(expected) = &expectation.equals
            && !holds(field, expected)
        {
            return Err(Failure::FieldDiffers(expectation.pointer.clone()));
        }
    }
    Ok(())
}

/// Reports whether `field` holds `expected`. A number holds an integer
/// only when serde reads it as that same `i64`, so a number written with a
/// fraction or an exponent, such as `3.0`, holds none.
fn holds(field: &Value, expected: &JsonScalar) -> bool {
    match expected {
        JsonScalar::Bool(expected) => field.as_bool() == Some(*expected),
        JsonScalar::Integer(expected) => field.as_i64() == Some(*expected),
        JsonScalar::String(expected) => field.as_str() == Some(expected.as_str()),
        JsonScalar::Null => field.is_null(),
    }
}

/// Returns the status code of an HTTP/1 status line such as
/// `HTTP/1.1 204 No Content`, or `None` when the line is not one.
fn status(line: &[u8]) -> Option<u16> {
    let rest = line
        .strip_prefix(b"HTTP/1.1 ")
        .or_else(|| line.strip_prefix(b"HTTP/1.0 "))?;
    let digits = rest.get(..3)?;
    if !digits.iter().all(u8::is_ascii_digit) || rest.get(3).is_some_and(|byte| *byte != b' ') {
        return None;
    }
    std::str::from_utf8(digits).ok()?.parse().ok()
}

/// Returns the time left before `deadline`, or [`Failure::TimedOut`] when
/// none is left.
fn left(deadline: Instant) -> Result<Duration, Failure> {
    let left = deadline.saturating_duration_since(now());
    if left.is_zero() {
        Err(Failure::TimedOut)
    } else {
        Ok(left)
    }
}

/// Returns the failure of a request that could not be sent or a response
/// that could not be read.
fn exchange(error: io::Error) -> Failure {
    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "std::io::ErrorKind is #[non_exhaustive], and stable Rust cannot name all of its variants"
    )]
    let failure = match error.kind() {
        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock => Failure::TimedOut,
        kind => Failure::Exchange(kind),
    };
    failure
}

#[cfg(test)]
#[expect(clippy::disallowed_methods, reason = "the tests read the real clock")]
mod tests;
