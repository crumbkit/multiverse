//! The text and the next step of an origin URL that mxv refuses.

use std::fmt;
use std::path::Path;

use crumbkit::{Field, Recovery};
use multiverse::RepoUrlError;

use super::steps::retry_after;

/// Writes why mxv refuses a `--repo` URL that `refusal` refuses.
pub(super) fn fmt_refused(
    formatter: &mut fmt::Formatter<'_>,
    refusal: RepoUrlError,
) -> fmt::Result {
    let tail = match refusal {
        RepoUrlError::UserInfo => ", which mxv does not take on its command line",
        RepoUrlError::Query => ", which can carry a credential, and an origin holds neither",
        RepoUrlError::Scheme => {
            "; an origin uses ssh, git, http or https, or is a path on this machine"
        }
        RepoUrlError::Option | RepoUrlError::Malformed | _ => "",
    };
    write!(formatter, "the --repo value is a URL {refusal}{tail}")
}

/// Returns what to do about a `--repo` URL that `refusal` refuses.
pub(super) const fn origin_recovery(refusal: RepoUrlError) -> &'static str {
    match refusal {
        RepoUrlError::UserInfo => {
            "give the URL without the user name and password, such as https://github.com/acme/app, and set up git's credential helper to supply the password"
        }
        RepoUrlError::Query => {
            "give the URL without its query and fragment, such as https://github.com/acme/app, and set up git's credential helper to supply a token"
        }
        RepoUrlError::Scheme => {
            "give an ssh, git, http or https URL, the short form such as github.com/acme/app, or the path of a repository on this machine"
        }
        RepoUrlError::Host => {
            "give the URL with its host in ASCII form, such as xn--bcher-kva.example, or use a host name in place of an IPv6 address with a zone"
        }
        RepoUrlError::Option | RepoUrlError::Malformed | _ => {
            "give the path of a repository on this machine, a git URL, or the short form such as github.com/acme/app"
        }
    }
}

/// Returns what to do about the origin of the repository at `repository`,
/// which `refusal` refuses. The origin exists, so the step changes it.
pub(crate) fn repository_origin_recovery(repository: &Path, refusal: RepoUrlError) -> Recovery {
    retry_after(format!(
        "set {} with {}",
        match refusal {
            RepoUrlError::Query => "the origin without the query",
            RepoUrlError::UserInfo => "the origin without the user name and password",
            RepoUrlError::Host => {
                "the origin with its host in ASCII form, such as xn--bcher-kva.example, or use a host name in place of an IPv6 address with a zone,"
            }
            RepoUrlError::Scheme | RepoUrlError::Option | RepoUrlError::Malformed | _ => {
                "an ssh, git, http or https origin, or a path on this machine,"
            }
        },
        crate::command::git_in(
            repository,
            &[&"remote", &"set-url", &"origin"],
            "<url>",
            "remote set-url origin"
        )
    ))
}

/// Returns the values at fault in a failure that names the origin `origin`
/// and its mirror `mirror`.
pub(super) fn origin_fields<'a>(origin: &multiverse::RepoUrl, mirror: &Path) -> Vec<Field<'a>> {
    vec![
        Field::new("origin", origin.to_string()),
        Field::new("mirror", super::shown(mirror)),
    ]
}
