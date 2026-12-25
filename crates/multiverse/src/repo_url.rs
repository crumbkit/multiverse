//! The URL of a repository's origin, read once where it enters mxv.
//!
//! A person writes an origin to mxv in three places: `mxv new --repo`, the
//! `repo` key of a need and the `repo` key of a deployed table. Each is read
//! by [`RepoUrl::parse`], which refuses a URL that can carry a credential.
//! The origin of the person's own repository is read from git by
//! [`RepoUrl::from_remote`], which removes a password, because git already
//! keeps that URL in the repository's config. Both refuse a path that has a component
//! of the form `user:password@host`, such as a URL written without its scheme. No
//! [`RepoUrl`] read from a URL or the scp-like form holds a password, a query or a
//! fragment, so printing one shows no credential. A path is kept and printed as given.
//!
//! This module depends on the standard library only.

use std::fmt;
use std::path::PathBuf;

mod read;
#[cfg(test)]
mod tests;

use read::{Credential, read};
pub(crate) use read::{decoded, holds_sign_in, scp_like};

/// The URL of a repository: a hosted repository, or a path on this machine.
///
/// The host is the one that git contacts for the URL, unless the person's git
/// or ssh configuration replaces it: `remote` refuses a URL whose host git
/// reads differently.
///
/// Its `Display` prints the URL as it was given, without the user
/// information of an http, https or git URL; an SSH URL and the scp-like
/// form keep their user name. No method returns the text it was read from.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum RepoUrl {
    /// A hosted repository, such as `https://github.com/acme/app` or
    /// `git@github.com:acme/app.git`.
    Remote {
        /// The scheme as given, such as `https` or `HTTPS`, or `None` for
        /// git's scp-like form `user@host:path`.
        scheme: Option<String>,
        /// The user name of an SSH URL or of the scp-like form, such as
        /// `git`. An http, https or git URL has none.
        ssh_user: Option<String>,
        /// The host as given, such as `GitHub.com` or `[::1]`.
        host: String,
        /// The port as given, such as `2222`, when the URL names one.
        port: Option<String>,
        /// The path after the host and its `/` or `:`, such as
        /// `acme/app.git`.
        path: String,
    },
    /// A repository on this machine, named by a path or a `file://` URL.
    Local {
        /// `file` as given, such as `file` or `FILE`, for a `file://` URL, or
        /// `None` for a path.
        scheme: Option<String>,
        /// The path, which may be relative to the repository that names it.
        path: PathBuf,
    },
}

/// Why a text is not a repository URL that mxv takes. It holds no part of
/// the text, so a refusal never shows the credential it refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum RepoUrlError {
    /// The URL holds user information that can be a credential: a user name
    /// or a password in an http, https or git URL, a password in an SSH URL
    /// or the scp-like form, or an `@` in its path, as another URL's
    /// credential written into the path gives. A path with a component of
    /// the form `user:password@host` counts. An encoded SSH user name that
    /// decodes to a character other than letters, digits and `@._+-`, and
    /// user information that makes git read another host, count too.
    UserInfo,
    /// The URL has a query or a fragment, which can carry a token.
    Query,
    /// The URL's scheme is not one mxv fetches from: ssh, git+ssh, ssh+git,
    /// git, http, https or file. git's `<transport>::<address>` form counts
    /// as another scheme.
    Scheme,
    /// The text or its host starts with `-`, which git would read as an
    /// option.
    Option,
    /// The URL names no host or no path of a repository.
    Malformed,
    /// The text holds a character that no repository origin holds.
    Character,
    /// The URL's port is not a number up to 65535, such as `99999`.
    Port,
    /// The URL's host is neither ASCII letters, digits and `._+-` nor an
    /// IPv6 address in brackets without a zone, so git could read it as
    /// another host. A host name that is not ASCII, an IPv6 address with a
    /// zone and a host with a `%` count.
    Host,
}

/// The origin of the person's own repository, as git's config holds it,
/// which mxv passes to git and prints only as its [`RepoUrl`].
///
/// It has no `Display`, and its `Debug` prints `GitRemote(..)`, because
/// the text may hold the password that git's config keeps.
#[derive(Clone, PartialEq, Eq)]
pub struct GitRemote {
    /// The URL without its password.
    url: RepoUrl,
    /// The text that git reads.
    text: String,
}

impl RepoUrl {
    /// Returns the URL that `text`, written by a person to mxv, names.
    ///
    /// # Errors
    ///
    /// Returns [`RepoUrlError::UserInfo`] for a user name or password in an
    /// http, https or git URL, a password in an SSH URL or the scp-like
    /// form, user information that git reads as a part of the host, an
    /// `@` in the path, or a path with a component of the form
    /// `user:password@host`; [`RepoUrlError::Query`] for a query or a
    /// fragment; [`RepoUrlError::Scheme`] for any other scheme;
    /// [`RepoUrlError::Option`] for a text or host that starts with `-`;
    /// [`RepoUrlError::Malformed`] for a URL with no host or path;
    /// [`RepoUrlError::Port`] for a port that is not a number up to 65535;
    /// and [`RepoUrlError::Host`] for
    /// a host that is neither ASCII letters, digits and `._+-` nor a
    /// bracketed IPv6 address without a zone.
    pub fn parse(text: &str) -> Result<Self, RepoUrlError> {
        read(text, Credential::Refuse)
    }

    /// Returns the origin that git's config holds as `text`, for the
    /// person's own repository. A password, and the user name of an http or
    /// https URL, is left out of the [`RepoUrl`] and kept in the
    /// [`GitRemote`] that git reads.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`RepoUrl::parse`] other than for user
    /// information, which an `@` in the path of a URL and a path with a
    /// component of the form `user:password@host` still give, as do user
    /// information that makes git read another host and any user
    /// information of a `git://` URL, which git reads as a part of the
    /// host.
    pub fn from_remote(text: &str) -> Result<GitRemote, RepoUrlError> {
        let text = text.trim();
        let url = read(text, Credential::Remove)?;
        Ok(GitRemote {
            url,
            text: text.to_owned(),
        })
    }
}

impl GitRemote {
    /// Returns the URL without its password, which is what mxv prints and
    /// records.
    #[must_use]
    pub const fn url(&self) -> &RepoUrl {
        &self.url
    }

    /// Returns the text that git reads, which may hold a password from the
    /// person's repository config. It goes only on git's command line,
    /// after `--` wherever git takes one.
    #[must_use]
    pub fn for_git(&self) -> &str {
        &self.text
    }

    /// Reports whether reading the origin left sign-in details, which may be
    /// a user name, a password or a token, out of its [`RepoUrl`], so the
    /// text that git reads differs from the text that [`GitRemote::url`]
    /// prints.
    #[must_use]
    pub fn dropped_password(&self) -> bool {
        self.url.to_string() != self.text
    }
}

impl From<RepoUrl> for GitRemote {
    /// Returns the remote that git reads as the text `url` prints.
    fn from(url: RepoUrl) -> Self {
        let text = url.to_string();
        Self { url, text }
    }
}

impl fmt::Debug for GitRemote {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("GitRemote(..)")
    }
}

impl fmt::Display for RepoUrl {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Remote {
                scheme,
                ssh_user,
                host,
                port,
                path,
            } => {
                if let Some(scheme) = scheme {
                    write!(formatter, "{scheme}://")?;
                }
                if let Some(user) = ssh_user {
                    write!(formatter, "{user}@")?;
                }
                formatter.write_str(host)?;
                if let Some(port) = port {
                    write!(formatter, ":{port}")?;
                }
                let separator = if scheme.is_some() { '/' } else { ':' };
                write!(formatter, "{separator}{path}")
            }
            Self::Local { scheme, path } => {
                if let Some(scheme) = scheme {
                    write!(formatter, "{scheme}://")?;
                }
                write!(formatter, "{}", path.display())
            }
        }
    }
}

impl fmt::Display for RepoUrlError {
    /// Writes what is wrong as a phrase that follows "a URL", such as "with
    /// a query or a fragment".
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::UserInfo => "that holds a user name or a password",
            Self::Query => "with a query or a fragment",
            Self::Scheme => "whose scheme mxv does not fetch from",
            Self::Option => "that starts with `-`, which git would read as an option",
            Self::Malformed => "that names no host and path of a repository",
            Self::Character => "that holds a character that a repository origin cannot hold",
            Self::Port => "whose port is not a number from 0 to 65535",
            Self::Host => {
                "whose host mxv does not take: a host name must use ASCII letters, digits or `._+-`, and an IPv6 address must be in brackets and have no zone"
            }
        })
    }
}

impl std::error::Error for RepoUrlError {}
