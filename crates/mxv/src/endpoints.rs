//! The long columns `checkout` and `endpoints` of `mxv status`, which say
//! which checkout declares each unit and how to reach it, so an agent in a
//! workspace finds its services without reading other checkouts' files.
//!
//! An endpoint is a named port of a unit with its host address, its URL
//! when the unit listens on it, and the proxy's URL when the port is a
//! route. Each comes from the workspace's record, its merged manifest and
//! the routes that the proxy derives from them, so `status` starts nothing
//! and reads no secret. A database service's URL holds its password, so
//! its endpoint prints the address alone.

use std::collections::BTreeMap;
use std::net::SocketAddr;

use crumbkit::{Children, Row};
use multiverse::{
    Declared, Manifest, ProcessStatus, ServiceFamily, ServiceKind, Unit, Workspace,
    checkout_prefix, derive_routes, prefixed,
};
use schemars::JsonSchema;
use serde::Serialize;

use crate::environment::Environment;
use crate::rows::ProcessRow;

/// The path of the outbox of Floci's and Rustack's ses, below the `mxv-aws` endpoint.
const SES_OUTBOX: &str = "/_aws/ses";

/// One unit of a workspace, as `mxv status` prints it.
#[derive(Debug, Serialize, JsonSchema)]
pub(crate) struct StatusRow {
    /// The columns that `up`, `down` and `restart` also print.
    #[serde(flatten)]
    row: ProcessRow,
    /// The folder of the checkout whose mxv.toml declares the unit, or null for a unit of the workspace manifest or of mxv's own services
    checkout: Option<String>,
    /// Each named port of the unit with its host address, such as `127.0.0.1:54012`, its URL when the unit listens on it, and the proxy's URL when it is a route. An smtp service adds its `inbox` page and an ses service its `outbox`. Each is null until the first `mxv up`.
    endpoints: Vec<Endpoint>,
}

/// One named port of a unit.
#[derive(Debug, PartialEq, Eq, Serialize, JsonSchema)]
pub(crate) struct Endpoint {
    /// The port's name in the merged manifest, or `inbox` or `outbox` for
    /// a service's page.
    name: String,
    /// The host address, such as `127.0.0.1:54012`, or null until the
    /// first `mxv up` gave the workspace its ports.
    address: Option<String>,
    /// The URL that the unit serves on the port, or null when it does not
    /// listen on it or the URL would hold a password.
    url: Option<String>,
    /// The proxy's URL of the port, when it is a route, or null.
    route: Option<String>,
}

impl StatusRow {
    /// Reports whether the unit exited with a code other than 0.
    fn is_problem(&self) -> bool {
        self.row.is_problem()
    }

    /// Returns the unit's note lines.
    fn child_lines(&self) -> Vec<String> {
        self.row.child_lines()
    }
}

impl Row for StatusRow {
    const COLUMNS: &'static [&'static str] = ProcessRow::COLUMNS;
    const LONG_COLUMNS: &'static [&'static str] = &["log", "checkout", "endpoints"];
    const PROBLEM: Option<crumbkit::Problem<Self>> =
        Some(crumbkit::Problem::by("state", Self::is_problem));
    const CHILDREN: Option<Children<Self>> = Some(
        Children::field("notes")
            .lines(Self::child_lines)
            .help(
                "one indented line under a unit for each note of `up` or `restart`, which starts with `warning:` or `info:`.",
            ),
    );
    // A person copies the name into `mxv logs`.
    const UNCUT_COLUMNS: &'static [&'static str] = &["name"];
}

/// Returns the row of each unit of `statuses`, which belong to `workspace`.
/// A workspace whose merged manifest cannot be read gives each unit no
/// endpoint.
pub(crate) fn rows(
    environment: &Environment,
    workspace: &Workspace,
    statuses: &[ProcessStatus],
) -> Vec<StatusRow> {
    let manifest = workspace.manifest().ok().flatten();
    let manifest = manifest.as_ref();
    let folders = folders(workspace);
    let https = environment
        .proxy()
        .ok()
        .map(|proxy| proxy.settings().https());
    let routes = manifest
        .zip(https)
        .map(|(manifest, https)| routes(workspace, manifest, https))
        .unwrap_or_default();
    statuses
        .iter()
        .map(|status| StatusRow {
            row: ProcessRow::from(status),
            checkout: folders.get(&status.name).cloned(),
            endpoints: manifest.map_or_else(Vec::new, |manifest| {
                endpoints(workspace, manifest, &routes, &status.name)
            }),
        })
        .collect()
}

/// Returns the folder of the checkout that declares each unit of
/// `workspace`, by the unit's merged name. A checkout whose `mxv.toml`
/// cannot be read declares none.
fn folders(workspace: &Workspace) -> BTreeMap<String, String> {
    let several = workspace.checkouts.len() > 1;
    let mut folders = BTreeMap::new();
    for checkout in &workspace.checkouts {
        let Ok(Some(manifest)) = Manifest::read(&checkout.path) else {
            continue;
        };
        for unit in manifest.processes.keys().chain(manifest.containers.keys()) {
            let merged = if several {
                prefixed(&checkout_prefix(&checkout.name), unit.as_str())
            } else {
                unit.to_string()
            };
            folders.insert(merged, checkout.name.clone());
        }
    }
    folders
}

/// Returns the proxy's URL of each route of `workspace`'s `manifest`, by
/// the route's name, with the port of `https` unless it is 443.
fn routes(
    workspace: &Workspace,
    manifest: &Manifest,
    https: SocketAddr,
) -> BTreeMap<String, String> {
    if manifest.routes.is_empty() {
        return BTreeMap::new();
    }
    let listeners = manifest
        .routes
        .iter()
        .filter_map(|route| Some((route.clone(), manifest.listener_of(route)?)))
        .collect();
    let declared = Declared::new(
        workspace.name.clone(),
        manifest.routes.clone(),
        workspace.ports.clone(),
        listeners,
        BTreeMap::new(),
    );
    derive_routes(vec![declared])
        .served
        .into_iter()
        .map(|route| (route.name.clone(), route.url(https)))
        .collect()
}

/// Returns the endpoints of the unit `unit` of `manifest`: each named port
/// of a process or container, or each port of mxv's own service app.
fn endpoints(
    workspace: &Workspace,
    manifest: &Manifest,
    routes: &BTreeMap<String, String>,
    unit: &str,
) -> Vec<Endpoint> {
    let address = |port: &str| workspace.ports.get(port).copied();
    let named: Vec<String> = match manifest.unit(unit) {
        Some(Unit::Process(process)) => process.ports.values().cloned().collect(),
        Some(Unit::Container(container)) => container
            .ports
            .iter()
            .map(|published| published.port.clone())
            .collect(),
        _ => return service_endpoints(manifest, unit, &address),
    };
    let mut names: Vec<String> = manifest
        .ports
        .iter()
        .filter(|port| named.contains(port))
        .cloned()
        .collect();
    names.extend(
        named
            .into_iter()
            .filter(|port| !manifest.ports.contains(port)),
    );
    names.dedup();
    names
        .into_iter()
        .map(|name| {
            let number = address(&name);
            let listens = manifest.listener_of(&name).as_deref() == Some(unit);
            Endpoint {
                address: number.map(|number| format!("127.0.0.1:{number}")),
                url: number
                    .filter(|_| listens)
                    .map(|number| format!("http://127.0.0.1:{number}")),
                route: routes.get(&name).cloned(),
                name,
            }
        })
        .collect()
}

/// Returns the endpoints of mxv's own service app `unit`: the port of each
/// service of `manifest` that the app serves, the inbox page of an smtp
/// service and the outbox of an ses service. `address` gives a port's host
/// port.
fn service_endpoints(
    manifest: &Manifest,
    unit: &str,
    address: &dyn Fn(&str) -> Option<u16>,
) -> Vec<Endpoint> {
    let mut found: Vec<Endpoint> = Vec::new();
    let mut push = |name: &str, port: &str, url: &dyn Fn(u16) -> Option<String>| {
        if found.iter().any(|endpoint| endpoint.name == name) {
            return;
        }
        let number = address(port);
        found.push(Endpoint {
            name: name.to_owned(),
            address: number.map(|number| format!("127.0.0.1:{number}")),
            url: number.and_then(url),
            route: None,
        });
    };
    for service in manifest.services.values() {
        let kind = service.kind;
        if kind.backend().app() != unit {
            continue;
        }
        push(kind.port(), kind.port(), &|number| {
            service_url(kind, number)
        });
        if kind == ServiceKind::Smtp
            && let Some(http) = kind.http_port()
        {
            push("inbox", http, &|number| {
                Some(format!("http://127.0.0.1:{number}"))
            });
        }
        if kind == ServiceKind::Ses {
            push("outbox", kind.port(), &|number| {
                Some(format!("http://127.0.0.1:{number}{SES_OUTBOX}"))
            });
        }
    }
    found
}

/// Returns the URL that a process reaches a service of `kind` at on the
/// host port `number`, or `None` for a database, whose URL holds its
/// password.
fn service_url(kind: ServiceKind, number: u16) -> Option<String> {
    match (kind.family(), kind) {
        (ServiceFamily::Aws, _) => Some(format!("http://127.0.0.1:{number}")),
        (_, ServiceKind::Smtp) => Some(format!("smtp://127.0.0.1:{number}")),
        _ => None,
    }
}
