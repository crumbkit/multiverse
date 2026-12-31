//! What a sync is asked, and what it served, renamed or left out.

use std::collections::BTreeMap;
use std::net::SocketAddr;

use super::Proxy;
use super::routes::{ProxyProblem, Route, Shadowed, ShadowedHost, declared, derive_under};
use crate::name::WorkspaceName;
use crate::store::Store;

/// What a sync does when Caddy does not run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SyncMode {
    /// Start Caddy when any workspace has a route. `up`, `restart`,
    /// `restore` and `mxv proxy start` use it.
    Start,
    /// Leave Caddy stopped. `down`, `archive`, `remove` and `ports reset`
    /// use it, because they only take routes away or change them.
    IfRunning,
}

/// What [`Proxy::ensure_running`](super::Proxy::ensure_running) did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Ensured {
    /// Whether the call started Caddy, which is false when Caddy ran.
    pub started: bool,
    /// How many routes Caddy serves after the call. A Caddy that ran holds
    /// exactly these.
    pub routes: usize,
}

impl Proxy {
    /// Returns the URL of each route of `workspace` that the running proxy
    /// serves, by the route's name. It returns none when Caddy does not
    /// answer or the records of `store` cannot be read, and it leaves out a
    /// route whose host label another workspace keeps. It starts nothing and
    /// takes no lock.
    #[must_use]
    pub fn served_urls(
        &self,
        store: &Store,
        workspace: &WorkspaceName,
    ) -> BTreeMap<String, String> {
        if !self.answering() {
            return BTreeMap::new();
        }
        let Ok((found, _)) = declared(store, &self.host) else {
            return BTreeMap::new();
        };
        let https = self.url_address();
        derive_under(found, self.host.proxy_domain())
            .served
            .into_iter()
            .filter(|route| &route.workspace == workspace)
            .map(|route| (route.name.clone(), route.url(https)))
            .collect()
    }
}

/// What a sync left served.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Synced {
    /// Every route the running proxy serves, or none when it does not run.
    pub served: Vec<Route>,
    /// The HTTPS address, which the URLs of the routes carry.
    pub https: Option<SocketAddr>,
    /// The routes that are not served, because another workspace keeps the
    /// host label.
    pub shadowed: Vec<Shadowed>,
    /// The extra host names that are not served, because another workspace
    /// lists them first.
    pub shadowed_hosts: Vec<ShadowedHost>,
    /// Each record or manifest that is left out of the routes, and each
    /// workspace name that makes no host label.
    pub problems: Vec<ProxyProblem>,
    /// Whether the forwarder serves and its installed relay did not report
    /// the relay code of this mxv.
    pub forwarder_stale: bool,
}

impl Synced {
    /// Returns the problems of [`Synced::problems`] about `workspace`: its
    /// manifest that is left out, or its name that makes no host label. A
    /// record that cannot be read names no workspace, so `mxv proxy status`
    /// lists it and this does not.
    #[must_use]
    pub fn problems_of(&self, workspace: &WorkspaceName) -> Vec<&ProxyProblem> {
        self.problems
            .iter()
            .filter(|problem| problem.workspace() == Some(workspace))
            .collect()
    }

    /// Returns the other workspaces whose route `workspace` now serves in
    /// their place, in name order. A unit of one of them that started before
    /// `workspace` took the host label holds the old URL in its variables
    /// until it restarts. An extra host name gives no variables, so a lost
    /// name alone does not count.
    #[must_use]
    pub fn displaced_by(&self, workspace: &WorkspaceName) -> Vec<WorkspaceName> {
        let mut found: Vec<WorkspaceName> = self
            .shadowed
            .iter()
            .filter(|shadowed| &shadowed.by == workspace)
            .map(|shadowed| shadowed.route.workspace.clone())
            .filter(|other| other != workspace)
            .collect();
        found.sort();
        found.dedup();
        found
    }
}

impl Synced {
    /// Returns the URLs of the routes of `workspace`, in host order.
    #[must_use]
    pub fn urls_of(&self, workspace: &WorkspaceName) -> Vec<String> {
        let Some(https) = self.https else {
            return Vec::new();
        };
        self.served
            .iter()
            .filter(|route| &route.workspace == workspace)
            .map(|route| format!("{} at {}", route.name, route.url(https)))
            .collect()
    }
}

impl Synced {
    /// Returns each extra host name of the routes of `workspace` as the
    /// route's name and the name's URL, in host order.
    #[must_use]
    pub fn extra_urls_of(&self, workspace: &WorkspaceName) -> Vec<String> {
        let Some(https) = self.https else {
            return Vec::new();
        };
        self.served
            .iter()
            .filter(|route| &route.workspace == workspace)
            .flat_map(|route| {
                route
                    .extra_urls(https)
                    .into_iter()
                    .map(|url| format!("{} at {url}", route.name))
            })
            .collect()
    }

    /// Returns the extra host names that the routes of `workspace` serve.
    #[must_use]
    pub fn extra_hosts_of(&self, workspace: &WorkspaceName) -> Vec<String> {
        self.served
            .iter()
            .filter(|route| &route.workspace == workspace)
            .flat_map(|route| route.extra.iter().cloned())
            .collect()
    }
}
