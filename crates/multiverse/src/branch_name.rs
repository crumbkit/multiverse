//! The name of a branch of an origin, as mxv takes it.
//!
//! Other people write the names of an origin's branches, and a name reaches
//! git as an argument, a command that mxv prints and the `AGENTS.md` that an
//! agent reads. mxv therefore takes only a name of ASCII letters, digits and
//! `/ . _ - + @ # =` that also follows git's own rules for a branch name
//! (git-check-ref-format(1)). No such name is an option of git, holds a
//! quote, a backtick or a space, or needs an escape.

use std::fmt;

#[cfg(test)]
mod tests;

/// The most bytes of a [`BranchName`]: what a file name of 255 bytes leaves
/// after `refs/heads/`.
pub const MOST_BRANCH_BYTES: usize = 244;

/// The characters that a [`BranchName`] holds besides ASCII letters and
/// digits.
const PUNCTUATION: &str = "/._-+@#=";

/// The name of a branch, without `refs/heads/`, such as `fix/login`.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BranchName(String);

impl BranchName {
    /// Returns the name as text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Returns the branch's reference in the repository that holds it, such
    /// as `refs/heads/fix/login`.
    pub(crate) fn reference(&self) -> String {
        format!("refs/heads/{}", self.0)
    }
}

impl fmt::Display for BranchName {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

/// Why a text is not a [`BranchName`]. It prints as a clause about the name,
/// such as `it starts with -`, and holds no part of the text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum BadBranchName {
    /// The text is empty.
    Empty,
    /// The text holds more than [`MOST_BRANCH_BYTES`] bytes.
    TooLong,
    /// The text holds a character that a branch name never holds.
    Character,
    /// The text starts with `-`, so git would read it as an option.
    Dash,
    /// The text is `HEAD` or `@`, which git reads as another name.
    Reserved,
    /// The text holds `..` or ends with `.`.
    Dots,
    /// The text starts or ends with `/`, or holds `//`.
    Slashes,
    /// A part of the text between slashes starts with `.` or ends with
    /// `.lock`.
    Part,
}

impl fmt::Display for BadBranchName {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => formatter.write_str("it is empty"),
            Self::TooLong => write!(formatter, "it is longer than {MOST_BRANCH_BYTES} bytes"),
            Self::Character => formatter.write_str(
                "it holds a character other than ASCII letters, digits and / . _ - + @ # =",
            ),
            Self::Dash => formatter.write_str("it starts with -"),
            Self::Reserved => formatter.write_str("git reads it as the name of something else"),
            Self::Dots => formatter.write_str("it holds .. or ends with ."),
            Self::Slashes => formatter.write_str("it starts or ends with / or holds //"),
            Self::Part => {
                formatter.write_str("a part of it between slashes starts with . or ends with .lock")
            }
        }
    }
}

impl std::error::Error for BadBranchName {}

/// Returns the rule that `text` breaks, or `None` when it is a branch name.
fn broken_rule(text: &str) -> Option<BadBranchName> {
    let allowed =
        |character: char| character.is_ascii_alphanumeric() || PUNCTUATION.contains(character);
    if text.is_empty() {
        Some(BadBranchName::Empty)
    } else if text.len() > MOST_BRANCH_BYTES {
        Some(BadBranchName::TooLong)
    } else if !text.chars().all(allowed) {
        Some(BadBranchName::Character)
    } else if text.starts_with('-') {
        Some(BadBranchName::Dash)
    } else if text == "HEAD" || text == "@" {
        Some(BadBranchName::Reserved)
    } else if text.contains("..") || text.ends_with('.') {
        Some(BadBranchName::Dots)
    } else if text.split('/').any(str::is_empty) {
        Some(BadBranchName::Slashes)
    } else if text
        .split('/')
        .any(|part| part.starts_with('.') || part.ends_with(".lock"))
    {
        Some(BadBranchName::Part)
    } else {
        None
    }
}

impl TryFrom<String> for BranchName {
    type Error = BadBranchName;

    fn try_from(text: String) -> Result<Self, BadBranchName> {
        match broken_rule(&text) {
            Some(rule) => Err(rule),
            None => Ok(Self(text)),
        }
    }
}

impl std::str::FromStr for BranchName {
    type Err = BadBranchName;

    fn from_str(text: &str) -> Result<Self, BadBranchName> {
        Self::try_from(text.to_owned())
    }
}
