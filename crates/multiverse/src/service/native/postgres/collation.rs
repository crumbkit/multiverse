//! The collations that a manifest names in the `collation` of a postgres
//! service, and the ICU rule with which mxv gives a database each one's
//! order of text.
//!
//! The list is closed, so mxv writes the rule itself and no text of a
//! manifest reaches the SQL. A value joins [`Collation`] only when an app
//! needs it, and once its ICU rule was compared with the server that it
//! stands for. The rule of `en_US.UTF-8` was compared with glibc 2.41 on
//! 3,000 made-up Latin names: PostgreSQL 15 to 18 put 0.001% of the pairs
//! in another order.

use serde::{Deserialize, Serialize};

/// The rules by which the database of a postgres service compares text.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[non_exhaustive]
pub enum Collation {
    /// American English, as a Linux server with the locale `en_US.UTF-8`
    /// sorts it.
    #[serde(rename = "en_US.UTF-8")]
    EnUsUtf8,
}

impl Collation {
    /// Every collation that mxv knows.
    pub const ALL: [Self; 1] = [Self::EnUsUtf8];

    /// Returns the collation whose name is exactly `name`, or `None` when it
    /// is not on the list.
    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|collation| collation.as_str() == name)
    }

    /// Returns the collation's name, as a server with that locale answers
    /// `SHOW lc_collate`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::EnUsUtf8 => "en_US.UTF-8",
        }
    }

    /// Returns the ICU locale that sorts as the collation does. `ka-shifted`
    /// ignores punctuation until all else is equal, and `kv-symbol` extends
    /// that to symbols such as `+`, as glibc does.
    pub(crate) const fn icu_locale(self) -> &'static str {
        match self {
            Self::EnUsUtf8 => "en-US-u-ka-shifted-kv-symbol",
        }
    }
}
