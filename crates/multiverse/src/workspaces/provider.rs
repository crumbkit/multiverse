//! What `mxv add --needed` reads of a provider that a workspace has no
//! checkout of: its needs, from the default branch of its origin's mirror,
//! and whether its checkout can take its folder.

use std::path::Path;

use super::repo::{folder_name, folder_taken};
use super::{Entry, Mode, Workspaces};
use crate::address::ChosenBy;
use crate::backend::Backend;
use crate::error::Error;
use crate::git::Git;
use crate::manifest::Manifest;
use crate::mirror::RepoOrigin;
use crate::needs::follow::{Fetched, Holder, walk_needs};
use crate::needs::{self, need_variables_read};
use crate::record::Workspace;

impl<B: Backend> Workspaces<B> {
    /// Returns why a new checkout of `workspace` cannot take `folder`, or
    /// `None` when it can. [`Workspaces::add`] refuses the same folders. A
    /// symbolic link that leads nowhere takes its name too.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Inaccessible`] when mxv cannot tell what is at the
    /// folder's path.
    pub fn provider_folder(
        &self,
        workspace: &Workspace,
        folder: &str,
    ) -> Result<Option<Holder>, Error> {
        if let Err(reason) = folder_name(folder) {
            return Ok(Some(Holder::Invalid(reason)));
        }
        let mut checkouts = workspace.checkouts.iter();
        if checkouts.any(|checkout| checkout.name.eq_ignore_ascii_case(folder)) {
            return Ok(Some(Holder::Checkout));
        }
        let taken = folder_taken(folder, std::iter::once(crate::manifest::MANIFEST_FILE))
            || Entry::at(&workspace.path.join(folder))? != Entry::Absent;
        Ok(taken.then_some(Holder::Path))
    }
}

impl Workspaces<Git> {
    /// Fetches the mirror of `origin`, as adding a checkout of it would,
    /// and returns the needs of its default branch's `mxv.toml`, each
    /// with whether a starmap file of that branch requires it. When the
    /// `mxv.toml` does not parse, it returns each need as required, with the
    /// parse error. A fetch writes only the mirror, so a dry run of the walk
    /// may call it too. A committed file names the origin, so the mirror's
    /// record of its address stays as it is. An origin that names an SSH user
    /// other than `git`, and whose mirror records no address, is
    /// [`Fetched::AddressUnknown`], and nothing is fetched or written for it.
    /// Without a mirror directory, the origin is unreachable.
    ///
    /// # Errors
    ///
    /// Returns the failure of reading the mirror after the fetch. A
    /// failed fetch is [`Fetched::Unreachable`], with git's reason.
    pub fn provider_needs(&self, origin: &RepoOrigin) -> Result<Fetched, Error> {
        let Some(mirrors) = &self.mirrors else {
            return Ok(Fetched::Unreachable(
                "mxv keeps no mirrors, so it fetches no origin".to_owned(),
            ));
        };
        let mirror = mirrors.join(origin.key());
        let address = match self.address_of(&mirror, origin, ChosenBy::Committed) {
            Err(Error::AddressUnknown { .. }) => return Ok(Fetched::AddressUnknown),
            address => address?,
        };
        let base = match self.origin_base(&mirror, &address, Mode::Change) {
            Ok(base) => base,
            Err(error) => return Ok(Fetched::Unreachable(error.to_string())),
        };
        let branch = base.strip_prefix("refs/remotes/origin/").unwrap_or(&base);
        let manifest_file = crate::manifest::MANIFEST_FILE;
        let Some(text) = Git.mirror_file(&mirror, branch, manifest_file)? else {
            return Ok(Fetched::NoManifest);
        };
        let read = |path: &Path| {
            Git.mirror_file(&mirror, branch, &path.to_string_lossy())
                .ok()
                .flatten()
        };
        let manifest = match Manifest::parse(&text, Path::new(manifest_file)) {
            Ok(manifest) => manifest,
            Err(error) => {
                let parsed = needs::parse(&text, &|_| false);
                return Ok(Fetched::NeedsUnparsed {
                    needs: walk_needs(&parsed.declared.needs, &[]),
                    reason: error.to_string(),
                });
            }
        };
        let bound = need_variables_read(&manifest, &read);
        let parsed = needs::parse(&text, &|unit| manifest.unit(unit).is_some());
        Ok(Fetched::Needs(walk_needs(&parsed.declared.needs, &bound)))
    }
}
