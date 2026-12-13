//! The native kinds' share of the variables that a process receives: the
//! `{url}` placeholder of a service's `env`, which for postgres carries the
//! process's own role and password, for redis names the service's database
//! index and for smtp the shared inbox, the `{inbox_url}` placeholder of an
//! smtp service, and libpq's `PG` variables.
//!
//! A process logs in with a [`Login`]: a role named after the process, or
//! [`postgres::TASK_ROLE`] for a task, and the role's password, which
//! [`ServiceSecret::password`] derives from the workspace's secret. Before the
//! workspace has a secret, and in a listing of the services, the password
//! renders as `<password>`.

use std::collections::BTreeMap;

use super::{HOST, Placeholder, Service, ServiceKind};
use crate::disk::service_data::ServiceSecret;
use crate::redacted::Redacted;

#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "no manifest accepts the mysql kind yet, so only the tests call its name rules"
    )
)]
pub(crate) mod mysql;
pub(crate) mod postgres;
pub(crate) mod redis;
pub(crate) mod smtp;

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

/// What the native placeholders of one service's `env` render as.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Urls {
    /// What `{url}` renders as, or `None` for a kind without a URL, which
    /// renders it as `<url>`.
    pub url: Option<String>,
    /// What `{database}` renders as, or `None` for a kind without a
    /// database name, which renders it as `<database>`.
    pub database: Option<String>,
    /// What `{inbox_url}` renders as, or `None` for a kind without an
    /// inbox, which renders it as `<inbox_url>`.
    pub inbox_url: Option<String>,
}

/// Returns the URLs of the service `name` of `services`, the workspace's
/// services, for `login` and the backends' host ports `ports`. A port
/// that `ports` lacks renders as `<port>`.
pub(crate) fn urls(
    name: &str,
    service: &Service,
    services: &BTreeMap<String, Service>,
    ports: &BTreeMap<String, u16>,
    login: &Login,
) -> Urls {
    let port_of = |ledger: Option<&str>| {
        ledger
            .and_then(|ledger| ports.get(ledger))
            .map_or_else(|| "<port>".to_owned(), u16::to_string)
    };
    let port = port_of(Some(service.kind.port()));
    match service.kind {
        ServiceKind::Postgres => Urls {
            url: Some(postgres::url(&login.role, login.password(), &port, name)),
            database: Some(name.to_owned()),
            inbox_url: None,
        },
        ServiceKind::Redis => Urls {
            url: redis::index(services, name).map(|index| redis::url(&port, index)),
            ..Urls::default()
        },
        ServiceKind::Smtp => Urls {
            url: Some(smtp::url(&port)),
            inbox_url: Some(smtp::inbox_url(&port_of(service.kind.http_port()))),
            ..Urls::default()
        },
        ServiceKind::Dynamodb
        | ServiceKind::S3
        | ServiceKind::Sqs
        | ServiceKind::Kms
        | ServiceKind::Ses => Urls::default(),
    }
}

/// Returns the URLs that [`check_bindings`](super::check_bindings) compares
/// for the service `name` of `kind`: each postgres and redis service has a
/// URL of its own, each postgres service a database of its own, and every
/// smtp service shares the inbox's two URLs.
pub(crate) fn compared_urls(name: &str, kind: ServiceKind) -> Urls {
    if kind == ServiceKind::Smtp {
        return Urls {
            url: Some("<url of the inbox>".to_owned()),
            inbox_url: Some("<inbox_url of the inbox>".to_owned()),
            database: None,
        };
    }
    Urls {
        url: Some(format!("<url of {name}>")),
        database: (kind == ServiceKind::Postgres).then(|| format!("<database of {name}>")),
        inbox_url: None,
    }
}

/// Returns what a listing of the services shows of the service's URLs
/// beside its variables: for an smtp service, `{url}` and `{inbox_url}`
/// with their values, so a person finds the inbox whatever the service's
/// `env` binds, and nothing for another kind.
pub(crate) fn listed_urls(urls: &Urls, kind: ServiceKind) -> BTreeMap<String, String> {
    if kind != ServiceKind::Smtp {
        return BTreeMap::new();
    }
    [
        (Placeholder::Url, urls.url.clone()),
        (Placeholder::InboxUrl, urls.inbox_url.clone()),
    ]
    .into_iter()
    .filter_map(|(placeholder, value)| Some((placeholder.text(), value?)))
    .collect()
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
