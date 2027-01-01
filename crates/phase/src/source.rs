//! Where an app's program comes from: a published release or a checkout
//! that phase builds.

use std::fmt;
use std::path::PathBuf;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::name::text::{TextFault, only, starts_alphanumeric, within};

#[cfg(test)]
mod tests;

/// The most bytes of a release version. A longer one is refused with
/// [`BadSourceText::TooLong`].
pub const MOST_VERSION_BYTES: usize = 128;

/// The most bytes of a GitHub repository's `owner/name`. A longer one is
/// refused with [`BadSourceText::TooLong`].
pub const MOST_REPOSITORY_BYTES: usize = 140;

/// Where an app's program comes from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase", deny_unknown_fields)]
pub enum Source {
    /// A published release, which phase downloads, verifies and keeps in a
    /// content-addressed cache. A host app uses it.
    #[non_exhaustive]
    Release {
        /// The release's version, which is its tag.
        version: Version,
        /// Where the release's asset is and how phase verifies it.
        spec: ReleaseSpec,
    },
    /// The workspace's checkout of the app's repository. A host app uses
    /// it, and its processes start in the checkout.
    #[non_exhaustive]
    Checkout {
        /// The checkout's absolute directory.
        dir: PathBuf,
        /// How phase builds the app's program in the checkout, or `None`
        /// when the processes run commands from the checkout, such as
        /// `npm run dev`, and no process names `{program}`.
        #[serde(default)]
        build: Option<BuildSpec>,
    },
}

impl Source {
    /// Returns the source of a release of `version`, found and verified as
    /// `spec` says.
    #[must_use]
    pub const fn release(version: Version, spec: ReleaseSpec) -> Self {
        Self::Release { version, spec }
    }

    /// Returns the source of the checkout in `dir`, built as `build` says,
    /// or not built when `build` is `None`.
    #[must_use]
    pub const fn checkout(dir: PathBuf, build: Option<BuildSpec>) -> Self {
        Self::Checkout { dir, build }
    }
}

/// Where a release's asset is and how phase verifies it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct ReleaseSpec {
    /// The repository that publishes the release.
    pub repository: GithubRepository,
    /// The asset's file name.
    pub asset: AssetName,
    /// The path of the program inside the asset. It is relative and holds no
    /// `..`.
    pub binary: PathBuf,
    /// How phase verifies the asset before it runs the program.
    pub verify: Verification,
}

impl ReleaseSpec {
    /// Returns the spec of a release of `repository` whose `asset` holds the
    /// program at `binary`, verified by `verify`.
    #[must_use]
    pub const fn new(
        repository: GithubRepository,
        asset: AssetName,
        binary: PathBuf,
        verify: Verification,
    ) -> Self {
        Self {
            repository,
            asset,
            binary,
            verify,
        }
    }
}

/// How phase verifies a release's asset.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[non_exhaustive]
pub enum Verification {
    /// A build attestation that ties the asset to the repository's CI.
    Attestation,
    /// A SHA-256 digest that the release publishes.
    Sha256,
    /// A minisign signature that the release publishes.
    Minisign,
}

/// How phase builds an app's program in its checkout.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct BuildSpec {
    /// The build command and its arguments, as separate values. No shell
    /// reads them. The command runs in the checkout.
    pub run: Vec<String>,
    /// The path of the built program, relative to the checkout. It holds no
    /// `..`.
    pub output: PathBuf,
}

impl BuildSpec {
    /// Returns the spec of a build that runs `run` and leaves the program at
    /// `output`.
    #[must_use]
    pub const fn new(run: Vec<String>, output: PathBuf) -> Self {
        Self { run, output }
    }
}

/// The reason that a text is not a valid version, repository or asset name.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum BadSourceText {
    /// The text is empty.
    Empty,
    /// The text holds more bytes than its limit.
    TooLong,
    /// The text starts with a character other than an ASCII letter or digit.
    BadStart,
    /// The text holds this character, which it never holds.
    #[non_exhaustive]
    BadCharacter(char),
    /// A repository is not exactly `owner/name` with both parts non-empty
    /// and neither part `.` or `..`.
    NotOwnerAndName,
    /// An asset name is empty, `.` or `..`, or holds a `/`.
    BadFileName,
}

impl fmt::Display for BadSourceText {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => formatter.write_str("the text is empty"),
            Self::TooLong => formatter.write_str("the text is longer than its limit"),
            Self::BadStart => formatter
                .write_str("the text starts with a character other than a letter or a digit"),
            Self::BadCharacter(character) => {
                write!(formatter, "the text holds the character {character:?}")
            }
            Self::NotOwnerAndName => formatter.write_str("the repository is not `owner/name`"),
            Self::BadFileName => formatter.write_str("the asset name does not name a file"),
        }
    }
}

impl std::error::Error for BadSourceText {}

impl From<TextFault> for BadSourceText {
    fn from(fault: TextFault) -> Self {
        match fault {
            TextFault::Empty => Self::Empty,
            TextFault::TooLong => Self::TooLong,
            TextFault::BadStart => Self::BadStart,
            TextFault::BadCharacter(character) => Self::BadCharacter(character),
        }
    }
}

/// Implements the text accessor, `FromStr`, the conversion to `String` and
/// `Display` of a type whose `TryFrom<String>` checks it.
macro_rules! text_type {
    ($name:ident) => {
        impl $name {
            /// Returns the value as text.
            #[must_use]
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl FromStr for $name {
            type Err = BadSourceText;

            fn from_str(text: &str) -> Result<Self, BadSourceText> {
                Self::try_from(text.to_owned())
            }
        }

        impl From<$name> for String {
            fn from(value: $name) -> Self {
                value.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str(&self.0)
            }
        }
    };
}

/// The version of a release, which is its git tag, such as `v1.2.0`.
///
/// A version holds 1 to [`MOST_VERSION_BYTES`] ASCII letters, digits, `.`,
/// `-`, `+` and `_`, and starts with a letter or a digit.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Version(String);

impl TryFrom<String> for Version {
    type Error = BadSourceText;

    fn try_from(text: String) -> Result<Self, BadSourceText> {
        within(&text, MOST_VERSION_BYTES)?;
        only(&text, ".-+_")?;
        starts_alphanumeric(&text)?;
        Ok(Self(text))
    }
}

text_type!(Version);

/// A GitHub repository, written `owner/name`, such as
/// `crumbkit/example-api`.
///
/// Each part holds ASCII letters, digits, `.`, `-` and `_`, and is neither
/// `.` nor `..`. The whole holds at most [`MOST_REPOSITORY_BYTES`] bytes.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct GithubRepository(String);

impl GithubRepository {
    /// Returns the owner, the part before the `/`.
    #[must_use]
    pub fn owner(&self) -> &str {
        self.0.split_once('/').map_or("", |(owner, _)| owner)
    }

    /// Returns the repository's name, the part after the `/`.
    #[must_use]
    pub fn name(&self) -> &str {
        self.0.split_once('/').map_or("", |(_, name)| name)
    }
}

impl TryFrom<String> for GithubRepository {
    type Error = BadSourceText;

    fn try_from(text: String) -> Result<Self, BadSourceText> {
        within(&text, MOST_REPOSITORY_BYTES)?;
        only(&text, "./-_")?;
        match text.split_once('/') {
            Some((owner, name)) if is_part(owner) && is_part(name) => Ok(Self(text)),
            _ => Err(BadSourceText::NotOwnerAndName),
        }
    }
}

text_type!(GithubRepository);

/// Reports whether `part` is one component of a path that names something:
/// not empty, `.` or `..`, and without a `/`.
fn is_part(part: &str) -> bool {
    !part.is_empty() && part != "." && part != ".." && !part.contains('/')
}

/// The file name of a release's asset, in which `{target}` stands for the
/// Rust target triple of this machine, such as
/// `example-api-{target}.tar.gz`. It is not empty, `.` or `..`, and holds
/// no `/`.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct AssetName(String);

impl TryFrom<String> for AssetName {
    type Error = BadSourceText;

    fn try_from(text: String) -> Result<Self, BadSourceText> {
        if is_part(&text) {
            Ok(Self(text))
        } else {
            Err(BadSourceText::BadFileName)
        }
    }
}

text_type!(AssetName);
