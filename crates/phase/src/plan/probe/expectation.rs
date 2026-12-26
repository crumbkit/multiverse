//! What a probe expects: the status and the JSON fields of an HTTP answer,
//! and the pattern of a log line.

use std::fmt;

use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::printable::in_quotes;

/// The one HTTP status code that an HTTP probe accepts, such as 200 or
/// 204. The plan refuses a code outside 100 to 599.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct HttpStatus(u16);

impl HttpStatus {
    /// Returns the status `code`.
    #[must_use]
    pub const fn new(code: u16) -> Self {
        Self(code)
    }

    /// Returns the status code.
    #[must_use]
    pub const fn get(self) -> u16 {
        self.0
    }
}

/// A JSON pointer (RFC 6901) that names one field of a JSON document, such
/// as `/ok` or `/build/revision`. The empty pointer names the whole
/// document. Within a name, `~1` stands for `/` and `~0` for `~`. The plan
/// refuses a pointer that is not empty and does not start with `/`, or that
/// holds a `~` followed by anything other than `0` or `1`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct JsonPointer(String);

impl JsonPointer {
    /// Returns the pointer `text`, which the plan checks.
    #[must_use]
    pub const fn new(text: String) -> Self {
        Self(text)
    }

    /// Returns the pointer as the plan writes it.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Reports whether the pointer follows RFC 6901: it is empty, or it
    /// starts with `/` and each `~` in it is followed by `0` or `1`.
    pub(crate) fn is_valid(&self) -> bool {
        let text = self.0.as_bytes();
        let escapes_well = text
            .iter()
            .enumerate()
            .all(|(index, byte)| *byte != b'~' || matches!(text.get(index + 1), Some(b'0' | b'1')));
        (text.is_empty() || text.starts_with(b"/")) && escapes_well
    }
}

impl fmt::Display for JsonPointer {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

/// One thing an HTTP probe expects of the response's JSON body: that the
/// field at `pointer` is present, or that it equals `equals`.
///
/// An expected value is plan data. The plan's JSON form, the run record's
/// digest of the plan and `Debug` output can show it, so a host must never
/// put a secret in `equals`. phase's failure texts name the pointer only.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct JsonExpectation {
    /// The field.
    pub pointer: JsonPointer,
    /// The value the field holds. When it is absent, the field must only be
    /// present, with any value. JSON `null` here expects the field to hold
    /// `null`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_scalar"
    )]
    pub equals: Option<JsonScalar>,
}

impl JsonExpectation {
    /// Returns the expectation that the field at `pointer` is present.
    #[must_use]
    pub const fn present(pointer: JsonPointer) -> Self {
        Self {
            pointer,
            equals: None,
        }
    }

    /// Returns the expectation that the field at `pointer` equals `value`.
    #[must_use]
    pub const fn equals(pointer: JsonPointer, value: JsonScalar) -> Self {
        Self {
            pointer,
            equals: Some(value),
        }
    }
}

/// Reads an `equals` value that the JSON form holds, so that `null` reads
/// as [`JsonScalar::Null`] instead of an absent value.
fn present_scalar<'de, D>(deserializer: D) -> Result<Option<JsonScalar>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    JsonScalar::deserialize(deserializer).map(Some)
}

/// A JSON value that an HTTP probe compares a field with. It holds no
/// fraction, array or object, and the JSON form refuses one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
#[non_exhaustive]
pub enum JsonScalar {
    /// `true` or `false`.
    Bool(bool),
    /// A whole number. A field equals it only when the field holds a number
    /// written without a fraction or exponent that has the same value.
    Integer(i64),
    /// A string, at most 1,024 bytes long. The plan refuses a longer one.
    String(String),
    /// `null`.
    Null,
}

/// A regular expression that a log probe matches against each new line.
/// A line matches when the expression matches any part of it.
#[derive(Clone, Debug)]
pub struct LogPattern(Regex);

impl LogPattern {
    /// Compiles `pattern`.
    ///
    /// # Errors
    ///
    /// Returns [`BadLogPattern::Empty`] when `pattern` is empty, and
    /// [`BadLogPattern::Invalid`] with the compiler's one-line reason when
    /// it is not a regular expression.
    pub fn new(pattern: &str) -> Result<Self, BadLogPattern> {
        if pattern.is_empty() {
            return Err(BadLogPattern::Empty);
        }
        Regex::new(pattern)
            .map(Self)
            .map_err(|error| BadLogPattern::Invalid(regex_problem(&error)))
    }

    /// Returns the pattern as the plan writes it.
    #[must_use]
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }

    /// Reports whether `line` matches the pattern.
    #[must_use]
    pub fn is_match(&self, line: &str) -> bool {
        self.0.is_match(line)
    }
}

impl PartialEq for LogPattern {
    fn eq(&self, other: &Self) -> bool {
        self.as_str() == other.as_str()
    }
}

impl Eq for LogPattern {}

/// The reason a log probe's pattern cannot be used.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BadLogPattern {
    /// The pattern is empty, so every line would match it.
    Empty,
    /// The pattern is not a regular expression, for the reason given.
    Invalid(String),
}

impl fmt::Display for BadLogPattern {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => formatter.write_str("the log pattern is empty"),
            Self::Invalid(problem) => {
                write!(
                    formatter,
                    "the log pattern is not a regular expression: {problem}",
                    problem = in_quotes(&problem)
                )
            }
        }
    }
}

impl std::error::Error for BadLogPattern {}

/// Returns the one-line reason in `error`, which regex reports over several
/// lines with the pattern and a caret.
fn regex_problem(error: &regex::Error) -> String {
    let text = error.to_string();
    text.lines()
        .find_map(|line| line.trim().strip_prefix("error: "))
        .map_or_else(
            || text.split_whitespace().collect::<Vec<_>>().join(" "),
            str::to_owned,
        )
}
