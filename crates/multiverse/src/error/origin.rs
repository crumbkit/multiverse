//! The text of a repository's origin that mxv refuses, and the end of the
//! text of a failed fetch from an origin.

use std::fmt;
use std::path::Path;

use crate::printable::{path_in_quotes, printable};
use crate::repo_url::RepoUrlError;

/// Writes the text of [`Error::OriginRefused`](super::Error::OriginRefused)
/// for the repository at `repository`, whose origin `refusal` refuses.
pub(super) fn fmt_refused(
    formatter: &mut fmt::Formatter<'_>,
    repository: &Path,
    refusal: RepoUrlError,
) -> fmt::Result {
    let tail = match refusal {
        RepoUrlError::UserInfo | RepoUrlError::Query => ", which mxv does not fetch from",
        RepoUrlError::Scheme
        | RepoUrlError::Option
        | RepoUrlError::Malformed
        | RepoUrlError::Character
        | RepoUrlError::Port
        | RepoUrlError::Host => "",
    };
    write!(
        formatter,
        "the origin of the repository at {} is a URL {refusal}{tail}",
        path_in_quotes(repository)
    )
}

/// Returns `message` after `: `, or nothing when it is empty, for the end
/// of a failure's text.
pub(super) fn detail(message: &str) -> String {
    if message.is_empty() {
        String::new()
    } else {
        format!(": {}", printable(message))
    }
}
