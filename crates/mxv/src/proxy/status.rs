//! The rows and the summary that `mxv proxy status`, `start` and `stop`
//! print: each route with the state of its unit, and the state of Caddy.

use std::collections::BTreeMap;
use std::fmt;

use crumbkit::{Call, Children, Listing, Recovery, Row};
use multiverse::{ProcessStatus, Proxy, ProxyStatus, Route, Store, WorkspaceName, in_quotes};
use schemars::JsonSchema;
use serde::Serialize;

use super::fail;
use crate::caller::TRUST_ALLOWS;
use crate::calls;
use crate::environment::Environment;
use crate::next::{self, Next};
use crate::rows::ProcessRow;

/// One route, as `mxv proxy status` prints it.
#[derive(Debug, Serialize, JsonSchema)]
pub(crate) struct RouteRow {
    /// The route's name in the workspace's `routes`.
    route: String,
    /// The workspace that declares the route.
    workspace: String,
    /// The URL that serves the route, or `(not served)` when another
    /// workspace's name makes the same host label.
    url: String,
    /// The process or container that listens on the route's port, or null
    /// when no unit does.
    unit: Option<String>,
    /// The state of the unit: `running`, `stopped`, and so on, or why the
    /// route has no unit.
    state: String,
    /// The lines under the route: why it is not served, its extra host
    /// names and whether each one resolves to this machine.
    notes: Vec<String>,
}

impl RouteRow {
    /// Returns the notes that follow the row.
    fn child_lines(&self) -> Vec<String> {
        self.notes.clone()
    }
}

impl Row for RouteRow {
    const COLUMNS: &'static [&'static str] = &["route", "workspace", "url", "unit", "state"];
    const CHILDREN: Option<Children<Self>> = Some(Children::field("notes").lines(Self::child_lines).help(
        "one indented line under a route for each extra host name it serves, which says when the name does not resolve to this machine, and for a route or name that the proxy does not serve, which says which workspace keeps it.",
    ));
    // A person copies the workspace into the next command.
    const UNCUT_COLUMNS: &'static [&'static str] = &["workspace"];
}

/// What `mxv proxy status` says above its rows.
#[derive(Debug, Serialize, JsonSchema)]
pub(crate) struct ProxySummary {
    /// Whether Caddy answers on the admin socket.
    pub(super) running: bool,
    /// Caddy's version, or null when mxv could not tell.
    pub(super) version: Option<String>,
    /// Caddy's process id, or null.
    pub(super) pid: Option<u32>,
    /// The address that serves HTTP.
    pub(super) http: String,
    /// The address that serves HTTPS.
    pub(super) https: String,
    /// `none` when Caddy has not made a certificate authority, `trusted`
    /// or `untrusted` when this machine does or does not trust it, and
    /// `unknown` when mxv cannot tell on this system.
    pub(super) authority: AuthorityState,
    /// The number of routes that the proxy serves once it runs.
    pub(super) routes: usize,
    /// One sentence for each record or manifest that mxv could not read.
    pub(super) problems: Vec<String>,
}

/// Whether this machine trusts the proxy's certificate authority.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub(crate) enum AuthorityState {
    /// Caddy has not made one.
    None,
    /// This machine trusts it.
    Trusted,
    /// This machine does not trust it.
    Untrusted,
    /// mxv cannot tell on this system.
    Unknown,
}

impl fmt::Display for ProxySummary {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.running {
            let mut about = Vec::new();
            if let Some(version) = &self.version {
                about.push(format!("caddy {}", in_quotes(version)));
            }
            if let Some(pid) = self.pid {
                about.push(format!("pid {pid}"));
            }
            let about = if about.is_empty() {
                String::new()
            } else {
                format!(" ({})", about.join(", "))
            };
            write!(
                formatter,
                "proxy: running{about}, http {}, https {}",
                self.http, self.https
            )?;
        } else if self.routes == 0 {
            write!(
                formatter,
                "proxy: not running; no workspace declares a route, and {} starts it when one does",
                calls::ticked(&Call::new(&["up"]))
            )?;
        } else {
            write!(
                formatter,
                "proxy: not running, although {} {} exist{}",
                self.routes,
                if self.routes == 1 { "route" } else { "routes" },
                if self.routes == 1 { "s" } else { "" },
            )?;
        }
        match self.authority {
            AuthorityState::None => {}
            AuthorityState::Trusted => {
                formatter.write_str("\ncertificate authority: created, trusted by this machine")?;
            }
            // `mxv proxy trust` asks a proxy that runs, and `mxv proxy
            // install` starts one first.
            AuthorityState::Untrusted => write!(
                formatter,
                "\ncertificate authority: created, not trusted by this machine; let a person at a terminal run {}, because {TRUST_ALLOWS}",
                calls::ticked(&Call::new(if self.running {
                    &["proxy", "trust"]
                } else {
                    &["proxy", "install"]
                }))
            )?,
            AuthorityState::Unknown => formatter.write_str(
                "\ncertificate authority: created; mxv cannot tell whether this machine trusts it",
            )?,
        }
        for problem in &self.problems {
            write!(formatter, "\nwarning: {problem}")?;
        }
        Ok(())
    }
}

/// Returns the listing of the proxy's state and routes.
pub(super) fn listing(
    environment: &Environment,
    proxy: &Proxy,
    store: &Store,
) -> Result<Listing<RouteRow, ProxySummary>, crumbkit::Error> {
    let status = proxy.status(store).map_err(fail)?;
    let mut states = States::new(environment, store);
    let https = status.url_address();
    let mut names: Vec<String> = status
        .routes
        .served
        .iter()
        .flat_map(|route| route.extra.iter().cloned())
        .collect();
    names.sort();
    names.dedup();
    let unresolved: std::collections::BTreeMap<String, multiverse::Resolution> =
        multiverse::missing_hosts(&names, &*environment.resolver())
            .into_iter()
            .collect();
    let mut rows: Vec<RouteRow> = status
        .routes
        .served
        .iter()
        .map(|route| {
            let notes = route
                .extra
                .iter()
                .zip(route.extra_urls(https))
                .map(|(name, url)| match unresolved.get(name) {
                    Some(multiverse::Resolution::TimedOut) => {
                        format!("{url}  (the lookup of {name} timed out)")
                    }
                    Some(_) => format!(
                        "{url}  (not in /etc/hosts; add {})",
                        multiverse::hosts_line(name)
                    ),
                    None => url,
                })
                .collect();
            states.row(route, route.url(https), notes)
        })
        .collect();
    rows.extend(status.routes.shadowed.iter().map(|shadowed| {
        let note = format!(
            "{} and {} both map to the host label {}; {} serves it",
            shadowed.route.workspace, shadowed.by, shadowed.label, shadowed.by
        );
        states.row(&shadowed.route, "(not served)".to_owned(), vec![note])
    }));
    for hidden in &status.routes.shadowed_hosts {
        let note = format!(
            "{} is not served for {}; {} lists it too and serves it",
            hidden.host, hidden.workspace, hidden.by
        );
        if let Some(row) = rows
            .iter_mut()
            .find(|row| row.workspace == hidden.workspace.to_string() && row.route == hidden.route)
        {
            row.notes.push(note);
        }
    }
    let summary = summary(&status);
    let steps = start_step(&summary).into_iter().collect();
    let listing = Listing::from_all(rows, None).summary(summary);
    Ok(next::with(listing, steps))
}

/// Returns the step that starts the proxy, when it does not run although
/// `summary` counts a route.
pub(super) fn start_step(summary: &ProxySummary) -> Option<Next> {
    (!summary.running && summary.routes > 0).then(|| {
        Next::new(
            "Start the proxy, which serves the routes",
            Recovery::Run(Call::new(&["proxy", "start"])),
        )
    })
}

/// Returns the summary of `status`.
fn summary(status: &ProxyStatus) -> ProxySummary {
    ProxySummary {
        running: status.running,
        version: status.version.clone(),
        pid: status.pid,
        http: status.http.to_string(),
        https: status.https.to_string(),
        authority: status
            .authority
            .as_ref()
            .map_or(AuthorityState::None, |authority| match authority.trusted {
                Some(true) => AuthorityState::Trusted,
                Some(false) => AuthorityState::Untrusted,
                None => AuthorityState::Unknown,
            }),
        routes: status.routes.served.len(),
        problems: status
            .routes
            .problems
            .iter()
            .map(ToString::to_string)
            .collect(),
    }
}

/// The states of the units of the workspaces that routes name, read once
/// for each workspace.
pub(super) struct States<'a> {
    /// The environment, whose run files hold the states.
    environment: &'a Environment,
    /// The store of the workspace records.
    store: &'a Store,
    /// The states by workspace, each unit with its state.
    read: BTreeMap<WorkspaceName, BTreeMap<String, &'static str>>,
}

impl<'a> States<'a> {
    /// Returns an empty cache.
    pub(super) const fn new(environment: &'a Environment, store: &'a Store) -> Self {
        Self {
            environment,
            store,
            read: BTreeMap::new(),
        }
    }

    /// Returns the row of `route`, whose URL is `url`.
    fn row(&mut self, route: &Route, url: String, notes: Vec<String>) -> RouteRow {
        let state = match &route.unit {
            None => format!("no unit listens on {}", route.name),
            Some(unit) => self
                .of(&route.workspace)
                .get(unit)
                .map_or("unknown", |state| state)
                .to_owned(),
        };
        RouteRow {
            route: route.name.clone(),
            workspace: route.workspace.to_string(),
            url,
            unit: route.unit.clone(),
            state,
            notes,
        }
    }

    /// Returns the state of each unit of `workspace`.
    pub(super) fn of(&mut self, workspace: &WorkspaceName) -> &BTreeMap<String, &'static str> {
        if !self.read.contains_key(workspace) {
            let states = self.states(workspace).unwrap_or_default();
            self.read.insert(workspace.clone(), states);
        }
        self.read.entry(workspace.clone()).or_default()
    }

    /// Reads the state of each unit of `workspace`, or `None` when its
    /// record or run files cannot be read.
    fn states(&self, workspace: &WorkspaceName) -> Option<BTreeMap<String, &'static str>> {
        let record = self.store.read(workspace).ok().flatten()?;
        let manifest = record.manifest().ok().flatten();
        let statuses: Vec<ProcessStatus> = self
            .environment
            .runs()
            .ok()?
            .status(&record, manifest.as_ref())
            .ok()?;
        Some(
            statuses
                .iter()
                .map(|status| (status.name.clone(), ProcessRow::from(status).state_text()))
                .collect(),
        )
    }
}
