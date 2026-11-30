//! The native kinds' share of the variables that a process receives: the
//! `{url}` placeholder of a service's `env`, which carries the process's
//! own role and password, and libpq's `PG` variables.
//!
//! A process logs in with a [`Login`]: a role named after the process, or
//! [`postgres::TASK_ROLE`] for a task, and the role's password, which
//! [`ServiceSecret::password`] derives from the workspace's secret. Before the
//! workspace has a secret, and in a listing of the services, the password
//! renders as `<password>`.

use std::collections::BTreeMap;

use super::{HOST, Service, ServiceKind};
use crate::disk::service_data::ServiceSecret;
use crate::redacted::Redacted;

pub(crate) mod postgres;

#[cfg(test)]
mod tests;

/// The role and password that a process logs in to the native services
/// with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Login {
    /// The role's name.
    role: String,
    /// The role's password, or `None` when it is not known.
    password: Option<Redacted>,
}

impl Login {
    /// Returns the login of the role `role`, whose password derives from
    /// `secret`, or is unknown without one.
    pub(crate) fn of(role: &str, secret: Option<&ServiceSecret>) -> Self {
        Self {
            role: role.to_owned(),
            password: secret.map(|secret| secret.password(role)),
        }
    }

    /// Returns the login that a listing of the services shows, whose role
    /// is `<role>` and whose password is unknown.
    pub(crate) fn listed() -> Self {
        Self {
            role: "<role>".to_owned(),
            password: None,
        }
    }

    /// Returns the password, or `<password>` when it is not known.
    fn password(&self) -> &str {
        self.password
            .as_ref()
            .map_or("<password>", Redacted::reveal)
    }
}

/// Returns the URL that `{url}` renders as in the service `name`, for
/// `login` and the backend's host port `port`, or `None` for a kind
/// without a URL.
pub(crate) fn url(
    name: &str,
    service: &Service,
    port: Option<u16>,
    login: &Login,
) -> Option<String> {
    let port = port.map_or_else(|| "<port>".to_owned(), |port| port.to_string());
    match service.kind {
        ServiceKind::Postgres => Some(postgres::url(&login.role, login.password(), &port, name)),
        ServiceKind::Dynamodb | ServiceKind::S3 | ServiceKind::Sqs | ServiceKind::Kms => None,
    }
}

/// Returns libpq's `PGHOST`, `PGPORT`, `PGDATABASE`, `PGUSER` and
/// `PGPASSWORD` for a process that needs exactly one postgres service of
/// `needed`, so `psql` and other libpq clients connect with no arguments,
/// and nothing for a process that needs none or several.
pub(crate) fn connection_variables(
    needed: &[(&String, &Service)],
    ports: &BTreeMap<String, u16>,
    login: &Login,
) -> BTreeMap<String, String> {
    let mut postgres = needed
        .iter()
        .filter(|(_, service)| service.kind == ServiceKind::Postgres);
    let (Some((name, service)), None) = (postgres.next(), postgres.next()) else {
        return BTreeMap::new();
    };
    let port = ports
        .get(service.kind.port())
        .map_or_else(|| "<port>".to_owned(), u16::to_string);
    [
        ("PGHOST", HOST.to_owned()),
        ("PGPORT", port),
        ("PGDATABASE", (*name).clone()),
        ("PGUSER", login.role.clone()),
        ("PGPASSWORD", login.password().to_owned()),
    ]
    .into_iter()
    .map(|(variable, value)| (variable.to_owned(), value))
    .collect()
}
