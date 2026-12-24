//! Reads the needs of a provider that a workspace has no checkout of, from
//! the default branch of its origin's mirror, for `mxv add --needed`.

use std::path::Path;

use super::{Mode, Workspaces};
use crate::backend::Backend as _;
use crate::error::Error;
use crate::git::Git;
use crate::manifest::Manifest;
use crate::mirror::RepoOrigin;
use crate::needs::follow::{Fetched, walk_needs};
use crate::needs::{self, need_variables_read};
use crate::repo_url::GitRemote;

impl Workspaces<Git> {
    /// Fetches the mirror of `origin`, as adding a checkout of it would,
    /// and returns the needs of its default branch's `mxv.toml`, each
    /// with whether a starmap file of that branch requires it. A fetch
    /// writes only the mirror, so a dry run of the walk may call it too.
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
        let url = GitRemote::from(origin.url(self.backend.mirror_origin(&mirror)?));
        let base = match self.origin_base(&mirror, &url, Mode::Change) {
            Ok(base) => base,
            Err(error) => return Ok(Fetched::Unreachable(error.to_string())),
        };
        let branch = base.strip_prefix("refs/remotes/origin/").unwrap_or(&base);
        let manifest_file = self.host.manifest_file();
        let Some(text) = Git.mirror_file(&mirror, branch, manifest_file)? else {
            return Ok(Fetched::NoManifest);
        };
        let read = |path: &Path| {
            Git.mirror_file(&mirror, branch, &path.to_string_lossy())
                .ok()
                .flatten()
        };
        let (declares, bound) = match Manifest::parse(&text, Path::new(manifest_file)) {
            Ok(manifest) => {
                let units: Vec<String> = manifest
                    .processes
                    .keys()
                    .chain(manifest.containers.keys())
                    .map(ToString::to_string)
                    .collect();
                (units, need_variables_read(&manifest, &read))
            }
            Err(_) => (Vec::new(), Vec::new()),
        };
        let parsed = needs::parse(&text, &|unit| declares.iter().any(|known| known == unit));
        Ok(Fetched::Needs(walk_needs(&parsed.declared.needs, &bound)))
    }
}
