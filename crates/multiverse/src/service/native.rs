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

use secrecy::ExposeSecret;

use super::{HOST, Placeholder, Service, ServiceKind};
use crate::disk::service_data::ServiceSecret;
use crate::redacted::Redacted;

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
    /// The workspace's secret, from which each MySQL account's password
    /// derives, or `None` when it is not known.
    secret: Option<ServiceSecret>,
    /// The prefix that the manifest's mysql databases and the process's
    /// MySQL accounts take, as [`crate::manifest::Manifest::mysql_prefix`]
    /// says, or `None`.
    prefix: Option<String>,
}

impl Login {
    /// Returns the login of the role `role`, whose password derives from
    /// `secret`, or is unknown without one.
    pub(crate) fn of(role: &str, secret: Option<&ServiceSecret>) -> Self {
        Self {
            role: role.to_owned(),
            password: secret.map(|secret| secret.password(role)),
            secret: secret.cloned(),
            prefix: None,
        }
    }

    /// Returns the login that a listing of the services shows, whose role
    /// is `<role>` and whose password is unknown.
    pub(crate) fn listed() -> Self {
        Self {
            role: "<role>".to_owned(),
            password: None,
            secret: None,
            prefix: None,
        }
    }

    /// Returns the login with the mysql prefix `prefix`.
    #[must_use]
    pub(crate) fn with_prefix(mut self, prefix: Option<&str>) -> Self {
        self.prefix = prefix.map(str::to_owned);
        self
    }

    /// Returns the login of the same role and prefix without the password
    /// and the secret that it derives from, so every password that it
    /// renders reads `<password>`.
    pub(crate) fn without_password(&self) -> Self {
        Self {
            role: self.role.clone(),
            password: None,
            secret: None,
            prefix: self.prefix.clone(),
        }
    }

    /// Returns the password, or `<password>` when it is not known.
    fn password(&self) -> &str {
        self.password
            .as_ref()
            .map_or("<password>", ExposeSecret::expose_secret)
    }

    /// Returns every password that a process with this login receives for the
    /// services `needed`, or none before the workspace has a secret.
    pub(crate) fn passwords<'s>(
        &self,
        needed: impl IntoIterator<Item = (&'s String, &'s Service)>,
    ) -> Vec<Redacted> {
        if self.secret.is_none() {
            return Vec::new();
        }
        let accounts = needed
            .into_iter()
            .filter(|(_, service)| service.kind == ServiceKind::Mysql)
            .map(|(name, _)| Redacted::new(self.mysql_account(&self.mysql_database(name)).1));
        self.password.iter().cloned().chain(accounts).collect()
    }

    /// Returns the database of the mysql service `name`.
    pub(crate) fn mysql_database(&self, name: &str) -> String {
        mysql::database(self.prefix.as_deref(), name)
    }

    /// Returns the MySQL account and its password that this login uses for
    /// the database `database`: `<role>` and `<password>` in a listing,
    /// and otherwise [`mysql::account`] of the role, which takes the
    /// prefix unless it is a task's, with its password, or `<password>`
    /// when the secret is not known.
    fn mysql_account(&self, database: &str) -> (String, String) {
        if self.role == "<role>" {
            return (self.role.clone(), "<password>".to_owned());
        }
        let unit = if self.role == postgres::TASK_ROLE {
            self.role.clone()
        } else {
            mysql::database(self.prefix.as_deref(), &self.role)
        };
        let account = mysql::account(&unit, database);
        let password = self.secret.as_ref().map_or_else(
            || "<password>".to_owned(),
            |secret| secret.password(&account).expose_secret().to_owned(),
        );
        (account, password)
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
        ServiceKind::Mysql => {
            let database = login.mysql_database(name);
            let (account, password) = login.mysql_account(&database);
            Urls {
                url: Some(mysql::url(&account, &password, &port, &database)),
                database: Some(database),
                inbox_url: None,
            }
        }
        ServiceKind::Smtp => Urls {
            url: Some(smtp::url(&port)),
            inbox_url: Some(smtp::inbox_url(&port_of(service.kind.http_port()))),
            ..Urls::default()
        },
        ServiceKind::Dynamodb
        | ServiceKind::S3
        | ServiceKind::Sqs
        | ServiceKind::Kms
        | ServiceKind::Ses
        | ServiceKind::Sts => Urls::default(),
    }
}

/// Returns the URLs that [`check_bindings`](super::check_bindings) compares
/// for the service `name` of `kind`: each postgres, mysql and redis service
/// has a URL of its own, each postgres and mysql service a database of its
/// own, and every smtp service shares the inbox's two URLs.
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
        database: matches!(kind, ServiceKind::Postgres | ServiceKind::Mysql)
            .then(|| format!("<database of {name}>")),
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
