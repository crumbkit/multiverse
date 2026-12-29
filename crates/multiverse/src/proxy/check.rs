//! `mxv proxy check`: what a person must do before the proxy works.
//!
//! A check only reads. It never starts Caddy, loads a configuration, takes
//! the proxy's lock or trusts the authority.

use std::io;

use super::hosts::{self, Resolution, Resolver};
use super::{Proxy, ProxyError, Store, caddy_config, declared, process};
use crate::ports;
use crate::printable::{in_quotes, path_in_quotes};

#[cfg(test)]
mod tests;

/// How one check came out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CheckState {
    /// The check passed.
    Ok,
    /// Something a person or `mxv proxy install` has yet to set up.
    Missing,
    /// Something is wrong that setting up does not fix.
    Failed,
    /// mxv cannot tell. A person looks, or `mxv proxy install` asks.
    Unknown,
}

/// One row of the check.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct CheckRow {
    /// What the row checks, such as `caddy`.
    pub name: &'static str,
    /// How the check came out.
    pub state: CheckState,
    /// One line about what was found.
    pub detail: String,
    /// Lines that follow the row, such as the line to add to `/etc/hosts`.
    pub notes: Vec<String>,
}

impl CheckRow {
    pub(super) fn new(name: &'static str, state: CheckState, detail: impl Into<String>) -> Self {
        Self {
            name,
            state,
            detail: detail.into(),
            notes: Vec::new(),
        }
    }
}

/// The rows of one check.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Check {
    /// One row for each check, and one for each extra host name that does
    /// not resolve to this machine.
    pub rows: Vec<CheckRow>,
}

impl Check {
    /// Returns the rows that did not pass.
    #[must_use]
    pub fn failing(&self) -> usize {
        self.rows
            .iter()
            .filter(|row| !matches!(row.state, CheckState::Ok | CheckState::Unknown))
            .count()
    }
}

impl Proxy {
    /// Reads the state of the proxy and of the machine around it, and
    /// returns a row for each thing that `mxv proxy install` or the person
    /// must set up. Extra host names are looked up with `resolver`.
    ///
    /// # Errors
    ///
    /// Returns the error of reading the store.
    pub fn check(&self, store: &Store, resolver: &dyn Resolver) -> Result<Check, ProxyError> {
        let (found, _) = declared(store, &self.host)?;
        let derived = super::derive_under(found, self.host.proxy_domain());
        let running = self.answering();
        let mode = self.mode();
        // Caddy listens on its TCP addresses while it serves a route, and
        // always while the forwarder serves.
        let listening = running && (mode.forwarded || !derived.served.is_empty());
        let mut rows = vec![self.caddy_row()];
        for (name, address, key) in [
            ("http", self.settings.http, "proxy_http"),
            ("https", self.settings.https, "proxy_https"),
        ] {
            rows.push(self.address_row(name, address, key, (running, listening)));
        }
        rows.push(self.authority_row());
        rows.push(self.runs_row(running, &derived.served));
        if cfg!(target_os = "macos") {
            rows.push(self.forward_row(running));
        }
        let mut names: Vec<String> = derived
            .served
            .iter()
            .flat_map(|route| route.extra.iter().cloned())
            .collect();
        names.sort();
        names.dedup();
        let missing = hosts::missing(&names, resolver);
        if names.is_empty() {
            rows.push(CheckRow::new(
                "hosts",
                CheckState::Ok,
                "no extra host names",
            ));
        } else if missing.is_empty() {
            rows.push(CheckRow::new(
                "hosts",
                CheckState::Ok,
                format!(
                    "{} extra host {} to this machine",
                    names.len(),
                    if names.len() == 1 {
                        "name resolves"
                    } else {
                        "names resolve"
                    }
                ),
            ));
        } else {
            for (name, found) in missing {
                let state = if found == Resolution::TimedOut {
                    CheckState::Unknown
                } else {
                    CheckState::Missing
                };
                let listing: Vec<String> = derived
                    .served
                    .iter()
                    .filter(|route| route.extra.contains(&name))
                    .map(|route| route.workspace.to_string())
                    .collect();
                let detail = format!(
                    "{}; the mxv.toml of the workspace {} lists that name, and a line for it in /etc/hosts sends it to this machine for every program",
                    found.detail(&name),
                    listing.join(" and ")
                );
                let mut row = CheckRow::new("hosts", state, detail);
                row.notes.extend(found.advice(&name));
                rows.push(row);
            }
        }
        Ok(Check { rows })
    }

    /// Returns the row for a running Caddy: ok when the configuration it
    /// holds is the one the workspace records give, and failed when it
    /// differs, because a route changed while Caddy ran and no sync loaded it.
    fn runs_row(&self, running: bool, served: &[super::Route]) -> CheckRow {
        if !running && let Some(pid) = self.pid() {
            return CheckRow::new(
                "caddy runs",
                CheckState::Failed,
                format!(
                    "pid {pid}, which does not answer mxv; `mxv proxy stop` stops it, and `mxv proxy start` then starts it again"
                ),
            );
        }
        if !running {
            return if served.is_empty() {
                CheckRow::new(
                    "caddy runs",
                    CheckState::Ok,
                    "not needed until a workspace declares a route",
                )
            } else {
                CheckRow::new(
                    "caddy runs",
                    CheckState::Missing,
                    "not running; a person runs `mxv proxy install`",
                )
            };
        }
        let pid = self
            .pid()
            .map_or_else(String::new, |pid| format!("pid {pid}, "));
        let routes = served.len();
        let noun = if routes == 1 { "route" } else { "routes" };
        let wanted = caddy_config::render(&self.settings, served, self.mode().listen());
        if self.current().as_ref() == Some(&wanted) {
            CheckRow::new(
                "caddy runs",
                CheckState::Ok,
                format!("{pid}{routes} {noun} loaded"),
            )
        } else {
            CheckRow::new(
                "caddy runs",
                CheckState::Failed,
                format!(
                    "{pid}the routes Caddy holds differ from the {routes} {noun} of the workspace records; `mxv proxy start` loads the current ones"
                ),
            )
        }
    }

    /// Returns the row for the Caddy program.
    fn caddy_row(&self) -> CheckRow {
        match self.program() {
            Ok((path, version)) => CheckRow::new(
                "caddy",
                CheckState::Ok,
                format!("{}, version {}", in_quotes(&path.display()), in_quotes(&version)),
            ),
            Err(ProxyError::CaddyTooOld { path, found, .. }) => CheckRow::new(
                "caddy",
                CheckState::Failed,
                format!(
                    "{} is version {found}; mxv needs 2.8 or later, which a person installs",
                    path_in_quotes(&path), found = in_quotes(&found)
                ),
            ),
            Err(ProxyError::CaddyMissing {
                named,
                reason,
                config,
            }) => CheckRow::new(
                "caddy",
                CheckState::Missing,
                match named {
                    Some(path) => format!(
                        "{} does not run: {reason}; a person sets `caddy` in {} to Caddy 2.8 or later",
                        path_in_quotes(&path),
                        path_in_quotes(&config)
                    ),
                    None => "no executable named caddy on PATH; a person installs Caddy 2.8 or later, for example with `brew install caddy`".to_owned(),
                },
            ),
            Err(error) => CheckRow::new("caddy", CheckState::Failed, error.to_string()),
        }
    }

    /// Returns the row for the address `address`, which `key` configures.
    /// `caddy` says whether Caddy runs and whether it listens on its TCP
    /// addresses, which a Caddy without routes does not do outside socket
    /// mode.
    fn address_row(
        &self,
        name: &'static str,
        address: std::net::SocketAddr,
        key: &str,
        caddy: (bool, bool),
    ) -> CheckRow {
        match caddy {
            (true, true) => {
                return CheckRow::new(
                    name,
                    CheckState::Ok,
                    format!("{address} is held by mxv's Caddy"),
                );
            }
            (true, false) => {
                return CheckRow::new(
                    name,
                    CheckState::Ok,
                    format!(
                        "{address} is free; mxv's Caddy serves no route, so nothing listens on it"
                    ),
                );
            }
            (false, _) => {}
        }
        match ports::can_bind(address) {
            Ok(()) => CheckRow::new(name, CheckState::Ok, format!("{address} is free")),
            Err(error) if error.kind() == io::ErrorKind::AddrInUse && self.pid().is_some() => {
                CheckRow::new(
                    name,
                    CheckState::Failed,
                    format!(
                        "{address} is in use, and mxv's own Caddy runs but does not answer mxv; `mxv proxy stop` stops it"
                    ),
                )
            }
            // On a Mac only root can listen on ports 80 and 443 at a
            // loopback address, so stopping the program that holds one
            // would leave mxv refused there too.
            Err(error)
                if error.kind() == io::ErrorKind::AddrInUse
                    && cfg!(target_os = "macos")
                    && matches!(address.port(), 80 | 443) =>
            {
                CheckRow::new(
                    name,
                    CheckState::Failed,
                    format!(
                        "{address} is held by another process, and on a Mac mxv cannot listen below port 1024; a person sets {key} in {} to a port above 1023, such as the default 8080 or 8443, and runs `mxv proxy forward install` for names without a port",
                        path_in_quotes(&self.settings.config)
                    ),
                )
            }
            Err(error) if error.kind() == io::ErrorKind::AddrInUse => CheckRow::new(
                name,
                CheckState::Failed,
                format!(
                    "{address} is held by another process; a person stops it, or sets {key} in {}",
                    path_in_quotes(&self.settings.config)
                ),
            ),
            Err(error) if error.kind() == io::ErrorKind::PermissionDenied => CheckRow::new(
                name,
                CheckState::Failed,
                format!(
                    "the system does not let this user listen on {address}; a person sets {key} in {} to a port above 1023",
                    path_in_quotes(&self.settings.config)
                ),
            ),
            Err(error) => CheckRow::new(name, CheckState::Failed, format!("{address}: {error}")),
        }
    }

    /// Returns the row for the local certificate authority.
    fn authority_row(&self) -> CheckRow {
        let certificate = self.settings.root_certificate();
        if !certificate.exists() {
            return CheckRow::new(
                "authority",
                CheckState::Missing,
                "not created yet; a person runs `mxv proxy install`",
            );
        }
        Self::trust_row(process::trusted(&certificate))
    }

    /// Returns the authority row for a certificate that exists and whose
    /// trust the system reports as `trusted`.
    fn trust_row(trusted: Option<bool>) -> CheckRow {
        match trusted {
            Some(true) => CheckRow::new("authority", CheckState::Ok, "trusted by this machine"),
            Some(false) => CheckRow::new(
                "authority",
                CheckState::Missing,
                "created, not trusted by this machine; a person runs `mxv proxy install`",
            ),
            None => CheckRow::new(
                "authority",
                CheckState::Unknown,
                "created; mxv cannot tell whether this machine trusts it, and `mxv proxy install` asks",
            ),
        }
    }
}
