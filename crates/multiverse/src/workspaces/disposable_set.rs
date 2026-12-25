//! The disposable set of a checkout: the built-in directories, and the globs
//! of the person and of the manifests.

use super::Workspaces;
use crate::backend::Backend;
use crate::disposable::{DisposableSet, DisposableSource, PathGlob};
use crate::lookup::ManifestSource;
use crate::printable::in_quotes;
use crate::record::{Checkout, Workspace};

/// The names of ignored directories that a removal deletes without asking,
/// because a build or an install makes them again. An ignored path is
/// disposable when git reports it as a whole ignored directory, with a
/// trailing `/`, whose own name is one of these, such as `target/` or
/// `web/node_modules/`, or when a glob of the repository's manifest or of
/// [`Workspaces::with_disposable`] matches it. Every other ignored path
/// stops a removal unless the caller allows discarding changes, including
/// `.env`, an ignored file named `build`, an ignored file inside a
/// tracked `dist/` directory, such as `tools/dist/prod.secret`, and a
/// disposable directory that holds a `.git` entry at any depth.
pub const DISPOSABLE: &[&str] = &["target", "node_modules", "dist", "build", ".cache"];

impl<B: Backend> Workspaces<B> {
    /// Returns the disposable set of `checkout` of `workspace`: the
    /// built-in [`DISPOSABLE`] directories, the globs of the one manifest
    /// that the checkout reads, and the person's globs. The manifest is
    /// the workspace manifest when it exists, whose globs count as the
    /// person's own ([`DisposableSource::Workspace`]), or else the
    /// checkout's `mxv.toml`, whose globs only it declares
    /// ([`DisposableSource::Manifest`]). A manifest that cannot be read
    /// adds no globs, so fewer paths are disposable, and the returned
    /// warning says so.
    pub(crate) fn disposable_set(
        &self,
        workspace: &Workspace,
        checkout: &Checkout,
    ) -> (DisposableSet, Option<String>) {
        if workspace.has_several_checkouts() {
            return self.merged_disposable_set(workspace, checkout);
        }
        let inputs = workspace.manifest_inputs_for(Some(checkout));
        // Only a workspace manifest that no repository can have written
        // counts like the config file. One that is a link counts like the
        // repository's own, whose paths wait for a confirmation.
        let linked = inputs.source() == ManifestSource::Workspace && !workspace.manifest_trusted();
        let source = if inputs.source() == ManifestSource::Workspace && !linked {
            DisposableSource::Workspace
        } else {
            DisposableSource::Manifest
        };
        let (declared, warning) = match workspace.manifest_for(Some(checkout)) {
            Ok(manifest) => (
                manifest
                    .map(|manifest| manifest.disposable)
                    .unwrap_or_default(),
                linked.then(|| {
                    format!(
                        "the workspace manifest {} is a symbolic link or a hard link of another file, so mxv deletes the paths it declares disposable only after a confirmation, as it does for a repository's mxv.toml", in_quotes(&workspace.manifest_file().display())
                    )
                }),
            ),
            Err(error) => (
                Vec::new(),
                Some(format!(
                    "the manifest {} of the checkout {} is invalid, so mxv uses only the built-in disposable set and the config file's globs there: {error}", in_quotes(&error.path.display()), in_quotes(&checkout.name)
                )),
            ),
        };
        (
            DisposableSet::built_in()
                .with(&declared, source)
                .with(&self.disposable, DisposableSource::Config),
            warning,
        )
    }

    /// Returns the disposable set of `checkout` of `workspace`, a
    /// workspace with several checkouts: the built-in [`DISPOSABLE`]
    /// directories, the globs of the checkout's own `mxv.toml`
    /// ([`DisposableSource::Manifest`]), the globs of the workspace
    /// manifest that apply in the checkout, as [`PathGlob::within`]
    /// decides, and the person's globs. The workspace manifest's globs
    /// count as the person's own ([`DisposableSource::Workspace`]) only
    /// while [`Workspace::manifest_trusted`] holds. A manifest that cannot
    /// be read adds no globs, and the returned warning says so. The
    /// workspace manifest is read with every checkout's `mxv.toml`, so a
    /// checkout's manifest that cannot be read removes the workspace
    /// manifest's globs from every checkout of the workspace.
    fn merged_disposable_set(
        &self,
        workspace: &Workspace,
        checkout: &Checkout,
    ) -> (DisposableSet, Option<String>) {
        let mut set = DisposableSet::built_in();
        let mut warnings = Vec::new();
        match crate::manifest::Manifest::read_as(&checkout.path, &workspace.names) {
            Ok(manifest) => {
                if let Some(manifest) = manifest {
                    set = set.with(&manifest.disposable, DisposableSource::Manifest);
                }
            }
            Err(error) => warnings.push(format!(
                "the manifest {} of the checkout {} is invalid, so mxv uses only the built-in disposable set and the config file's globs there: {error}",
                in_quotes(&error.path.display()),
                in_quotes(&checkout.name)
            )),
        }
        match workspace.workspace_manifest() {
            Ok(Some(manifest)) => {
                let globs: Vec<PathGlob> = manifest
                    .disposable
                    .iter()
                    .filter_map(|glob| glob.within(&checkout.name))
                    .collect();
                let source = if workspace.manifest_trusted() {
                    DisposableSource::Workspace
                } else {
                    warnings.push(format!(
                        "the workspace manifest {} is a symbolic link or a hard link of another file, so mxv deletes the paths it declares disposable only after a confirmation, as it does for a repository's mxv.toml",
                        in_quotes(&workspace.manifest_file().display())
                    ));
                    DisposableSource::Manifest
                };
                set = set.with(&globs, source);
            }
            Ok(None) => {}
            Err(error) if error.path == workspace.manifest_file() => warnings.push(format!(
                "the workspace manifest {} is invalid, so mxv adds none of its globs in the checkout {}: {error}",
                in_quotes(&error.path.display()),
                in_quotes(&checkout.name)
            )),
            // The checkout's own file was reported above.
            Err(error) if error.path == checkout.path.join(&*workspace.names.file) => {}
            Err(error) => warnings.push(format!(
                "the manifest {} of another checkout is invalid, so mxv adds none of the workspace manifest's globs in the checkout {}: {error}",
                in_quotes(&error.path.display()),
                in_quotes(&checkout.name)
            )),
        }
        let warning = (!warnings.is_empty()).then(|| warnings.join("; "));
        (
            set.with(&self.disposable, DisposableSource::Config),
            warning,
        )
    }
}
