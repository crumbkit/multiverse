//! Finds the target of a need, in a checkout of the workspace, and the
//! deployed provider that a need or a bind to a missing checkout reaches.

use std::collections::BTreeSet;
use std::path::Path;

use starmap::{Name, ProvidedRef};

use super::place::Place;
use super::refusal::Unknown;
use super::target::{Target, unit_ports};
use super::texts::port_list;
use super::{LISTEN, NEED, PORT_KIND, QUALIFIERS};
use crate::manifest::deployed::table_name;
use crate::manifest::{Manifest, Process, Unit};
use crate::name::quoted;
use crate::needs::Provider as NeedProvider;
use crate::phase_plan::{BindTarget, MissingRepo, NeedTarget};
use crate::printable::in_quotes;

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

/// Returns the deployed provider that the bind `reference` of `variable`
/// reaches, or `None` when it reaches none: a bind with `process` or
/// `app` alone that names `<folder>/<unit>` of a deployed folder the
/// workspace has no checkout of, or a need bind whose repository the
/// workspace has no checkout of and a deployed table matches.
///
/// # Errors
///
/// Returns [`Unknown`] for a `multiverse/port` bind to a deployed
/// provider, and for a bind to one that gives no URL for `variable`.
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
/// file `file`, with `missing_repo` when the workspace has no checkout of
/// the need's repository, and with `deployed` when a deployed table gives
/// its provider.
pub(super) fn need_named(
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
/// manifest file names: in the checkout of the need's repository, the port
/// that `from` names and the unit that listens on it or else uses it, or
/// else the unit that `from` names and its listen port.
///
/// # Errors
///
/// Returns [`Unknown`] when the file declares no need `name`, as when
/// [`crate::needs::parse`] refused its table, when the need names a
/// contract, when the workspace has no checkout of the need's repository,
/// with the repository's origin, and when the checkout has no port or unit
/// that `from` names, or the unit listens on no port.
pub(super) fn need_target(
    manifest: &Manifest,
    place: &Place,
    name: &str,
) -> Result<Target, Unknown> {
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
    let units: Vec<(&str, Unit<'_>)> = manifest
        .processes
        .keys()
        .chain(manifest.containers.keys())
        .map(phase::AppName::as_str)
        .filter(|unit| place.merged(Some(checkout), place.own_name(Some(checkout), unit)) == *unit)
        .filter_map(|unit| Some((unit, manifest.unit(unit)?)))
        .collect();
    let listens_on = |unit: &Unit<'_>, port: &str| matches!(unit, Unit::Process(Process { listen: Some(listen), .. }) if listen == port);
    let found = units
        .iter()
        .find(|(_, unit)| listens_on(unit, &wanted))
        .or_else(|| {
            units
                .iter()
                .find(|(_, unit)| unit_ports(*unit).contains(wanted.as_str()))
        })
        .map(|(unit, _)| ((*unit).to_owned(), wanted.clone()));
    let found = match found {
        Some(found) => found,
        None => match units.iter().find(|(unit, _)| *unit == wanted) {
            Some((
                unit,
                Unit::Process(Process {
                    listen: Some(listen),
                    ..
                }),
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
                    .flat_map(|(_, unit)| unit_ports(*unit))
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
