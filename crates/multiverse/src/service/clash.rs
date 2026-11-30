//! The checks that the services of a workspace agree: two services that
//! share a backend declare each resource alike, and two services that one
//! process needs bind each variable to one value.

use std::collections::BTreeMap;

use super::{Queue, Service, Table, native};

/// Two services that declare one resource differently, or bind one
/// variable to different values for one process.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Clash {
    /// What clashes: `table`, `queue` or `variable`.
    pub(crate) what: &'static str,
    /// The resource's or the variable's name, such as `inbox`.
    pub(crate) name: String,
    /// The first service.
    pub(crate) first: String,
    /// The second service.
    pub(crate) second: String,
}

/// Checks that no two of `services`, by name, declare one resource
/// differently. Every service of a workspace shares the backend of its
/// kind, so a table, bucket, queue or key that two services declare is one
/// resource, and two equal declarations are one.
///
/// # Errors
///
/// Returns the first [`Clash`].
pub(crate) fn check_resources<'a>(
    services: impl IntoIterator<Item = (&'a String, &'a Service)>,
) -> Result<(), Clash> {
    let mut tables: BTreeMap<&str, (&str, &Table)> = BTreeMap::new();
    let mut queues: BTreeMap<&str, (&str, &Queue)> = BTreeMap::new();
    for (name, service) in services {
        for (table, declared) in &service.tables {
            if let Some((first, other)) = tables.insert(table, (name, declared))
                && other != declared
            {
                return Err(Clash {
                    what: "table",
                    name: (*table).to_owned(),
                    first: first.to_owned(),
                    second: name.clone(),
                });
            }
        }
        for (queue, declared) in &service.queues {
            if let Some((first, other)) = queues.insert(queue, (name, declared))
                && other != declared
            {
                return Err(Clash {
                    what: "queue",
                    name: (*queue).to_owned(),
                    first: first.to_owned(),
                    second: name.clone(),
                });
            }
        }
    }
    Ok(())
}

/// Checks that no two of `services`, which one process needs, bind one
/// variable to different values once rendered.
///
/// # Errors
///
/// Returns the first [`Clash`], whose name is the variable.
pub(crate) fn check_bindings<'a>(
    services: impl IntoIterator<Item = (&'a String, &'a Service)>,
) -> Result<(), Clash> {
    let mut bound: BTreeMap<&str, (&str, String)> = BTreeMap::new();
    for (name, service) in services {
        // Two services on one port render a placeholder alike, so the value
        // with the port's name in place of its number compares them.
        let (port, urls) = (
            service.kind.port(),
            native::compared_urls(name, service.kind),
        );
        for (variable, value) in &service.env {
            let rendered = format!("{port} {}", value.render_with(None, &urls));
            if let Some((first, other)) = bound.insert(variable, (name, rendered.clone()))
                && other != rendered
            {
                return Err(Clash {
                    what: "variable",
                    name: (*variable).to_owned(),
                    first: first.to_owned(),
                    second: name.clone(),
                });
            }
        }
    }
    Ok(())
}
