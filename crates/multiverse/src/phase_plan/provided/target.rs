//! Finds the unit, port, need, or deployed provider that a bind means.

use std::collections::BTreeSet;
use std::path::Path;

use starmap::{Name, ProvidedRef};

use super::place::Place;
use super::refusal::Unknown;
use super::{LISTEN, NEED, PORT_KIND, QUALIFIERS, port_list};
use crate::manifest::deployed::table_name;
use crate::manifest::{Manifest, Process, ReadyCheck};
use crate::name::quoted;
use crate::needs::Provider as NeedProvider;
use crate::phase_plan::{BindTarget, MissingRepo, NeedTarget};
use crate::printable::{each_in_quotes, in_quotes};

/// The deployed provider that a bind names, and the URL it gives the
/// bind's variable.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct DeployedTarget {
    /// The folder of the `[deployed.<folder>]` table.
    pub(super) folder: String,
    /// The origin of the table's `repo`, as mxv's output names it.
    pub(super) repo: Option<String>,
    /// The URL that the variable receives.
    pub(super) url: String,
}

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
        None => match &unit.listen {
            Some(listen) => listen.clone(),
            None => {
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

/// Returns the ports that `process` uses: its `ports`, its `listen`,
/// the ports its `env` names and its readiness port.
pub(crate) fn unit_ports(process: &Process) -> BTreeSet<&str> {
    let mut ports: BTreeSet<&str> = process.ports.values().map(String::as_str).collect();
    ports.extend(process.env.values().flat_map(|value| value.ports()));
    ports.extend(process.listen.as_deref());
    if let Some(ReadyCheck::Port(port)) = process.ready.as_ref().map(|ready| &ready.check) {
        ports.insert(port);
    }
    ports
}

/// Returns the deployed provider that the bind `reference` of `variable`
/// reaches, or `None` when it reaches none.
pub(super) fn deployed_target(
    place: &Place,
    variable: &Name,
    reference: &ProvidedRef,
) -> Option<Result<DeployedTarget, Unknown>> {
    let process = reference.qualifier("process");
    let app = reference.qualifier("app");
    let need = reference.qualifier(NEED);
    let port = reference.qualifier("port");
    if reference
        .qualifiers()
        .any(|(key, _)| !QUALIFIERS.contains(&key))
    {
        return None;
    }
    let (deployed, unknown) = match (process, app, need) {
        (Some(named), None, None) | (None, Some(named), None) => {
            let (checkout, _) = named.split_once('/')?;
            let deployed = place.deployed_folder(checkout)?;
            (
                deployed,
                Unknown {
                    target: BindTarget::Unit {
                        app: named.to_owned(),
                        port: port.unwrap_or(LISTEN).to_owned(),
                        checkout: Some(checkout.to_owned()),
                    },
                    reason: String::new(),
                },
            )
        }
        (None, None, Some(need)) if port.is_none() => {
            let NeedProvider::Repo(origin) = &place.need(need)?.provider else {
                return None;
            };
            let deployed = place.deployed_of(origin)?;
            (
                deployed,
                Unknown {
                    target: need_named(need, &place.needs_file, None, Some(&deployed.folder)),
                    reason: String::new(),
                },
            )
        }
        _ => return None,
    };
    let table = format!(
        "{} of {}",
        table_name(&deployed.folder),
        in_quotes(&deployed.file.display())
    );
    if reference.kind().as_str() == PORT_KIND {
        return Some(Err(Unknown {
            reason: format!(
                "{table} marks {} as deployed, and a deployed provider has no local port, so a `{PORT_KIND}` bind cannot name it",
                quoted(&deployed.folder)
            ),
            ..unknown
        }));
    }
    let Some(url) = deployed.url_for(&place.consumers, variable) else {
        let consumer_q = in_quotes(place.consumers.first().map_or("", String::as_str));
        return Some(Err(Unknown {
            reason: format!(
                "{table} gives no URL for {} of {consumer_q}; give the table a `url`, or the consumer an entry such as {} = {{ url = \"https://...\" }} under consumers.{consumer_q}",
                variable.as_str(),
                variable.as_str()
            ),
            ..unknown
        }));
    };
    Some(Ok(DeployedTarget {
        folder: deployed.folder.clone(),
        repo: deployed.repo.as_ref().map(ToString::to_string),
        url: url.as_str().to_owned(),
    }))
}

/// Returns the target of a bind that names the need `name` of the manifest
/// file `file`.
fn need_named(
    name: &str,
    file: &Path,
    missing_repo: Option<MissingRepo>,
    deployed: Option<&str>,
) -> BindTarget {
    BindTarget::Need(Box::new(NeedTarget {
        name: name.to_owned(),
        file: file.to_path_buf(),
        missing_repo,
        deployed: deployed.map(str::to_owned),
    }))
}

/// Returns the unit and port that the need `name` of the process's
/// manifest file names.
fn need_target(manifest: &Manifest, place: &Place, name: &str) -> Result<Target, Unknown> {
    let file = crate::printable::path_in_quotes(&place.needs_file);
    let unknown = |reason: String| Unknown {
        target: need_named(name, &place.needs_file, None, None),
        reason,
    };
    let Some(need) = place.need(name) else {
        return Err(unknown(format!(
            "{file} declares no need {}, and a [needs.*] table that mxv refused, such as one that holds as or optional, declares none",
            in_quotes(name)
        )));
    };
    let origin = match &need.provider {
        NeedProvider::Repo(origin) => origin,
        NeedProvider::Contract(contract) => {
            return Err(unknown(format!(
                "the need `{name}` of {file} names the contract `{contract}`, and mxv has no catalogue that finds a contract's repository, so the need names its repository with repo"
            )));
        }
    };
    let Some(checkout) = place.checkout_of(origin) else {
        let missing = MissingRepo {
            origin: origin.clone(),
            in_workspace_manifest: place.needs_of_workspace,
        };
        return Err(Unknown {
            target: need_named(name, &place.needs_file, Some(missing), None),
            ..unknown(format!(
                "the workspace has no checkout of {}, which the need `{name}` of {file} names",
                in_quotes(&origin.without_another_user())
            ))
        });
    };
    let from = need.from.as_str();
    let wanted = place.merged(Some(checkout), from);
    let units: Vec<(&str, &Process)> = manifest
        .processes
        .iter()
        .map(|(name, process)| (name.as_str(), process))
        .filter(|(unit, _)| {
            place.merged(Some(checkout), place.own_name(Some(checkout), unit)) == *unit
        })
        .collect();
    let listens_on = |process: &Process, port: &str| process.listen.as_deref() == Some(port);
    let found = units
        .iter()
        .find(|(_, process)| listens_on(process, &wanted))
        .or_else(|| {
            units
                .iter()
                .find(|(_, process)| unit_ports(process).contains(wanted.as_str()))
        })
        .map(|(unit, _)| ((*unit).to_owned(), wanted.clone()));
    let found = match found {
        Some(found) => found,
        None => match units.iter().find(|(unit, _)| *unit == wanted) {
            Some((
                unit,
                Process {
                    listen: Some(listen),
                    ..
                },
            )) => ((*unit).to_owned(), listen.clone()),
            Some(_) => {
                return Err(unknown(format!(
                    "the need `{name}` of {file} names `{from}` of the checkout {}, which listens on no port",
                    in_quotes(checkout)
                )));
            }
            None => {
                let ports: BTreeSet<&str> = units
                    .iter()
                    .flat_map(|(_, process)| unit_ports(process))
                    .map(|port| place.own_name(Some(checkout), port))
                    .collect();
                return Err(unknown(format!(
                    "the need `{name}` of {file} names `{from}`, and the checkout {} has no port or unit `{from}`; its ports are {}",
                    in_quotes(checkout),
                    port_list(&ports)
                )));
            }
        },
    };
    let (unit, port) = found;
    Ok(Target {
        app: format!("{checkout}/{}", place.own_name(Some(checkout), &unit)),
        shown: place.own_name(Some(checkout), &port).to_owned(),
        unit,
        port,
    })
}
