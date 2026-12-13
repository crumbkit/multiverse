//! Canonical JSON, the text of a value that RFC 8785, the JSON
//! Canonicalization Scheme, gives it, and the SHA-256 digest of that text.
//!
//! RFC 8785 writes no whitespace, sorts the members of each object by the
//! UTF-16 code units of their names, writes each string as ECMAScript's
//! `JSON.stringify` does and each number as ECMAScript prints a double.
//! Two values that differ only in the order of their members or in their
//! whitespace therefore have one text and one digest.
//!
//! This module writes integers only. It refuses a number with a fraction
//! or an exponent, and an integer beyond 2^53 - 1, which a double cannot
//! hold exactly, because printing those as ECMAScript does needs the
//! shortest round-trip printer of a double, and no document that mxv
//! digests holds such a number. A document that needs one replaces
//! [`canonical`] with a full RFC 8785 implementation, such as a crate
//! that implements the scheme, rather than extending this one.

use std::fmt::{self, Write as _};

use serde::Serialize;
use serde_json::{Map, Number, Value};
use sha2::{Digest as _, Sha256};

use crate::store::hex_digest;

#[cfg(test)]
mod tests;

/// The largest integer that a double holds exactly, 2^53 - 1.
const MOST_EXACT_INTEGER: u64 = (1 << 53) - 1;

/// A number that [`canonical`] does not write.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Unrepresentable {
    /// A number with a fraction or an exponent, such as `1.5` or `2.0`.
    Fraction,
    /// An integer beyond 2^53 - 1 or below -(2^53 - 1).
    LargeInteger,
    /// A value whose serialization fails or has no JSON form.
    NotJson,
}

impl fmt::Display for Unrepresentable {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Fraction => {
                "the value holds a number with a fraction or an exponent, which canonical JSON is written without here"
            }
            Self::LargeInteger => {
                "the value holds an integer beyond 2^53 - 1, which a double cannot hold exactly"
            }
            Self::NotJson => "the value has no JSON form",
        })
    }
}

impl std::error::Error for Unrepresentable {}

/// Returns the canonical JSON text of `value`.
///
/// # Errors
///
/// Returns [`Unrepresentable`] when `value` holds a number that is not an
/// integer of at most 2^53 - 1 in size.
pub fn canonical(value: &Value) -> Result<String, Unrepresentable> {
    let mut text = String::new();
    write_value(&mut text, value)?;
    Ok(text)
}

/// Returns the SHA-256 digest of the canonical JSON text of `value`, as
/// `sha256:` and 64 lowercase hex digits.
///
/// # Errors
///
/// Returns [`Unrepresentable`] when [`canonical`] does.
pub fn digest(value: &Value) -> Result<String, Unrepresentable> {
    canonical(value).map(|text| sha256(text.as_bytes()))
}

/// Returns the SHA-256 digest of the canonical JSON text of `value`'s
/// JSON form, as [`digest`] returns it.
///
/// # Errors
///
/// Returns [`Unrepresentable`] when the JSON form holds a number that
/// [`canonical`] does not write, or [`Unrepresentable::NotJson`] when
/// `value` has no JSON form, such as a map whose keys are not strings.
pub fn digest_of<T: Serialize + ?Sized>(value: &T) -> Result<String, Unrepresentable> {
    let value = serde_json::to_value(value).map_err(|_| Unrepresentable::NotJson)?;
    digest(&value)
}

/// Returns the SHA-256 digest of `bytes`, as `sha256:` and 64 lowercase
/// hex digits.
#[must_use]
pub fn sha256(bytes: &[u8]) -> String {
    format!("sha256:{}", hex_digest(&Sha256::digest(bytes)))
}

/// Appends the canonical text of `value` to `text`.
fn write_value(text: &mut String, value: &Value) -> Result<(), Unrepresentable> {
    match value {
        Value::Null => text.push_str("null"),
        Value::Bool(true) => text.push_str("true"),
        Value::Bool(false) => text.push_str("false"),
        Value::Number(number) => write_number(text, number)?,
        Value::String(string) => write_string(text, string),
        Value::Array(items) => {
            text.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    text.push(',');
                }
                write_value(text, item)?;
            }
            text.push(']');
        }
        Value::Object(members) => write_object(text, members)?,
    }
    Ok(())
}

/// Appends the canonical text of the object `members` to `text`, with its
/// members sorted by the UTF-16 code units of their names.
fn write_object(text: &mut String, members: &Map<String, Value>) -> Result<(), Unrepresentable> {
    let mut sorted: Vec<(Vec<u16>, &String, &Value)> = members
        .iter()
        .map(|(name, value)| (name.encode_utf16().collect(), name, value))
        .collect();
    sorted.sort_by(|left, right| left.0.cmp(&right.0));
    text.push('{');
    for (index, (_, name, value)) in sorted.into_iter().enumerate() {
        if index > 0 {
            text.push(',');
        }
        write_string(text, name);
        text.push(':');
        write_value(text, value)?;
    }
    text.push('}');
    Ok(())
}

/// Appends the integer `number` to `text`, or refuses a number that is not
/// an integer of at most 2^53 - 1 in size.
fn write_number(text: &mut String, number: &Number) -> Result<(), Unrepresentable> {
    if let Some(unsigned) = number.as_u64() {
        if unsigned > MOST_EXACT_INTEGER {
            return Err(Unrepresentable::LargeInteger);
        }
        text.push_str(&unsigned.to_string());
    } else if let Some(signed) = number.as_i64() {
        if signed.unsigned_abs() > MOST_EXACT_INTEGER {
            return Err(Unrepresentable::LargeInteger);
        }
        text.push_str(&signed.to_string());
    } else {
        return Err(Unrepresentable::Fraction);
    }
    Ok(())
}

/// Appends `string` to `text` in quotes, as `JSON.stringify` writes it:
/// '"' and '\' after a backslash, the control characters that JSON names
/// in their short forms, each other control character below U+0020 as
/// `\u` and four lowercase hex digits, and every other character as it is.
fn write_string(text: &mut String, string: &str) {
    text.push('"');
    for character in string.chars() {
        match character {
            '"' => text.push_str("\\\""),
            '\\' => text.push_str("\\\\"),
            '\u{8}' => text.push_str("\\b"),
            '\t' => text.push_str("\\t"),
            '\n' => text.push_str("\\n"),
            '\u{c}' => text.push_str("\\f"),
            '\r' => text.push_str("\\r"),
            control if u32::from(control) < 0x20 => {
                // Writing to a String cannot fail.
                let _ = write!(text, "\\u{:04x}", u32::from(control));
            }
            other => text.push(other),
        }
    }
    text.push('"');
}
