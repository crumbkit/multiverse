//! The JSON that mxv gives Caddy: one HTTP server with a route and an error
//! page for each host, a TLS policy that signs with Caddy's own authority,
//! and the admin socket.
//!
//! While the forwarder serves, Caddy serves the routes on `http.sock` and
//! `https.sock` alone, and its TCP addresses answer each route's host with
//! a redirect to the same URL without the port.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

use serde_json::{Map, Value, json};

use super::Settings;
use super::routes::Route;
use crate::forward::{HTTP_SOCKET, HTTPS_SOCKET};

/// The path at which Caddy answers the forwarder's probe with its token.
pub(super) const TOKEN_PATH: &str = "/.well-known/mxv-forward";

/// Where Caddy serves the routes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Listen<'a> {
    /// On the TCP addresses of the settings.
    Ports,
    /// On the sockets that the forwarder passes ports 80 and 443 to, with
    /// the token that answers the forwarder's probe below `domain`.
    Sockets {
        /// The token, or `None` before Caddy has one.
        token: Option<&'a str>,
        /// The domain that the routes lie below.
        domain: &'a str,
    },
}

/// Returns the configuration that serves `routes`. It is the same value
/// for the same routes and settings, so a sync compares it with the running
/// configuration.
pub(super) fn render(settings: &Settings, routes: &[Route], listen: Listen<'_>) -> Value {
    let mut hosts: Vec<&str> = routes.iter().flat_map(names).collect();
    let mut apps = Map::new();
    apps.insert(
        "pki".to_owned(),
        json!({ "certificate_authorities": { "local": { "install_trust": false } } }),
    );
    if let Listen::Sockets { token, domain } = listen {
        hosts.push(domain);
        apps.insert("http".to_owned(), sockets(settings, routes, token, domain));
        apps.insert(
            "tls".to_owned(),
            json!({
                "certificates": { "automate": hosts },
                "automation": {
                    "policies": [{ "subjects": hosts, "issuers": [{ "module": "internal" }] }],
                },
            }),
        );
    } else if !routes.is_empty() {
        let ported: Vec<String> = [settings.http, settings.https]
            .into_iter()
            .flat_map(both_loopbacks)
            .map(|address| address.to_string())
            .collect();
        apps.insert(
            "http".to_owned(),
            json!({
                "http_port": settings.http.port(),
                "https_port": settings.https.port(),
                "servers": {
                    "mxv": {
                        "listen": ported,
                        "routes": routes.iter().map(forward).collect::<Vec<_>>(),
                        "errors": {
                            "routes": routes.iter().map(error_page).collect::<Vec<_>>(),
                        },
                        "automatic_https": { "disable_redirects": true },
                    },
                },
            }),
        );
        apps.insert(
            "tls".to_owned(),
            json!({
                "automation": {
                    "policies": [{ "subjects": hosts, "issuers": [{ "module": "internal" }] }],
                },
            }),
        );
    }
    json!({
        "admin": {
            "listen": format!("unix/{}|0600", settings.socket().display()),
            "config": { "persist": false },
        },
        "storage": {
            "module": "file_system",
            "root": settings.caddy_data().display().to_string(),
        },
        "logging": logging(),
        "apps": apps,
    })
}

/// Returns the HTTP app of socket mode: the routes on `http.sock` and
/// `https.sock`, and the TCP addresses, on both loopback addresses, held by
/// a server that redirects each route's host to its URL without a port.
fn sockets(settings: &Settings, routes: &[Route], token: Option<&str>, domain: &str) -> Value {
    let mut served: Vec<Value> = token
        .map(|token| probe(token, domain))
        .into_iter()
        .collect();
    served.extend(routes.iter().map(forward));
    let errors: Vec<Value> = routes.iter().map(error_page).collect();
    let mut redirects: Vec<Value> = routes.iter().map(redirect).collect();
    redirects.push(json!({
        "handle": [{ "handler": "static_response", "status_code": "404" }],
        "terminal": true,
    }));
    let listen: Vec<String> = [settings.http(), settings.https()]
        .into_iter()
        .flat_map(both_loopbacks)
        .map(|address| address.to_string())
        .collect();
    json!({
        "http_port": settings.http().port(),
        "https_port": settings.https().port(),
        "servers": {
            "mxv-http": {
                "listen": [socket(settings, HTTP_SOCKET)],
                "routes": served,
                "errors": { "routes": errors },
                "automatic_https": { "disable": true },
            },
            "mxv-https": {
                "listen": [socket(settings, HTTPS_SOCKET)],
                "routes": served,
                "errors": { "routes": errors },
                "tls_connection_policies": [{}],
                "automatic_https": { "disable_redirects": true },
            },
            "mxv-ported": {
                "listen": listen,
                "routes": redirects,
                "automatic_https": { "disable_redirects": true },
            },
        },
    })
}

/// Returns the listen address of the socket `name`, one of the two that the
/// forwarder passes ports 80 and 443 to.
fn socket(settings: &Settings, name: &str) -> String {
    format!("unix/{}|0600", settings.dir().join(name).display())
}

/// Returns `address`, and the other loopback address at its port when it
/// is 127.0.0.1 or ::1, so no other account can listen on either.
pub(super) fn both_loopbacks(address: SocketAddr) -> Vec<SocketAddr> {
    let other = match address.ip() {
        IpAddr::V4(ip) if ip == Ipv4Addr::LOCALHOST => Some(IpAddr::V6(Ipv6Addr::LOCALHOST)),
        IpAddr::V6(ip) if ip == Ipv6Addr::LOCALHOST => Some(IpAddr::V4(Ipv4Addr::LOCALHOST)),
        IpAddr::V4(_) | IpAddr::V6(_) => None,
    };
    std::iter::once(address)
        .chain(other.map(|ip| SocketAddr::new(ip, address.port())))
        .collect()
}

/// Returns the route that answers the forwarder's probe with `token`.
fn probe(token: &str, domain: &str) -> Value {
    json!({
        "match": [{ "host": [domain], "path": [TOKEN_PATH] }],
        "handle": [{
            "handler": "static_response",
            "status_code": "200",
            "headers": { "Cache-Control": ["no-store"] },
            "body": token,
        }],
        "terminal": true,
    })
}

/// Returns the route that sends a request for a host of `route` at a
/// ported address to the same URL without the port. The answer sets no
/// cookie and is never cached.
fn redirect(route: &Route) -> Value {
    json!({
        "match": [{ "host": names(route).collect::<Vec<_>>() }],
        "handle": [{
            "handler": "static_response",
            "status_code": "307",
            "headers": {
                "Location": ["{http.request.scheme}://{http.request.host}{http.request.uri}"],
                "Cache-Control": ["no-store"],
            },
        }],
        "terminal": true,
    })
}

/// Returns the logging section: Caddy's own messages at `INFO` on standard
/// error, where phase keeps them in the proxy's log file.
fn logging() -> Value {
    json!({ "logs": { "default": { "level": "INFO", "writer": { "output": "stderr" } } } })
}

/// Returns the host names that `route` answers: its own, then its extra
/// names.
fn names(route: &Route) -> impl Iterator<Item = &str> {
    std::iter::once(route.host.as_str()).chain(route.extra.iter().map(String::as_str))
}

/// Returns the route that forwards the host of `route` to its port.
fn forward(route: &Route) -> Value {
    json!({
        "match": [{ "host": names(route).collect::<Vec<_>>() }],
        "handle": [{
            "handler": "reverse_proxy",
            "upstreams": [{ "dial": format!("localhost:{}", route.port) }],
        }],
        "terminal": true,
    })
}

/// Returns whether the configuration `loaded` forwards an HTTPS request for
/// the host of `route` to the route's port, when Caddy serves the routes at
/// `listen`. Caddy takes the first route that names the host.
pub(super) fn forwards(
    settings: &Settings,
    loaded: &Value,
    listen: Listen<'_>,
    route: &Route,
) -> bool {
    let listener = match listen {
        Listen::Ports => settings.https().to_string(),
        Listen::Sockets { .. } => socket(settings, HTTPS_SOCKET),
    };
    let handle = forward(route).get("handle").cloned();
    loaded
        .pointer("/apps/http/servers")
        .and_then(Value::as_object)
        .into_iter()
        .flat_map(Map::values)
        .filter(|server| holds(server.get("listen"), &listener))
        .flat_map(|server| items(server.get("routes")))
        .find(|served| {
            items(served.get("match")).any(|matched| holds(matched.get("host"), &route.host))
        })
        .is_some_and(|served| served.get("handle").cloned() == handle)
}

/// Returns the items of `list`, or none when it is no list.
fn items(list: Option<&Value>) -> impl Iterator<Item = &Value> {
    list.and_then(Value::as_array).into_iter().flatten()
}

/// Returns whether `list` holds the text `item`.
fn holds(list: Option<&Value>, item: &str) -> bool {
    items(list).any(|found| found == item)
}

/// Returns the error route that answers a host whose upstream does not
/// answer, which is the usual state of a stopped workspace.
fn error_page(route: &Route) -> Value {
    json!({
        "match": [{ "host": names(route).collect::<Vec<_>>() }],
        "handle": [{
            "handler": "static_response",
            "status_code": "502",
            "headers": { "Content-Type": ["text/plain; charset=utf-8"] },
            "body": format!(
                "{} is a route of the stopped workspace {}.\nRun `mxv up -w {}` to start it.\n",
                route.host, route.workspace, route.workspace
            ),
        }],
        "terminal": true,
    })
}
