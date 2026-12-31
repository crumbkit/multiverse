//! The ignored directories that `mxv new` and `mxv add` clone from the
//! person's repository into each new checkout.

use std::fmt;

use multiverse::{
    Checkout, Cloned, DEFAULT_CLONE_ON_NEW, Git, Manifest, Mode, PathGlob, Workspace, Workspaces,
    in_quotes,
};

use super::new::Copied;
use crate::environment::Environment;
use crate::failures::MxvFailure;
use crate::source;

/// Returns the globs of the ignored directories that `new` or `add` clones
/// from the repository of `checkout`: the config file's `clone_on_new`, or
/// else [`DEFAULT_CLONE_ON_NEW`], and the manifest's. In a workspace with
/// one checkout, the manifest is the one that the workspace reads, which
/// is `copied` when `new` copies a workspace manifest, or else the
/// repository's own. In a workspace with several checkouts, it is the
/// repository's own and the globs of the workspace manifest, `copied` or
/// the one the workspace holds, that apply in the checkout. A manifest that
/// does not parse adds nothing, and its error becomes the warning that the
/// result returns.
fn clone_globs(
    environment: &Environment,
    workspace: &Workspace,
    checkout: &Checkout,
    copied: Option<&Copied>,
) -> Result<(Vec<PathGlob>, Option<String>), MxvFailure> {
    let mut globs = match environment.config()?.clone_on_new {
        Some(globs) => globs,
        None => DEFAULT_CLONE_ON_NEW
            .iter()
            .filter_map(|text| PathGlob::parse_clone(text).ok())
            .collect(),
    };
    let failed = |error: multiverse::ManifestError| {
        Some(format!(
            "mxv cloned only the directories that the config file names, because the manifest does not parse: {error}"
        ))
    };
    let shared = match copied {
        Some(copied) => copied.parse().map(Some),
        None => workspace.workspace_manifest(),
    };
    if !workspace.has_several_checkouts() {
        let read = match shared {
            Ok(Some(manifest)) => Ok(Some(manifest)),
            Ok(None) => Manifest::read(&checkout.source),
            Err(error) => Err(error),
        };
        return Ok(match read {
            Ok(manifest) => {
                globs.extend(
                    manifest
                        .map(|manifest| manifest.clone_on_new)
                        .unwrap_or_default(),
                );
                (globs, None)
            }
            Err(error) => (globs, failed(error)),
        });
    }
    let mut warning = None;
    match Manifest::read(&checkout.source) {
        Ok(manifest) => {
            globs.extend(
                manifest
                    .map(|manifest| manifest.clone_on_new)
                    .unwrap_or_default(),
            );
        }
        Err(error) => warning = failed(error),
    }
    match shared {
        Ok(manifest) => globs.extend(
            manifest
                .map(|manifest| manifest.clone_on_new)
                .unwrap_or_default()
                .iter()
                .filter_map(|glob| glob.within(&checkout.name)),
        ),
        Err(error) => warning = failed(error),
    }
    Ok((globs, warning))
}

/// Fails unless the folder of the repository of `checkout` is the one that the command
/// checked, because mxv clones the ignored directories from what is there now.
fn in_place(workspaces: &Workspaces<Git>, checkout: &Checkout) -> Result<(), crumbkit::Error> {
    match workspaces.inner(&checkout.source) {
        Some(inner) => source::in_place(&checkout.source, inner.is_in_place()),
        None => Ok(()),
    }
}

/// Clones the ignored directories of the repositories of `checkouts`, which
/// belong to `workspace`, that the config file and the manifests name,
/// into each checkout, or names them on a dry run. The workspace exists by
/// then, so a failure of the cloning becomes the warning of the result. A
/// checkout made from an origin has no repository to clone from, so it
/// receives nothing, and the result notes that once when the manifest names
/// `clone_on_new` globs.
pub(super) fn clone_into(
    environment: &Environment,
    workspaces: &Workspaces<Git>,
    workspace: &Workspace,
    checkouts: &[&Checkout],
    mode: Mode,
    copied: Option<&Copied>,
) -> Result<Cloned, MxvFailure> {
    let mut each = Vec::new();
    let mut warning = None;
    for checkout in checkouts {
        if checkout.working_source().is_none() {
            let shared = match copied {
                Some(copied) => copied.parse().ok(),
                None => workspace.workspace_manifest().ok().flatten(),
            };
            if warning.is_none() && shared.is_some_and(|manifest| !manifest.clone_on_new.is_empty())
            {
                warning = Some(format!(
                    "mxv cloned no ignored directory into {}, because it was cloned from an origin and no repository on this machine holds its ignored directories",
                    in_quotes(&checkout.name)
                ));
            }
            continue;
        }
        let (globs, failed) = clone_globs(environment, workspace, checkout, copied)?;
        warning = warning.or(failed);
        if !globs.is_empty() {
            each.push((*checkout, globs));
        }
    }
    let placed = each
        .iter()
        .try_for_each(|(checkout, _)| in_place(workspaces, checkout));
    let failed = |error: &dyn fmt::Display| {
        let mut failed = Cloned::default();
        failed.warning = Some(format!("mxv cloned no ignored directory: {error}"));
        failed
    };
    let mut cloned = match placed {
        Ok(()) => workspaces
            .clone_ignored_each(&each, mode)
            .unwrap_or_else(|error| failed(&error)),
        Err(error) => failed(&error),
    };
    if cloned.warning.is_none() {
        cloned.warning = warning;
    }
    Ok(cloned)
}
