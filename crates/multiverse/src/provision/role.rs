//! The creation of an IAM role in the workspace's Floci. One that exists
//! already counts as created.

use std::fmt::Write as _;
use std::time::Instant;

use serde_json::json;

use super::ProvisionError;
use super::request::Request;
use crate::service::ACCOUNT;

/// The `Authorization` header of an IAM request. Floci reads from it which
/// service a request to its one address is for, and checks no signature.
const IAM_AUTHORIZATION: &str = "AWS4-HMAC-SHA256 Credential=test/20260101/us-east-1/iam/aws4_request, SignedHeaders=host, Signature=0";

/// The content type of IAM's Query protocol.
const FORM: &str = "application/x-www-form-urlencoded";

/// Returns the trust policy of each role: every identity of the local
/// account may assume it and pass session tags. AWS refuses a call that
/// passes a session tag when the policy leaves out `sts:TagSession`.
fn trust_policy() -> String {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "AWS": ACCOUNT },
            "Action": ["sts:AssumeRole", "sts:TagSession"],
        }],
    })
    .to_string()
}

/// Returns `text` as a value of a form: each byte other than a letter, a
/// digit, `-`, `_`, `.` and `~` as `%` and its two hexadecimal digits.
fn form_value(text: &str) -> String {
    let mut value = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.~".contains(&byte) {
            value.push(char::from(byte));
        } else {
            // Writing to a string never fails.
            let _ = write!(value, "%{byte:02X}");
        }
    }
    value
}

/// Creates the role `name` and returns the line that says what it did.
/// IAM's `CreateRole` changes nothing when the role exists, so no lookup
/// comes first.
pub(super) fn create_role(
    port: u16,
    name: &str,
    resource: &str,
    deadline: Instant,
) -> Result<String, ProvisionError> {
    let created = Request {
        port,
        method: "POST",
        path: "/",
        headers: vec![("Content-Type", FORM), ("Authorization", IAM_AUTHORIZATION)],
        body: format!(
            "Action=CreateRole&Version=2010-05-08&RoleName={}&AssumeRolePolicyDocument={}",
            form_value(name),
            form_value(&trust_policy())
        ),
    }
    .send(resource, deadline)?;
    if created.ok() {
        Ok(format!("created the {resource}"))
    } else if created.code() == "EntityAlreadyExists" {
        Ok(format!("the {resource} exists already"))
    } else {
        Err(created.refusal(resource))
    }
}
