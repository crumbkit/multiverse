//! A value that mxv passes to a process or a container without showing it,
//! such as the value of an `env` variable, which may be a secret.

use std::fmt;

use secrecy::SecretString;

/// The trait that reads a [`Redacted`], which a module may import beside it.
pub(crate) use secrecy::ExposeSecret;

/// A value that mxv never shows. It holds the value in a
/// [`SecretString`], which overwrites it with zeros when it drops (BASE-24).
/// Its `Debug` prints `<redacted>`, and it implements neither `Display` nor
/// `Serialize`, so it reaches no row, log, error or file. mxv reads it with
/// [`ExposeSecret::expose_secret`] only to build the environment of the
/// process or container that receives it, in the files that
/// rust-standards.toml's BASE-24 binding lists.
#[derive(Clone)]
pub struct Redacted(SecretString);

impl Redacted {
    /// Returns `value`, which mxv will not show.
    pub(crate) fn new(value: String) -> Self {
        Self(SecretString::from(value))
    }
}

impl ExposeSecret<str> for Redacted {
    /// Returns the value, for the environment of the process or container
    /// that receives it.
    fn expose_secret(&self) -> &str {
        self.0.expose_secret()
    }
}

impl From<String> for Redacted {
    /// Returns `value`, which mxv will not show, such as a password that
    /// phase gave one of mxv's own apps in its environment.
    fn from(value: String) -> Self {
        Self::new(value)
    }
}

impl PartialEq for Redacted {
    fn eq(&self, other: &Self) -> bool {
        self.expose_secret() == other.expose_secret()
    }
}

impl Eq for Redacted {}

impl fmt::Debug for Redacted {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("<redacted>")
    }
}

/// A test compares a value with the text it expects without showing it.
#[cfg(test)]
impl PartialEq<&str> for Redacted {
    fn eq(&self, other: &&str) -> bool {
        self.expose_secret() == *other
    }
}
