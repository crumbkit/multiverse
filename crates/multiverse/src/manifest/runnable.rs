//! Checks that phase can run a manifest, by building the plan of `mxv up`
//! from it with placeholder ports.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use phase::AppName;
use toml::Spanned;

use super::raw::RawManifest;
use super::{Errors, Joined, Manifest, ManifestError, ManifestProblem};
use crate::name::WorkspaceName;

/// Checks that phase can run `manifest`, whose TOML is `raw`: each unit's
/// name is an app name, and the plan that `mxv up` builds from it keeps
/// phase's rules. It builds that plan with a placeholder host port for
/// each port, so the check needs no workspace.
///
/// A manifest that joins others, as `joined` names, may depend on their
/// units and use their ports. The check leaves out those dependencies,
/// whose apps the other manifests' plans hold, and gives their ports a
/// placeholder too. A merged manifest's plan checks the whole app.
pub(super) fn check_runnable(
    errors: &Errors<'_>,
    raw: &RawManifest,
    manifest: &Manifest,
    joined: &Joined,
) -> Result<(), ManifestError> {
    let other = |name: &AppName| joined.units.iter().any(|unit| unit == name.as_str());
    let mut checked = manifest.clone();
    for process in checked.processes.values_mut() {
        process.depends_on.retain(|name| !other(name));
        if let Some(permissions) = &mut process.permissions {
            permissions.connect.retain(|name| !other(name));
        }
        process
            .needs
            .retain(|service| manifest.services.contains_key(service));
    }
    for container in checked.containers.values_mut() {
        container.depends_on.retain(|name| !other(name));
    }
    let manifest = &checked;
    let span = |name: &str| {
        raw.processes
            .keys()
            .chain(raw.containers.keys())
            .find(|key| key.get_ref() == name)
            .map(Spanned::span)
    };
    let declared: BTreeSet<&String> = raw
        .processes
        .keys()
        .chain(raw.containers.keys())
        .map(Spanned::get_ref)
        .collect();
    for name in declared {
        if crate::phase_plan::app_name(name).is_err() {
            return Err(errors.at(
                span(name).as_ref(),
                ManifestProblem::UnitName { name: name.clone() },
            ));
        }
    }
    let ports: BTreeMap<String, u16> = manifest
        .ledger_ports()
        .iter()
        .chain(&joined.ports)
        .zip(1_u16..)
        .map(|(port, number)| (port.clone(), number))
        .collect();
    let id = phase::WorkspaceId::try_from("manifest-check".to_owned()).map_err(|error| {
        errors.at(
            None,
            ManifestProblem::Unrunnable {
                message: error.to_string(),
            },
        )
    })?;
    let workspace = WorkspaceName::try_from("manifest-check".to_owned()).map_err(|error| {
        errors.at(
            None,
            ManifestProblem::Unrunnable {
                message: error.to_string(),
            },
        )
    })?;
    let inputs = crate::phase_plan::Inputs {
        manifest,
        workspace: &workspace,
        id: &id,
        checkout: Path::new("/"),
        roots: Vec::new(),
        ports: &ports,
        workspace_dir: None,
        grace: crate::runs::STOP_GRACE,
        caller: &crate::phase_plan::CallerEnvironment::default(),
        own_command: Some(crate::phase_plan::checking_own_command()),
        urls: crate::phase_plan::ProxyUrls::default(),
        read_starmaps: false,
        origins: Vec::new(),
        native: Default::default(),
    };
    match crate::phase_plan::build(&inputs) {
        Ok(_) => Ok(()),
        Err(unrunnable) => Err(errors.at(
            unrunnable.unit.as_deref().and_then(span).as_ref(),
            ManifestProblem::Unrunnable {
                message: unrunnable.message,
            },
        )),
    }
}
