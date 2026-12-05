//! The origin that an archive records for each checkout.

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::repo_url::{RepoUrl, RepoUrlError};

#[cfg(test)]
mod tests;

/// The origin URL of an archived checkout, as the archive's record holds
/// it: an SSH URL keeps its user name, and no URL holds a password.
///
/// An archive written before mxv read origins as a [`RepoUrl`] can record
/// an origin that [`RepoUrl::parse`] refuses, such as one with a query.
/// Such a record still reads, and writes back the same text, so the
/// archive stays whole, but [`ArchivedOrigin::url`] refuses it and its
/// `Debug` does not print it.
#[derive(Clone, PartialEq, Eq)]
pub struct ArchivedOrigin(Recorded);

/// What the record's text of an [`ArchivedOrigin`] is.
#[derive(Clone, PartialEq, Eq)]
enum Recorded {
    /// A URL that [`RepoUrl::parse`] reads.
    Read(RepoUrl),
    /// The text of an older record that [`RepoUrl::parse`] refuses, kept
    /// only to write the record back unchanged.
    Refused {
        /// The text as the record holds it.
        text: String,
        /// Why it is refused.
        refusal: RepoUrlError,
    },
}

impl ArchivedOrigin {
    /// Returns the URL, or why the record's text is refused.
    ///
    /// # Errors
    ///
    /// Returns the refusal of [`RepoUrl::parse`] for an origin that an older
    /// archive recorded.
    pub const fn url(&self) -> Result<&RepoUrl, RepoUrlError> {
        match &self.0 {
            Recorded::Read(url) => Ok(url),
            Recorded::Refused { refusal, .. } => Err(*refusal),
        }
    }
}

impl From<RepoUrl> for ArchivedOrigin {
    fn from(url: RepoUrl) -> Self {
        Self(Recorded::Read(url))
    }
}

impl fmt::Debug for ArchivedOrigin {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.0 {
            Recorded::Read(url) => write!(formatter, "ArchivedOrigin({url})"),
            Recorded::Refused { refusal, .. } => {
                write!(formatter, "ArchivedOrigin(refused: {refusal:?})")
            }
        }
    }
}

impl Serialize for ArchivedOrigin {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match &self.0 {
            Recorded::Read(url) => serializer.collect_str(url),
            Recorded::Refused { text, .. } => serializer.serialize_str(text),
        }
    }
}

impl<'de> Deserialize<'de> for ArchivedOrigin {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        Ok(Self(match RepoUrl::parse(&text) {
            Ok(url) => Recorded::Read(url),
            Err(refusal) => Recorded::Refused { text, refusal },
        }))
    }
}
