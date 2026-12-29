//! Reads the manifest that a process verb needs, refuses a workspace that
//! is not finished, and says what the manifest warns of.

use std::path::Path;

use multiverse::{Manifest, ManifestError, Workspace, WorkspaceState, in_quotes};

use super::Context;
use crate::failures::MxvFailure;
use crate::run_failures::RunFailure;

/// Returns the checkout that holds the workspace's manifest. A workspace
/// holds one checkout for now.
fn checkout(workspace: &Workspace) -> &Path {
    workspace
        .checkouts
        .first()
        .map_or(workspace.path.as_path(), |checkout| checkout.path.as_path())
}

/// Returns the one manifest that the workspace reads, the workspace
/// manifest or else the checkout's `mxv.toml`, or `None` when it has
/// neither.
fn manifest(workspace: &Workspace) -> Result<Option<Manifest>, RunFailure> {
    workspace
        .manifest()
        .map_err(RunFailure::manifest_of(workspace))
}

/// Returns the workspace's manifest, or `None` when it has none or it does
/// not parse, for `down` and `status`, which then work from the run records
/// so a broken manifest never keeps processes running.
pub(crate) fn lenient_manifest(workspace: &Workspace) -> Option<Manifest> {
    workspace.manifest().ok().flatten()
}

/// Returns the workspace's manifest as [`lenient_manifest`] does, and the
/// manifest's error when it cannot be read or does not parse.
pub(super) fn manifest_or_error(
    workspace: &Workspace,
) -> (Option<Manifest>, Option<ManifestError>) {
    match workspace.manifest() {
        Ok(manifest) => (manifest, None),
        Err(error) => (None, Some(error)),
    }
}

/// Returns the sentence for each process of `manifest` that compiles
/// inside its `argv`, which would hold a place on the machine for the
/// server's whole life if mxv gave it one, so mxv gives it none.
fn cargo_run_warnings(manifest: &Manifest) -> impl Iterator<Item = String> + '_ {
    manifest
        .processes
        .iter()
        .filter(|(_, process)| process.argv.words().get(..2) == Some(&["cargo".to_owned(), "run".to_owned()]))
        .map(|(name, _)| {
            format!(
                "the process `{name}` compiles inside its argv with `cargo run`, which deadband does not limit, so run the built program in argv and put `cargo build` in a `build` step"
            )
        })
}

/// Returns the warnings that `up` and `restart` print for `manifest`, the
/// manifest of `workspace`: each table that mxv ignores although its name
/// is close to one of its own, each mistake that mxv accepts, each process whose `argv` is `cargo run`,
/// and a manifest that declares nothing to start. A manifest of services
/// alone starts their backends.
pub(super) fn start_warnings(workspace: &Workspace, manifest: &Manifest) -> Vec<String> {
    let mut warnings = manifest.warnings.clone();
    warnings.extend(cargo_run_warnings(manifest));
    if manifest.processes.is_empty()
        && manifest.containers.is_empty()
        && manifest.services.is_empty()
    {
        let path = workspace
            .manifest_inputs()
            .chosen()
            .map_or_else(|| workspace.manifest_file(), Path::to_path_buf);
        warnings.push(format!(
            "the manifest {} declares no units and no services, so mxv started nothing",
            in_quotes(&path.display())
        ));
    }
    warnings
}

/// Returns the failure of a workspace that `mxv new` did not finish.
pub(super) fn refuse_creating(workspace: &Workspace) -> Result<(), MxvFailure> {
    if workspace.state() == WorkspaceState::Creating {
        return Err(MxvFailure::Creating {
            name: workspace.name.to_string(),
        });
    }
    Ok(())
}

/// Returns the failure of a workspace that `mxv new` did not finish, or
/// whose record names a checkout that an `add` stopped before it finished,
/// for the commands that act on the manifest. Its manifest may count the
/// unfinished checkout, which never ran, so they refuse until the `add`
/// resumes. `mirrors` is the directory of the mirrors.
pub(crate) fn refuse_unfinished(
    workspace: &Workspace,
    mirrors: Option<&Path>,
) -> Result<(), MxvFailure> {
    refuse_creating(workspace)?;
    match crate::failures::add::unfinished(workspace, mirrors) {
        Some(failure) => Err(failure),
        None => Ok(()),
    }
}

/// Returns the manifest of the workspace of `context`, or the failure of a
/// workspace with an unfinished checkout or of a checkout without a manifest.
pub(crate) fn required_manifest(context: &Context) -> Result<Manifest, crumbkit::Error> {
    let workspace = &context.workspace;
    refuse_unfinished(workspace, context.runs.mirrors())?;
    Ok(
        manifest(workspace)?.ok_or_else(|| RunFailure::ManifestMissing {
            checkout: checkout(workspace).to_path_buf(),
            workspace: workspace.manifest_file(),
        })?,
    )
}
