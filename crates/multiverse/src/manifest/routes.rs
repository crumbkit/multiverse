//! Checks the ports, the routes and the extra host names of a manifest.

use std::collections::{BTreeMap, BTreeSet};

use toml::Spanned;

use super::{Errors, Joined, ManifestError};
use crate::name::{is_unit_name, quoted};

/// Checks the declared ports and returns their names in order.
pub(super) fn check_ports(
    errors: &Errors<'_>,
    raw: &[Spanned<String>],
) -> Result<Vec<String>, ManifestError> {
    let mut ports = Vec::new();
    for port in raw {
        if !is_unit_name(port.get_ref()) {
            return Err(errors.invalid(
                &port.span(),
                format!(
                    "{} is not a port name, which holds 1 to 64 letters, digits, '-' and '_'",
                    quoted(port.get_ref())
                ),
            ));
        }
        if ports.contains(port.get_ref()) {
            return Err(errors.invalid(
                &port.span(),
                format!("the port {} is declared twice", quoted(port.get_ref())),
            ));
        }
        ports.push(port.get_ref().clone());
    }
    Ok(ports)
}

/// Checks the `routes` against the declared `ports` and the ports of
/// `joined`, and returns their names in order.
pub(super) fn check_routes(
    errors: &Errors<'_>,
    raw: &[Spanned<String>],
    ports: &[String],
    joined: &Joined,
) -> Result<Vec<String>, ManifestError> {
    let mut routes: Vec<String> = Vec::new();
    for route in raw {
        let name = route.get_ref();
        if !ports.contains(name) && !joined.ports.contains(name) {
            return Err(errors.invalid(
                &route.span(),
                format!(
                    "the route {name_q} is not a name in `ports`",
                    name_q = quoted(name)
                ),
            ));
        }
        if routes.contains(name) {
            return Err(errors.invalid(
                &route.span(),
                format!(
                    "the route {name_q} is declared twice",
                    name_q = quoted(name)
                ),
            ));
        }
        routes.push(name.clone());
    }
    if let Err(message) = check_labels(&routes) {
        let span = raw.first().map_or(0..0, Spanned::span);
        return Err(errors.invalid(&span, message));
    }
    Ok(routes)
}

/// The unit whose `hosts` [`check_hosts`] checks.
pub(super) struct Hosted<'a> {
    /// `process` or `container`, for the messages.
    pub(super) kind: &'a str,
    /// The unit's name.
    pub(super) unit: &'a str,
    /// The ports that the unit listens on or publishes.
    pub(super) ports: Vec<&'a str>,
    /// The manifest's `routes`.
    pub(super) routes: &'a [String],
}

/// The most bytes of a host name.
const MOST_HOST_BYTES: usize = 253;

/// Checks the extra host names `raw` of `unit`: the unit must listen on or
/// publish exactly one port that `routes` names, each name must be a
/// lower-case DNS name that is neither an IP address nor `localhost` nor
/// below `mxv.localhost`, and no name may repeat one that `seen` holds. It
/// returns the names and adds them to `seen`.
pub(super) fn check_hosts(
    errors: &Errors<'_>,
    unit: &Hosted<'_>,
    raw: &[Spanned<String>],
    seen: &mut BTreeSet<String>,
) -> Result<Vec<String>, ManifestError> {
    let Some(first) = raw.first() else {
        return Ok(Vec::new());
    };
    let Hosted {
        kind,
        unit: name,
        ports,
        routes,
    } = unit;
    let routed: Vec<&&str> = ports
        .iter()
        .filter(|port| routes.iter().any(|route| route == **port))
        .collect();
    if routed.is_empty() {
        return Err(errors.invalid(
            &first.span(),
            format!(
                "the {kind} {name_q} lists `hosts` but listens on no port that `routes` names, so no route can serve them",
            name_q = quoted(name)
            ),
        ));
    }
    if routed.len() > 1 {
        return Err(errors.invalid(
            &first.span(),
            format!(
                "the {kind} {name_q} lists `hosts` but publishes more than one port that `routes` names, so mxv cannot tell which route serves them",
            name_q = quoted(name)
            ),
        ));
    }
    let mut hosts = Vec::new();
    for host in raw {
        let text = host.get_ref();
        if let Some(reason) = host_problem(text, &errors.names.domain) {
            return Err(errors.invalid(
                &host.span(),
                format!(
                    "the host {text_q} of the {kind} {name_q} {reason}",
                    text_q = quoted(text),
                    name_q = quoted(name)
                ),
            ));
        }
        if !seen.insert(text.clone()) {
            return Err(errors.invalid(
                &host.span(),
                format!(
                    "the host {text_q} is listed twice in this manifest",
                    text_q = quoted(text)
                ),
            ));
        }
        hosts.push(text.clone());
    }
    Ok(hosts)
}

/// Returns why `host` cannot be an extra host name, or `None` when it can.
fn host_problem(host: &str, own_domain: &str) -> Option<String> {
    if host.parse::<std::net::IpAddr>().is_ok() {
        return Some("is an IP address, and `hosts` takes DNS names".to_owned());
    }
    if host == "localhost" || host == own_domain || host.ends_with(&format!(".{own_domain}")) {
        return Some(format!(
            "is `localhost` or below {own_domain_q}, which mxv serves itself",
            own_domain_q = quoted(own_domain)
        ));
    }
    let label = |label: &str| {
        !label.is_empty()
            && label.len() <= MOST_LABEL_BYTES
            && label
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
    };
    if host.len() > MOST_HOST_BYTES || !host.split('.').all(label) {
        return Some(format!(
            "is not a lower-case DNS name, which holds labels of 1 to {MOST_LABEL_BYTES} letters, digits and '-' separated by '.' and at most {MOST_HOST_BYTES} bytes in all"
        ));
    }
    None
}

/// The most bytes of one DNS label, which a route's port name and its
/// workspace name each become in the route's host name.
pub(crate) const MOST_LABEL_BYTES: usize = 63;

/// Returns `name` as one label of a host name: lower case, with every `_`
/// and `.` written as `-`.
pub(crate) fn host_label(name: &str) -> String {
    name.chars()
        .map(|character| match character {
            '_' | '.' => '-',
            other => other.to_ascii_lowercase(),
        })
        .collect()
}

/// Checks that the host labels of the route names `routes` are no longer
/// than [`MOST_LABEL_BYTES`] and that no two are equal, and returns the
/// message of the first route that breaks a rule.
pub(crate) fn check_labels(routes: &[String]) -> Result<(), String> {
    let mut seen: BTreeMap<String, &str> = BTreeMap::new();
    for route in routes {
        let label = host_label(route);
        if label.len() > MOST_LABEL_BYTES {
            return Err(format!(
                "the route {route_q} makes a host label of {} bytes, and a label holds at most {MOST_LABEL_BYTES}",
                label.len(),
                route_q = quoted(route)
            ));
        }
        if let Some(other) = seen.insert(label.clone(), route) {
            return Err(format!(
                "the routes {other_q} and {route_q} both make the host label {label_q}",
                other_q = quoted(other),
                route_q = quoted(route),
                label_q = quoted(&label)
            ));
        }
    }
    Ok(())
}
