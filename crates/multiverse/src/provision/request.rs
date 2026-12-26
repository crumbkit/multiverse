//! One HTTP request to a backend on `127.0.0.1`, with its headers, its limits
//! and its retries, and the backend's response.

use std::io::{self, Read as _, Write as _};
use std::net::{Ipv4Addr, SocketAddr};
use std::time::{Duration, Instant};

use serde_json::Value;

use super::ProvisionError;
use crate::clock;
use crate::ports;
use crate::printable::in_quotes;

/// The most bytes of a backend's response that the provisioning reads.
/// A longer response fails as unreadable.
const MOST_RESPONSE_BYTES: u64 = 1024 * 1024;

/// How long one attempt of a request may wait to connect, and then for
/// each send or read. An attempt never waits past the provisioning's
/// deadline, so it may wait less.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

/// Returns how long an attempt may wait now: [`REQUEST_TIMEOUT`] or the
/// time left before `deadline`, whichever is shorter.
///
/// # Errors
///
/// Returns a timed-out error once `deadline` has passed.
fn wait_until(deadline: Instant) -> io::Result<Duration> {
    let left = deadline.saturating_duration_since(clock::now());
    if left.is_zero() {
        return Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "the deadline passed before the backend answered",
        ));
    }
    Ok(left.min(REQUEST_TIMEOUT))
}

/// The pause between two attempts of a request that found its backend
/// still starting.
const RETRY_INTERVAL: Duration = Duration::from_millis(500);

/// The `Authorization` header of a DynamoDB request. Dynoxide checks only
/// that the header names a credential, the signed headers and a signature,
/// and never checks the signature.
const DYNAMODB_AUTHORIZATION: &str = "AWS4-HMAC-SHA256 Credential=test/20260101/us-east-1/dynamodb/aws4_request, SignedHeaders=host, Signature=0";

/// The `X-Amz-Date` header of a DynamoDB request. Dynoxide refuses a
/// request without a date, and never compares it with the clock.
const DYNAMODB_DATE: &str = "20260101T000000Z";

/// A backend's response.
#[derive(Debug)]
pub(super) struct Response {
    /// The HTTP status.
    pub(super) status: u16,
    /// The body.
    body: String,
}

impl Response {
    /// Reports whether the status is 2xx.
    pub(super) fn ok(&self) -> bool {
        (200..300).contains(&self.status)
    }

    /// Returns the error code of the body: the part after `#` of a JSON
    /// body's `__type`, or the `<Code>` of an XML body.
    pub(super) fn code(&self) -> String {
        if let Ok(value) = serde_json::from_str::<Value>(&self.body)
            && let Some(kind) = value.get("__type").and_then(Value::as_str)
        {
            return kind.rsplit('#').next().unwrap_or(kind).to_owned();
        }
        self.body
            .split_once("<Code>")
            .and_then(|(_, rest)| rest.split_once("</Code>"))
            .map(|(code, _)| code.to_owned())
            .unwrap_or_default()
    }

    /// Returns the field `key` of a JSON body, or `Value::Null`.
    pub(super) fn field(&self, key: &str) -> Value {
        serde_json::from_str::<Value>(&self.body)
            .ok()
            .and_then(|value| value.get(key).cloned())
            .unwrap_or(Value::Null)
    }

    /// Returns the refusal of creating `resource`.
    pub(super) fn refusal(&self, resource: &str) -> ProvisionError {
        let mut error = in_quotes(&self.code());
        let message = [self.field("message"), self.field("Message")]
            .into_iter()
            .find_map(|value| value.as_str().map(str::to_owned))
            .or_else(|| {
                self.body
                    .split_once("<Message>")
                    .and_then(|(_, rest)| rest.split_once("</Message>"))
                    .map(|(message, _)| message.to_owned())
            })
            .unwrap_or_default();
        if !message.is_empty() {
            error = format!("{error}: {}", in_quotes(&message));
        }
        ProvisionError::Refused {
            resource: resource.to_owned(),
            status: self.status,
            error,
        }
    }
}

/// One request to a backend on `127.0.0.1`.
pub(super) struct Request<'a> {
    /// The backend's host port.
    pub(super) port: u16,
    /// The method, such as `POST`.
    pub(super) method: &'a str,
    /// The path, such as `/`.
    pub(super) path: &'a str,
    /// The headers other than `Host` and `Content-Length`.
    pub(super) headers: Vec<(&'a str, &'a str)>,
    /// The body.
    pub(super) body: String,
}

impl Request<'_> {
    /// Sends the request once and reads the whole response. The request
    /// is HTTP/1.0, so the response ends when the backend closes the
    /// connection, and its body is never chunked.
    fn send_once(&self, deadline: Instant) -> io::Result<Response> {
        let address = SocketAddr::from((Ipv4Addr::LOCALHOST, self.port));
        let mut stream = ports::connect(&address, wait_until(deadline)?)?;
        stream.set_write_timeout(Some(wait_until(deadline)?))?;
        let mut head = format!(
            "{} {} HTTP/1.0\r\nHost: 127.0.0.1:{}\r\nContent-Length: {}\r\n",
            self.method,
            self.path,
            self.port,
            self.body.len()
        );
        for (name, value) in &self.headers {
            head.push_str(&format!("{name}: {value}\r\n"));
        }
        head.push_str("\r\n");
        stream.write_all(head.as_bytes())?;
        stream.write_all(self.body.as_bytes())?;
        let mut bytes = Vec::new();
        let mut buffer = [0_u8; 8192];
        loop {
            // Each read waits at most until the deadline, so a backend that
            // answers slowly cannot hold the attempt past it.
            stream.set_read_timeout(Some(wait_until(deadline)?))?;
            let read = stream.read(&mut buffer)?;
            if read == 0 {
                break;
            }
            bytes.extend_from_slice(buffer.get(..read).unwrap_or_default());
            if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > MOST_RESPONSE_BYTES {
                break;
            }
        }
        if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > MOST_RESPONSE_BYTES {
            return Err(io::Error::other(format!(
                "the response is longer than {MOST_RESPONSE_BYTES} bytes"
            )));
        }
        let text = String::from_utf8_lossy(&bytes);
        let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
        let status = head
            .split_whitespace()
            .nth(1)
            .and_then(|status| status.parse::<u16>().ok())
            .ok_or_else(|| io::Error::other("the response has no HTTP status line"))?;
        Ok(Response {
            status,
            body: body.to_owned(),
        })
    }

    /// Sends the request until the backend answers with a status below
    /// 500, pausing between attempts, and returns the answer.
    pub(super) fn send(
        &self,
        resource: &str,
        deadline: Instant,
    ) -> Result<Response, ProvisionError> {
        loop {
            let last = match self.send_once(deadline) {
                Ok(response) if response.status < 500 => return Ok(response),
                Ok(response) => format!(
                    "HTTP status {}: {}",
                    response.status,
                    in_quotes(&response.code())
                ),
                Err(error) => error.to_string(),
            };
            if clock::now() + RETRY_INTERVAL >= deadline {
                return Err(ProvisionError::Unreachable {
                    resource: resource.to_owned(),
                    message: last,
                });
            }
            clock::pause(RETRY_INTERVAL);
        }
    }
}

/// Returns a request of the JSON protocol to the backend on `port`, whose
/// service reads `target`, such as `DynamoDB_20120810.CreateTable`.
pub(super) fn json_request<'a>(
    port: u16,
    target: &'a str,
    version: &'a str,
    body: &Value,
) -> Request<'a> {
    let mut headers = vec![("X-Amz-Target", target), ("Content-Type", version)];
    if target.starts_with("DynamoDB_") {
        headers.push(("Authorization", DYNAMODB_AUTHORIZATION));
        headers.push(("X-Amz-Date", DYNAMODB_DATE));
    }
    Request {
        port,
        method: "POST",
        path: "/",
        headers,
        body: body.to_string(),
    }
}

/// The content type of DynamoDB's and SQS's JSON protocol.
pub(super) const JSON_1_0: &str = "application/x-amz-json-1.0";

/// The content type of KMS's JSON protocol.
pub(super) const JSON_1_1: &str = "application/x-amz-json-1.1";
