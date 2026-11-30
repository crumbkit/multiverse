//! The facts of the `redis` kind: the name of its host app, the database
//! index of each service and the URL that a process receives.
//!
//! Every redis service of a workspace is one database index of one Redis
//! or Valkey, which the host app [`REDIS_APP`] runs from the host's PATH on
//! 127.0.0.1 alone, with no persistence. The services take the indexes 0,
//! 1, 2 and so on in the order of their names, so a service's index moves
//! only when a redis service whose name sorts before it is added, removed
//! or renamed. That change restarts the app, which empties every index,
//! and each process whose index moved, which receives its new URL.

use std::collections::BTreeMap;

use crate::service::{HOST, Service, ServiceKind};

/// The host app that runs the workspace's Redis or Valkey.
pub const REDIS_APP: &str = "mxv-redis";

/// The line that Redis and Valkey write to their log once they accept
/// connections, which the readiness check of [`REDIS_APP`] waits for.
pub(crate) const READY_LINE: &str = "Ready to accept connections";

/// The prefix of the input of a process that needs a redis service, which
/// holds the service's database index, so a process whose index moves
/// restarts with its new URL.
const INDEX_INPUT: &str = "redis-index:";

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

/// Returns the inputs of a process that needs the services `needed`, a
/// subset of the workspace's `services`: the database index of each redis
/// service among them, under `redis-index:<service>`.
pub(crate) fn index_inputs<'a>(
    services: &BTreeMap<String, Service>,
    needed: impl IntoIterator<Item = &'a str>,
) -> BTreeMap<String, String> {
    needed
        .into_iter()
        .filter_map(|name| {
            let index = index(services, name)?;
            Some((format!("{INDEX_INPUT}{name}"), index.to_string()))
        })
        .collect()
}

/// Returns the URL that the database index `index` is reached at, on the
/// host port `port`.
#[must_use]
pub(crate) fn url(port: &str, index: usize) -> String {
    format!("redis://{HOST}:{port}/{index}")
}
