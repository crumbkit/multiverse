//! Why `mxv needs` cannot read a checkout, as a failure with a code and a
//! next step.

use std::fmt;
use std::path::Path;

use crumbkit::{Code, Failure, Recovery};
use multiverse::{RepoUrlError, in_quotes};

use crate::failures::origin::repository_origin_recovery;
use crate::failures::steps::retry_after;

/// The code of a directory that is missing or outside any git checkout.
pub const NEEDS_NOT_A_CHECKOUT: Code = Code::from_spelling("mxv::needs::not_a_checkout");
/// The code of a checkout whose `origin` remote is missing or names no
/// hosted repository.
pub const NEEDS_NO_ORIGIN: Code = Code::from_spelling("mxv::needs::no_origin");

/// A failure of `mxv needs` for one directory.
#[derive(Debug, Failure)]
pub(crate) enum NeedsFailure {
    /// The directory is missing or outside any git checkout.
    #[failure(
        code = NEEDS_NOT_A_CHECKOUT,
        hint = "pass --repo a directory inside a git checkout",
        field(dir = dir)
    )]
    NotACheckout {
        /// The directory, made absolute.
        dir: String,
    },
    /// The checkout has no `origin` remote, or its URL names no hosted
    /// repository, such as a path on this machine.
    #[failure(
        code = NEEDS_NO_ORIGIN,
        recovery = origin_missing(dir),
        field(dir = dir)
    )]
    NoOrigin {
        /// The checkout's top directory.
        dir: String,
    },
    /// The checkout's `origin` remote exists, but mxv refuses its URL, such
    /// as one with a query, or it names no hosted repository, such as a
    /// path on this machine.
    #[failure(
        code = NEEDS_NO_ORIGIN,
        recovery = origin_not_hosted(dir, *refusal),
        field(dir = dir)
    )]
    OriginNotHosted {
        /// The checkout's top directory.
        dir: String,
        /// Why mxv refuses the URL, or `None` for a URL that mxv reads but
        /// that names no hosted repository. It holds no part of the URL.
        refusal: Option<RepoUrlError>,
    },
}

/// Returns what to do about the checkout `dir`, which has no `origin`.
pub(crate) fn origin_missing(dir: &str) -> Recovery {
    retry_after(format!(
        "give the checkout an origin remote with a hosted URL, such as {}",
        crate::command::git_in(
            Path::new(dir),
            &[&"remote", &"add", &"origin"],
            EXAMPLE_URL,
            "remote add origin"
        )
    ))
}

/// Returns what to do about the `origin` of the checkout `dir`, which
/// exists, so the step changes it with `git remote set-url`.
pub(crate) fn origin_not_hosted(dir: &str, refusal: Option<RepoUrlError>) -> Recovery {
    match refusal {
        Some(refusal) => repository_origin_recovery(Path::new(dir), refusal),
        None => retry_after(format!(
            "set the checkout's origin to a hosted URL, such as with {}",
            crate::command::git_in(
                Path::new(dir),
                &[&"remote", &"set-url", &"origin"],
                EXAMPLE_URL,
                "remote set-url origin"
            )
        )),
    }
}

/// The hosted URL that the hints of [`origin_missing`] and
/// [`origin_not_hosted`] give as an example, after the command.
const EXAMPLE_URL: &str = "https://github.com/<owner>/<repository>";

impl fmt::Display for NeedsFailure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotACheckout { dir } => write!(
                formatter,
                "{} is missing or is outside any git checkout, so mxv reads no needs from it",
                in_quotes(dir)
            ),
            Self::OriginNotHosted {
                dir,
                refusal: Some(refusal),
            } => write!(
                formatter,
                "the origin of the checkout {} is a URL {refusal}, so mxv cannot give its origin key",
                in_quotes(dir)
            ),
            Self::NoOrigin { dir } | Self::OriginNotHosted { dir, refusal: None } => write!(
                formatter,
                "the checkout {} has no origin remote whose URL names a hosted repository, such as https://github.com/acme/app, so mxv cannot give its origin key",
                in_quotes(dir)
            ),
        }
    }
}

impl std::error::Error for NeedsFailure {}
