//! The facts of the `redis` kind: the name of its host app, the database
//! index of each service and the URL that a process receives.
//!
//! Every redis service of a workspace is one database index of one Redis
//! or Valkey, which the host app [`REDIS_APP`] runs from the host's PATH on
//! 127.0.0.1 alone, with no persistence. The services take the indexes 0,
//! 1, 2 and so on in the order of their names, so a service's index moves
//! only when a redis service whose name sorts before it is added or
//! removed, and that change restarts the app, which empties every index.

use std::collections::BTreeMap;

use crate::service::{HOST, Service, ServiceKind};

/// The host app that runs the workspace's Redis or Valkey.
pub const REDIS_APP: &str = "mxv-redis";

/// The line that Redis and Valkey write to their log once they accept
/// connections, which the readiness check of [`REDIS_APP`] waits for.
pub(crate) const READY_LINE: &str = "Ready to accept connections";

/// The variable that names the server's version in the plan of
/// [`REDIS_APP`], so a new version of the host's Redis restarts it.
pub(crate) const VERSION_VARIABLE: &str = "MXV_REDIS_VERSION";

/// The variable that names the redis services in index order in the plan
/// of [`REDIS_APP`], so a change of the services restarts it before any
/// index moves under data that another service wrote.
pub(crate) const SERVICES_VARIABLE: &str = "MXV_REDIS_SERVICES";

/// Returns the names of the redis services of `services`, in the order of
/// their database indexes.
pub(crate) fn names(services: &BTreeMap<String, Service>) -> Vec<&str> {
    services
        .iter()
        .filter(|(_, service)| service.kind == ServiceKind::Redis)
        .map(|(name, _)| name.as_str())
        .collect()
}

/// Returns the database index of the redis service `name` among
/// `services`, or `None` when `services` holds no redis service of that
/// name.
pub(crate) fn index(services: &BTreeMap<String, Service>, name: &str) -> Option<usize> {
    names(services).iter().position(|other| *other == name)
}

/// Returns the URL that the database index `index` is reached at, on the
/// host port `port`.
#[must_use]
pub(crate) fn url(port: &str, index: usize) -> String {
    format!("redis://{HOST}:{port}/{index}")
}
