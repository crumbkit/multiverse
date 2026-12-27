//! The check of `mxv add --needed` that each provider of a walk can take its
//! folder, which it makes before it adds the first one.

use super::Walk;
use crate::mirror::RepoOrigin;

/// Why a provider of the walk cannot take its folder.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Holder {
    /// A provider that the walk found earlier, with this origin, takes it.
    Provider(RepoOrigin),
    /// A checkout that the workspace has is in it.
    Checkout,
    /// A file, a directory or a symbolic link of the workspace's directory
    /// has the name.
    Path,
    /// The name is no folder name, for this reason, as
    /// [`folder_name`](crate::folder_name) gives it.
    Invalid(String),
}

/// A provider of the walk that cannot take its folder, so `mxv add` of it
/// would fail.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Clash {
    /// The folder.
    pub folder: String,
    /// The origin of the provider that would take it.
    pub origin: RepoOrigin,
    /// Why the provider cannot take it.
    pub holder: Holder,
}

impl Walk {
    /// Returns the first provider to add that cannot take its folder:
    /// `holder_of` gives a reason for the folder, as
    /// [`Workspaces::provider_folder`](crate::Workspaces::provider_folder)
    /// does, or a provider found before it takes the folder, compared
    /// without case. Two repositories with one last name, such as
    /// `github.com/acme/auth` and `github.com/other/auth`, both get the
    /// folder `auth`. `mxv add` of such a provider would fail, so
    /// `mxv add --needed` checks this before it adds anything.
    ///
    /// # Errors
    ///
    /// Returns the first error of `holder_of`.
    pub fn clash<E>(
        &self,
        holder_of: impl Fn(&str) -> Result<Option<Holder>, E>,
    ) -> Result<Option<Clash>, E> {
        for (index, (origin, folder)) in self.adds.iter().enumerate() {
            let earlier = || {
                self.adds
                    .iter()
                    .take(index)
                    .find(|(_, taken)| taken.eq_ignore_ascii_case(folder))
                    .map(|(earlier, _)| Holder::Provider(earlier.clone()))
            };
            if let Some(holder) = holder_of(folder)?.or_else(earlier) {
                return Ok(Some(Clash {
                    folder: folder.clone(),
                    origin: origin.clone(),
                    holder,
                }));
            }
        }
        Ok(None)
    }
}
