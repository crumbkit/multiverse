//! The name of a host, and the refusal of a text that a host profile cannot
//! use: a name, a manifest file or a proxy domain.

use std::borrow::Cow;
use std::fmt;

use phase::LabelPrefix;
use serde::{Deserialize, Serialize};

use crate::printable::in_quotes;

/// The most bytes of a host's name. The longest docker label key that a
/// host's name starts is the name, `.` and `workspace-id`, 45 bytes, far
/// below docker's limit of 255.
pub const MOST_HOST_NAME_BYTES: usize = LabelPrefix::MOST_NAME_BYTES;

/// The name of a host, such as `mxv`: 1 to [`MOST_HOST_NAME_BYTES`] bytes
/// of lowercase ASCII letters, digits and `-`, starting with a letter. The
/// constructor checks it, so the name can stand in a git reference, a file
/// name and a docker label key as it is.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct HostName(pub(super) Cow<'static, str>);

impl HostName {
    /// Returns the host name `text`.
    ///
    /// # Errors
    ///
    /// Returns [`BadHost`] for the field `name` when `text` breaks the
    /// rule of the type.
    pub fn new(text: &str) -> Result<Self, BadHost> {
        Self::with_labels(text).map(|(name, _)| name)
    }

    /// Returns the host name `text` and the label prefix `<text>.`. A host
    /// name follows the rule of a [`LabelPrefix`]'s name, so phase's check
    /// is the only copy of the rule.
    pub(super) fn with_labels(text: &str) -> Result<(Self, LabelPrefix), BadHost> {
        let labels = LabelPrefix::new(text).map_err(|_| {
            BadHost::new(
                "name",
                text,
                format!(
                    "a host name is 1 to {MOST_HOST_NAME_BYTES} bytes of lowercase letters, digits and `-`, starting with a letter"
                ),
            )
        })?;
        Ok((Self(Cow::Owned(text.to_owned())), labels))
    }

    /// Returns the name as text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for HostName {
    type Error = BadHost;

    fn try_from(text: String) -> Result<Self, BadHost> {
        Self::new(&text)
    }
}

impl From<HostName> for String {
    fn from(name: HostName) -> Self {
        name.0.into_owned()
    }
}

impl fmt::Display for HostName {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

/// A host profile that a constructor refused: the field, the text and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BadHost {
    /// The field that holds the text, such as `name`.
    field: &'static str,
    /// The text that was refused.
    text: String,
    /// Why the text was refused.
    reason: String,
}

impl BadHost {
    /// Returns the refusal of `text` for `field`, because of `reason`.
    pub(super) fn new(field: &'static str, text: &str, reason: String) -> Self {
        Self {
            field,
            text: text.to_owned(),
            reason,
        }
    }

    /// Returns the field whose text was refused: `name`, `manifest file`
    /// or `proxy domain`.
    #[must_use]
    pub const fn field(&self) -> &'static str {
        self.field
    }
}

impl fmt::Display for BadHost {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "the host profile's {} {} is refused: {}",
            self.field,
            in_quotes(&self.text),
            self.reason
        )
    }
}

impl std::error::Error for BadHost {}
