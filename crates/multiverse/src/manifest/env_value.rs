//! The value of a process's `env` variable, and the reasons that a text is
//! not one.

use std::collections::BTreeMap;
use std::fmt;

use crate::braces::{self, BadBrace, Piece};
use crate::name::is_unit_name;
use crate::redacted::Redacted;

/// The value of an `env` variable, which may name host ports as
/// `{port.<name>}` and writes a literal brace as `{{` or `}}`. Its
/// `Debug` prints `<redacted>`, and it implements neither `Display` nor
/// `Serialize`. [`EnvValue::render`] is the only way to read it.
#[derive(Clone, PartialEq, Eq)]
pub struct EnvValue {
    /// The value as the manifest writes it.
    pub(super) text: String,
    /// The value's literal text and port placeholders, in order.
    pub(super) parts: Vec<Part>,
}

/// One part of an [`EnvValue`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Part {
    /// Literal text, with each doubled brace read as one brace.
    Text(String),
    /// The host port of the named port.
    Port(String),
}

/// The reason that a text is not an [`EnvValue`], from its first bad
/// brace. It holds none of the text, which can be a secret.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BadEnvValue {
    /// A `}` that is not doubled closes no placeholder.
    LoneClosingBrace,
    /// A `{` that is not doubled has no `}` after it.
    UnclosedBrace,
    /// A placeholder does not start with `port.`.
    NotAPortPlaceholder,
    /// A port placeholder's name is not a port name.
    BadPortName,
}

impl BadEnvValue {
    /// Returns the reason for the bad brace at the start of `bad`, the rest
    /// of a value from its first bad brace.
    fn of(bad: &BadBrace<'_>) -> Self {
        let Some(after) = bad.0.strip_prefix('{') else {
            return Self::LoneClosingBrace;
        };
        match after.split_once('}') {
            None => Self::UnclosedBrace,
            Some((inside, _)) if inside.starts_with("port.") => Self::BadPortName,
            Some(_) => Self::NotAPortPlaceholder,
        }
    }

    /// Returns the sentence that refuses the value of `variable_q` in
    /// `process_q`, both already quoted.
    pub(super) fn sentence(
        self,
        variable_q: impl fmt::Display,
        process_q: impl fmt::Display,
    ) -> String {
        let problem = match self {
            Self::LoneClosingBrace => {
                "a `}` that closes no placeholder; write `}}` for a literal brace"
            }
            Self::UnclosedBrace => "a `{` with no `}` after it; write `{{` for a literal brace",
            Self::NotAPortPlaceholder => {
                "a placeholder that is not a port placeholder such as `{port.api}`; write `{{` and `}}` for literal braces"
            }
            Self::BadPortName => {
                "a port placeholder whose name is not a port name, which holds 1 to 64 letters, digits, '-' and '_'"
            }
        };
        format!("the value of {variable_q} in {process_q} has {problem}")
    }
}

impl EnvValue {
    /// Returns the value with each placeholder replaced by its host port in
    /// `ports`, by port name, for the environment of the process. A
    /// placeholder whose port `ports` lacks stays as the manifest writes
    /// it.
    #[must_use]
    pub fn render(&self, ports: &BTreeMap<String, u16>) -> Redacted {
        let mut rendered = String::new();
        for part in &self.parts {
            match part {
                Part::Text(text) => rendered.push_str(text),
                Part::Port(port) => match ports.get(port) {
                    Some(number) => rendered.push_str(&number.to_string()),
                    None => {
                        rendered.push_str("{port.");
                        rendered.push_str(port);
                        rendered.push('}');
                    }
                },
            }
        }
        Redacted::new(rendered)
    }

    /// Returns the names of the ports that the value's placeholders name,
    /// in order.
    pub fn ports(&self) -> impl Iterator<Item = &str> {
        self.parts.iter().filter_map(|part| match part {
            Part::Port(port) => Some(port.as_str()),
            Part::Text(_) => None,
        })
    }

    /// Reads `text`, or returns the reason for its first brace that is
    /// neither doubled nor part of a `{port.<name>}` placeholder whose name
    /// is a port name.
    pub(super) fn parse(text: &str) -> Result<Self, BadEnvValue> {
        let parts = braces::split(text, |inside| {
            inside
                .strip_prefix("port.")
                .filter(|port| is_unit_name(port))
                .map(str::to_owned)
        })
        .map_err(|bad| BadEnvValue::of(&bad))?
        .into_iter()
        .map(|piece| match piece {
            Piece::Text(literal) => Part::Text(literal),
            Piece::Placeholder(port) => Part::Port(port),
        })
        .collect();
        Ok(Self {
            text: text.to_owned(),
            parts,
        })
    }
}

impl fmt::Debug for EnvValue {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("<redacted>")
    }
}

/// A test compares a value with the text the manifest writes without
/// showing it.
impl PartialEq<&str> for EnvValue {
    fn eq(&self, other: &&str) -> bool {
        self.text == *other
    }
}
