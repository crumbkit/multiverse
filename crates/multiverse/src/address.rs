//! The address that a mirror is fetched from, with who chose it.
//!
//! mxv keeps one mirror for each origin, whatever address spells it, and the
//! mirror records the address that a later short form, such as
//! `github.com/acme/app`, is fetched from. Only an address that the person
//! chose is recorded, so an address never goes to a fetch without its
//! [`ChosenBy`].

use crate::repo_url::GitRemote;

/// Who chose an [`Address`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChosenBy {
    /// The person, with the URL of a `--repo` or with the origin of their
    /// own repository that they name by its path. The mirror records the
    /// address.
    Person,
    /// A file that a repository commits, such as a need's `repo`, or a place
    /// that can hold an address from one, such as the origin of a
    /// workspace's checkout or of an archive. The mirror's record stays as
    /// it is.
    Committed,
}

/// The address of an origin and who chose it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Address {
    /// The URL that git fetches from.
    pub url: GitRemote,
    /// Who chose it.
    pub chosen_by: ChosenBy,
}

/// Reports whether `address`, the value of a remote in a git configuration,
/// holds user information that can be a credential: a user name or a password,
/// other than the user name of an SSH address.
pub(crate) fn holds_sign_in(address: &str) -> bool {
    let Some((scheme, rest)) = address.split_once("://") else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    let Some((user, _)) = authority.rsplit_once('@') else {
        return false;
    };
    let ssh = ["ssh", "git+ssh", "ssh+git"].contains(&scheme.to_ascii_lowercase().as_str());
    !ssh || user.contains(':')
}
