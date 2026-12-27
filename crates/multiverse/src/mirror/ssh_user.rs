//! The SSH user that an origin's URL names. A person chooses the user that
//! mxv logs in as, so an origin of a committed file that names another user
//! than `git` waits for an address of the person's.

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
}
