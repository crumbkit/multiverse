//! The SSH user and the host that an origin's URL names. mxv never logs in as
//! a user that a committed file names, other than `git`, so such an origin
//! waits for an address of the person's.

use super::RepoOrigin;
use crate::repo_url::RepoUrl;

/// The SSH user that every hosted repository without a user of its own has.
const GIT: &str = "git";

impl RepoOrigin {
    /// Reports whether the origin's URL names an SSH user other than `git`.
    /// The short form, a URL without a user and a URL that is not fetched
    /// over SSH name none. A user counts as the URL writes it, so `%67it`,
    /// which git decodes to `git`, is another one.
    #[must_use]
    pub fn names_another_user(&self) -> bool {
        match &self.url {
            RepoUrl::Remote { ssh_user, .. } => ssh_user.as_deref().is_some_and(|user| user != GIT),
            RepoUrl::Local { .. } => false,
        }
    }

    /// Returns the origin as it prints, without an SSH user other than
    /// `git`.
    #[must_use]
    pub fn without_another_user(&self) -> String {
        if !self.names_another_user() {
            return self.to_string();
        }
        let mut url = self.url.clone();
        if let RepoUrl::Remote { ssh_user, .. } = &mut url {
            *ssh_user = None;
        }
        url.to_string()
    }

    /// Returns the URL that git fetches an origin of a committed file from
    /// when the mirror records no address: the file's own URL with the host in
    /// lower case. ssh compares a host with the person's settings as it is
    /// given, so each spelling of the host gets the same settings.
    pub(crate) fn committed_url(&self) -> RepoUrl {
        let mut url = self.url.clone();
        if let RepoUrl::Remote { host, .. } = &mut url {
            host.make_ascii_lowercase();
        }
        url
    }
}
