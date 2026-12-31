//! The provisioning of a workspace's services: the tables, buckets,
//! queues, keys and, on Floci, IAM roles that its manifest declares,
//! created in its backends.
//!
//! `mxv up` runs the mxv program as the oneshot app `mxv-provision` with
//! the [`Spec`] as one JSON argument, once the backends are ready. It
//! sends plain HTTP/1.0 requests to `127.0.0.1`: the JSON protocols of
//! DynamoDB, SQS and KMS, `PUT /<bucket>` for S3, and a form for IAM. The
//! backends do not check signatures, so no request is signed. Dynoxide
//! refuses a DynamoDB request without an `Authorization` header and a date,
//! so its requests carry a fixed `X-Amz-Date` and an `Authorization` header
//! that names the placeholder access key `test` and no real signature. An
//! IAM request carries such an `Authorization` header too, which tells
//! Floci that the request is for IAM.
//!
//! A resource that exists already counts as created, so a second run
//! changes nothing. A queue that exists with another visibility timeout
//! gets the declared one. Nothing is ever deleted. The postgres services'
//! databases and roles are made with `psql`, and the mysql services'
//! databases and accounts with `mysql`, as the `postgres` and `mysql`
//! modules describe.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::Path;
use std::time::Instant;

use serde::{Deserialize, Serialize};

use crate::disk::service_data::ServiceSecret;
use crate::host_binary::HostServer;
use crate::manifest::Manifest;
use crate::printable::in_quotes;
use crate::service::{Queue, ServiceKind, Table};

mod mysql;
pub(crate) mod postgres;
mod request;
mod resources;
mod role;
#[cfg(test)]
mod tests;

pub use mysql::MysqlSpec;
pub(crate) use mysql::{kept_accounts, remove_left_dirs};
pub use postgres::PostgresSpec;
use resources::{create_bucket, create_key, create_queue, create_table};
use role::create_role;

/// The resources of a workspace's services and the host ports of its
/// backends, which `mxv-provision` receives as one JSON argument.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct Spec {
    /// The host port of the dynamodb services, which `mxv-services`
    /// serves, or `None` when no service needs it.
    pub dynamodb: Option<u16>,
    /// The host port of `mxv-aws`, which serves the s3, sqs, kms, ses and
    /// sts services, or `None` when no service needs it.
    pub aws: Option<u16>,
    /// The tables, by name.
    #[serde(default)]
    pub tables: BTreeMap<String, Table>,
    /// The buckets.
    #[serde(default)]
    pub buckets: BTreeSet<String>,
    /// The queues, by name.
    #[serde(default)]
    pub queues: BTreeMap<String, Queue>,
    /// The keys, each created with the alias `alias/<name>`.
    #[serde(default)]
    pub keys: BTreeSet<String>,
    /// The IAM roles of the sts services when the workspace runs Floci. It
    /// is empty on Rustack, which accepts any role, and the argument then
    /// leaves it out.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub roles: BTreeSet<String>,
    /// The databases and roles of the postgres services, or `None` when
    /// there are none.
    #[serde(default)]
    pub postgres: Option<PostgresSpec>,
    /// The databases and accounts of the mysql services, or `None` when
    /// there are none.
    #[serde(default)]
    pub mysql: Option<MysqlSpec>,
}

impl Spec {
    /// Returns the resources of every service of `manifest`, with the
    /// backends' host ports from `ports`, by port name, `psql` as the
    /// program that provisions its postgres services, and the `mysql`
    /// client and the service data `data` for its mysql services. The spec
    /// holds the roles of the sts services only when `aws`, the server that
    /// `mxv-aws` runs, is Floci.
    pub(crate) fn of(
        manifest: &Manifest,
        ports: &BTreeMap<String, u16>,
        psql: &Path,
        mysql: (&Path, Option<&crate::disk::service_data::ServiceData>),
        aws: HostServer,
    ) -> Self {
        let mut spec = Self::default();
        for service in manifest.services.values() {
            let port = ports.get(service.kind.port()).copied();
            match service.kind {
                ServiceKind::Dynamodb => spec.dynamodb = port,
                ServiceKind::S3
                | ServiceKind::Sqs
                | ServiceKind::Kms
                | ServiceKind::Ses
                | ServiceKind::Sts => spec.aws = port,
                ServiceKind::Postgres
                | ServiceKind::Redis
                | ServiceKind::Smtp
                | ServiceKind::Mysql => {}
            }
        }
        spec.postgres = PostgresSpec::of(manifest, ports, psql);
        spec.mysql = MysqlSpec::of(manifest, mysql.0, mysql.1);
        for service in manifest.services.values() {
            spec.tables.extend(service.tables.clone());
            spec.buckets.extend(service.buckets.iter().cloned());
            spec.queues.extend(service.queues.clone());
            spec.keys.extend(service.keys.iter().cloned());
            if aws == HostServer::Floci {
                spec.roles.extend(service.roles.iter().cloned());
            }
        }
        spec
    }

    /// Returns the name of each role and account whose password the
    /// provisioning sets: the login roles of the postgres services, and the
    /// accounts of the mysql services, of every process and of the tasks.
    pub(crate) fn logins(&self) -> impl Iterator<Item = &str> {
        let roles = self.postgres.iter().flat_map(|spec| spec.logins.keys());
        let accounts = self.mysql.iter().flat_map(|spec| spec.accounts.keys());
        roles.chain(accounts).map(String::as_str)
    }

    /// Returns the spec as the JSON argument of `mxv-provision`.
    pub(crate) fn to_argument(&self) -> String {
        // The spec is plain data, so it always serializes.
        serde_json::to_string(self).unwrap_or_default()
    }

    /// Returns the spec that `text`, the JSON argument, holds.
    ///
    /// # Errors
    ///
    /// Returns [`ProvisionError::BadSpec`] when `text` is not a spec.
    pub fn parse(text: &str) -> Result<Self, ProvisionError> {
        serde_json::from_str(text).map_err(|error| ProvisionError::BadSpec {
            message: in_quotes(&error),
        })
    }
}

/// Why the provisioning failed.
#[derive(Debug)]
#[non_exhaustive]
pub enum ProvisionError {
    /// The argument is not a [`Spec`].
    BadSpec {
        /// Why, from the JSON reader.
        message: String,
    },
    /// The spec names a resource whose backend has no port.
    NoBackend {
        /// The resource, such as `table inbox`.
        resource: String,
    },
    /// A backend did not answer, or answered with a server error, until
    /// the deadline.
    Unreachable {
        /// The resource, such as `table inbox`.
        resource: String,
        /// The last error.
        message: String,
    },
    /// A backend refused to create a resource.
    Refused {
        /// The resource, such as `table inbox`.
        resource: String,
        /// The HTTP status.
        status: u16,
        /// The backend's error code, such as `ValidationException`, and
        /// its message.
        error: String,
    },
    /// A table exists with a shape other than the manifest declares,
    /// which the provisioning does not change in place.
    Changed {
        /// The resource, such as `table inbox`.
        resource: String,
        /// What differs, such as `expiry on `gone``.
        what: String,
        /// Whether `what` names one thing, which the message calls `it`,
        /// or several, which it calls `them`.
        one: bool,
    },
    /// The spec names postgres or mysql services, and the environment gave
    /// no secret to derive their passwords from.
    NoSecret,
    /// `psql` failed to create the postgres services' databases and roles.
    Postgres {
        /// What failed, naming `psql`.
        message: String,
    },
    /// `mysql` failed to create the mysql services' databases and
    /// accounts, or to take away the accounts that no need names.
    Mysql {
        /// What failed, naming `mysql`.
        message: String,
    },
}

impl fmt::Display for ProvisionError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BadSpec { message } => {
                write!(
                    formatter,
                    "the argument is not a provisioning spec: {message}"
                )
            }
            Self::NoBackend { resource } => {
                write!(
                    formatter,
                    "the spec names the {resource}, and no port for its backend"
                )
            }
            Self::Unreachable { resource, message } => write!(
                formatter,
                "the backend of the {resource} did not answer before the deadline: {message}"
            ),
            Self::Refused {
                resource,
                status,
                error,
            } => write!(
                formatter,
                "the backend refused to create the {resource} with HTTP status {status}: {error}"
            ),
            Self::Changed {
                resource,
                what,
                one,
            } => write!(
                formatter,
                "the {resource} exists with {what} other than the manifest declares, and mxv cannot change {} in place; run `mxv down`, which drops the backends' in-memory data, and then `mxv up`",
                if *one { "it" } else { "them" }
            ),
            Self::NoSecret => formatter.write_str(
                "the spec names postgres or mysql services, and the environment holds no secret to derive their passwords from",
            ),
            Self::Postgres { message } => write!(
                formatter,
                "the postgres databases and roles could not be created: {message}"
            ),
            Self::Mysql { message } => write!(
                formatter,
                "the mysql databases and accounts could not be provisioned: {message}"
            ),
        }
    }
}

impl std::error::Error for ProvisionError {}

/// Creates every resource of `spec`, each that exists already counting as
/// created, and retries each request until `deadline` while its backend
/// still starts. It calls `log` with one line for each resource. The
/// postgres services' passwords derive from `secret`.
///
/// # Errors
///
/// Returns the [`ProvisionError`] of the first resource that cannot be
/// created.
pub fn provision(
    spec: &Spec,
    secret: Option<&ServiceSecret>,
    deadline: Instant,
    log: &mut dyn FnMut(&str),
) -> Result<(), ProvisionError> {
    let backend = |port: Option<u16>, resource: &str| {
        port.ok_or_else(|| ProvisionError::NoBackend {
            resource: resource.to_owned(),
        })
    };
    for (name, table) in &spec.tables {
        let resource = format!("table {name}");
        let port = backend(spec.dynamodb, &resource)?;
        log(&create_table(port, name, table, &resource, deadline)?);
    }
    for name in &spec.buckets {
        let resource = format!("bucket {name}");
        let port = backend(spec.aws, &resource)?;
        log(&create_bucket(port, name, &resource, deadline)?);
    }
    for (name, queue) in &spec.queues {
        let resource = format!("queue {name}");
        let port = backend(spec.aws, &resource)?;
        log(&create_queue(port, name, queue, &resource, deadline)?);
    }
    for name in &spec.keys {
        let resource = format!("key alias/{name}");
        let port = backend(spec.aws, &resource)?;
        log(&create_key(port, name, &resource, deadline)?);
    }
    for name in &spec.roles {
        let resource = format!("role {name}");
        let port = backend(spec.aws, &resource)?;
        log(&create_role(port, name, &resource, deadline)?);
    }
    if let Some(postgres) = &spec.postgres {
        postgres::provision(postgres, secret, deadline, log)?;
    }
    if let Some(mysql) = &spec.mysql {
        mysql::provision(mysql, secret, deadline, log)?;
    }
    Ok(())
}
