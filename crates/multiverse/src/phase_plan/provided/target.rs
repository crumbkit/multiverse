//! Finds the unit and port that a bind means.

use std::collections::BTreeSet;

use starmap::ProvidedRef;

use super::need::{DeployedTarget, need_named, need_target};
use super::place::Place;
use super::refusal::Unknown;
use super::texts::port_list;
use super::{LISTEN, NEED, QUALIFIERS};
use crate::manifest::{Manifest, Process, ReadyCheck, Unit};
use crate::phase_plan::BindTarget;
use crate::printable::{each_in_quotes, in_quotes};

/// What a bind names: a unit and port of the workspace, or a provider
/// that the workspace manifest marks as deployed.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Found {
    /// A unit and port of the workspace.
    Local(Target),
    /// A deployed provider.
    Deployed(DeployedTarget),
}

/// The unit and port that a bind names.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Target {
    /// The unit, by its name in the merged manifest.
    pub(super) unit: String,
    /// The port, by its name in the merged manifest.
    pub(super) port: String,
    /// The unit as the bind writes it.
    pub(super) app: String,
    /// The port by its name in the unit's own manifest.
    pub(super) shown: String,
}

/// Returns the unit and port of `manifest` that `reference` names.
///
/// # Errors
///
/// Returns [`Unknown`] when the bind has a qualifier other than `process`,
/// `app`, `port` and `need`, names both `process` and `app` or neither,
/// names a unit the manifest does not have, names a port the unit does not
/// have, or names no port and the unit listens on none, and the errors of
/// [`need_target`] for a bind that names a need.
pub(super) fn target(
    manifest: &Manifest,
    place: &Place,
    reference: &ProvidedRef,
) -> Result<Target, Unknown> {
    let process = reference.qualifier("process");
    let app = reference.qualifier("app");
    let named = process.or(app).unwrap_or_default().to_owned();
    let port = reference.qualifier("port");
    let asked = port.unwrap_or(LISTEN).to_owned();
    let unknown = |reason: String| Unknown {
        target: BindTarget::Unit {
            app: named.clone(),
            port: asked.clone(),
            checkout: named
                .split_once('/')
                .map(|(checkout, _)| checkout.to_owned()),
        },
        reason,
    };
    if let Some((key, _)) = reference
        .qualifiers()
        .find(|(key, _)| !QUALIFIERS.contains(key))
    {
        return Err(unknown(format!(
            "the bind has the qualifier {key}, and a multiverse bind takes only `process` or `app`, and `port`, or `need` alone",
            key = in_quotes(&key)
        )));
    }
    if let Some(need) = reference.qualifier(NEED) {
        if let Some(key) = ["process", "app", "port"]
            .into_iter()
            .find(|key| reference.qualifier(key).is_some())
        {
            return Err(Unknown {
                target: need_named(need, &place.needs_file, None, None),
                reason: format!(
                    "the bind names both the need {need} and {key}, and a need names the unit and port itself, so `need` takes no `process`, `app` or `port` beside it",
                    key = in_quotes(&key),
                    need = in_quotes(&need)
                ),
            });
        }
        return need_target(manifest, place, need);
    }
    if let (Some(process), Some(app)) = (process, app) {
        return Err(unknown(format!(
            "the bind names both `process = {process}` and `app = {app}`, and names its unit with only one of them",
            app = in_quotes(&app),
            process = in_quotes(&process)
        )));
    }
    if named.is_empty() {
        return Err(unknown(
            "the bind names no unit, and names one with `process` or `app`".to_owned(),
        ));
    }
    // `<checkout>/<unit>` names a unit of another checkout. A bare name is
    // a unit of the process's own checkout, or else of the workspace's own
    // manifest, whose names are not prefixed.
    let candidates: Vec<(Option<&str>, String)> = match named.split_once('/') {
        Some((checkout, bare)) => {
            if !place.checkouts.iter().any(|known| known == checkout) {
                let likely = place
                    .likely_repository(checkout)
                    .map_or_else(String::new, |likely| format!("; {likely}"));
                return Err(unknown(format!(
                    "the workspace has no checkout {checkout}; its checkouts are {}{likely}",
                    each_in_quotes(&place.checkouts, ", "),
                    checkout = in_quotes(&checkout)
                )));
            }
            vec![(Some(checkout), place.merged(Some(checkout), bare))]
        }
        None => {
            let mut candidates = vec![(
                place.own.as_deref(),
                place.merged(place.own.as_deref(), &named),
            )];
            if !place.is_prefixed(&named) {
                candidates.push((None, named.clone()));
            }
            candidates
        }
    };
    let Some((checkout, merged, unit)) = candidates
        .into_iter()
        .find_map(|(checkout, merged)| manifest.unit(&merged).map(|unit| (checkout, merged, unit)))
    else {
        return Err(unknown(format!(
            "the workspace's manifest has no unit {named}",
            named = in_quotes(&named)
        )));
    };
    let ports = unit_ports(unit);
    let own_ports: BTreeSet<&str> = ports
        .iter()
        .map(|port| place.own_name(checkout, port))
        .collect();
    let port = match port {
        Some(port) if ports.contains(place.merged(checkout, port).as_str()) => {
            place.merged(checkout, port)
        }
        Some(port) => {
            return Err(unknown(format!(
                "{named} has no port {port}; its ports are {}",
                port_list(&own_ports),
                named = in_quotes(&named),
                port = in_quotes(&port)
            )));
        }
        None => match unit {
            Unit::Process(Process {
                listen: Some(listen),
                ..
            }) => listen.clone(),
            Unit::Process(_) | Unit::Container(_) => {
                return Err(unknown(format!(
                    "{named} listens on no port, so the bind names one of its ports with `port`; its ports are {}",
                    port_list(&own_ports),
                    named = in_quotes(&named)
                )));
            }
        },
    };
    Ok(Target {
        shown: place.own_name(checkout, &port).to_owned(),
        unit: merged,
        port,
        app: named.clone(),
    })
}

/// Returns the ports that `unit` uses: a process's `ports`, its `listen`,
/// the ports its `env` names and its readiness port, and a container's
/// published ports.
pub(crate) fn unit_ports(unit: Unit<'_>) -> BTreeSet<&str> {
    match unit {
        Unit::Process(process) => {
            let mut ports: BTreeSet<&str> = process.ports.values().map(String::as_str).collect();
            ports.extend(process.env.values().flat_map(|value| value.ports()));
            ports.extend(process.listen.as_deref());
            if let Some(ReadyCheck::Port(port)) = process.ready.as_ref().map(|ready| &ready.check) {
                ports.insert(port);
            }
            ports
        }
        Unit::Container(container) => container
            .ports
            .iter()
            .map(|published| published.port.as_str())
            .collect(),
    }
}
