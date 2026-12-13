//! The kind registry: one row of [`KINDS`] per service kind, which holds
//! every fact about the kind that the rest of mxv reads, so a new kind is
//! one new row.
//!
//! Each kind belongs to a [`Family`]. The `aws` kinds are local stand-ins
//! for AWS services, which a process reaches through the AWS SDKs'
//! variables: dynamodb in `mxv-services`, and s3, sqs, kms and ses in
//! `mxv-aws`, which runs the host's Rustack on one port for all four. The `native` kinds run a server from the host's PATH as
//! their own host app, PostgreSQL in `mxv-postgres`, Redis or Valkey in
//! `mxv-redis`, Mailpit in `mxv-smtp` and MySQL in `mxv-mysql`, which a
//! process reaches through the connection URL of its service's `env`.

use std::fmt;

use serde::{Deserialize, Serialize};

use super::{HOST, MYSQL_APP, POSTGRES_APP, REDIS_APP, SERVICES_APP, SMTP_APP};
use crate::host_binary::HostServer;

#[cfg(test)]
mod tests;

/// What a service is: the service that its backend serves.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[non_exhaustive]
pub enum ServiceKind {
    /// DynamoDB, which declares `tables`.
    Dynamodb,
    /// S3, which declares `buckets`.
    S3,
    /// SQS, which declares `queues`.
    Sqs,
    /// KMS, which declares `keys`.
    Kms,
    /// SES, which declares no resources.
    Ses,
    /// PostgreSQL, one database of the workspace's cluster, which declares
    /// no resources.
    Postgres,
    /// Redis, one database index of the workspace's Redis or Valkey, which
    /// declares no resources.
    Redis,
    /// SMTP, which the workspace's one Mailpit inbox receives, and which
    /// declares no resources.
    Smtp,
    /// MySQL, one database of the workspace's MySQL server, which declares
    /// no resources.
    Mysql,
}

/// The family of a kind: how a process reaches the kind's backend.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum Family {
    /// A local stand-in for an AWS service, which a process reaches
    /// through the AWS SDKs' endpoint, region and credential variables.
    Aws,
    /// A server that runs as its own host process, which a process reaches
    /// through the connection variables of its service's `env`.
    Native,
}

impl Family {
    /// Returns the family's name, `aws` or `native`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Aws => "aws",
            Self::Native => "native",
        }
    }
}

/// An app that serves the services of a workspace.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum Backend {
    /// The host app [`SERVICES_APP`], which serves every dynamodb service
    /// in memory with Dynoxide.
    Services,
    /// The host app `mxv-aws`, which runs the host's Rustack and serves
    /// every s3, sqs, kms and ses service on one port.
    Rustack,
    /// The host app [`POSTGRES_APP`], which runs the host's PostgreSQL
    /// with one cluster for every postgres service.
    Postgres,
    /// The host app [`REDIS_APP`], which runs the host's Redis or Valkey
    /// with one database index for each redis service.
    Redis,
    /// The host app [`SMTP_APP`], which runs the host's Mailpit with one
    /// inbox for every smtp service.
    Smtp,
    /// The host app [`MYSQL_APP`], which runs the host's MySQL with one
    /// server for every mysql service.
    Mysql,
}

impl Backend {
    /// Returns the backend's app name.
    #[must_use]
    pub const fn app(self) -> &'static str {
        match self {
            Self::Services => SERVICES_APP,
            Self::Rustack => "mxv-aws",
            Self::Postgres => POSTGRES_APP,
            Self::Redis => REDIS_APP,
            Self::Smtp => SMTP_APP,
            Self::Mysql => MYSQL_APP,
        }
    }

    /// Reports whether the backend's server derives its passwords from the
    /// workspace's secret, which must exist before the plan reads it.
    #[must_use]
    pub const fn has_secret(&self) -> bool {
        matches!(self, Self::Postgres | Self::Mysql)
    }

    /// Returns the server on the host's PATH that the backend runs, or
    /// `None` for a backend that mxv serves itself.
    #[must_use]
    pub const fn server(self) -> Option<HostServer> {
        match self {
            Self::Postgres => Some(HostServer::Postgres),
            Self::Redis => Some(HostServer::Redis),
            Self::Smtp => Some(HostServer::Mailpit),
            Self::Rustack => Some(HostServer::Rustack),
            Self::Mysql => Some(HostServer::Mysql),
            Self::Services => None,
        }
    }

    /// Returns the backend's endpoint, `http://127.0.0.1:<port>`.
    #[must_use]
    pub fn endpoint(port: u16) -> String {
        format!("http://{HOST}:{port}")
    }
}

/// The facts of one kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Row {
    /// The kind the row describes.
    pub(crate) kind: ServiceKind,
    /// The kind as a manifest writes it, such as `dynamodb`.
    pub(crate) name: &'static str,
    /// The kind's family.
    pub(crate) family: Family,
    /// The backend that serves the kind.
    pub(crate) backend: Backend,
    /// The name of the port in the workspace's port ledger that the
    /// backend serves the kind on.
    pub(crate) port: &'static str,
    /// The AWS SDKs' endpoint variables of the kind, none for a native
    /// kind.
    pub(crate) endpoint_variables: &'static [&'static str],
    /// The key of the resources that a service of the kind declares, or
    /// `None` for a kind that declares none.
    pub(crate) resources_key: Option<&'static str>,
    /// The name of the port in the workspace's port ledger of the
    /// backend's HTTP interface, which the backend serves beside
    /// [`Row::port`], or `None` for a backend with one port.
    pub(crate) http_port: Option<&'static str>,
}

/// The row of `dynamodb`.
const DYNAMODB: Row = Row {
    kind: ServiceKind::Dynamodb,
    name: "dynamodb",
    family: Family::Aws,
    backend: Backend::Services,
    port: "mxv-dynamodb",
    endpoint_variables: &["AWS_ENDPOINT_URL_DYNAMODB"],
    resources_key: Some("tables"),
    http_port: None,
};

/// The row of `s3`.
const S3: Row = Row {
    kind: ServiceKind::S3,
    name: "s3",
    family: Family::Aws,
    backend: Backend::Rustack,
    port: "mxv-aws",
    endpoint_variables: &["AWS_ENDPOINT_URL_S3"],
    resources_key: Some("buckets"),
    http_port: None,
};

/// The row of `sqs`.
const SQS: Row = Row {
    kind: ServiceKind::Sqs,
    name: "sqs",
    family: Family::Aws,
    backend: Backend::Rustack,
    port: "mxv-aws",
    endpoint_variables: &["AWS_ENDPOINT_URL_SQS"],
    resources_key: Some("queues"),
    http_port: None,
};

/// The row of `kms`.
const KMS: Row = Row {
    kind: ServiceKind::Kms,
    name: "kms",
    family: Family::Aws,
    backend: Backend::Rustack,
    port: "mxv-aws",
    endpoint_variables: &["AWS_ENDPOINT_URL_KMS"],
    resources_key: Some("keys"),
    http_port: None,
};

/// The row of `ses`, whose clients read the endpoint of SES's first API
/// or of its second, SESv2.
const SES: Row = Row {
    kind: ServiceKind::Ses,
    name: "ses",
    family: Family::Aws,
    backend: Backend::Rustack,
    port: "mxv-aws",
    endpoint_variables: &["AWS_ENDPOINT_URL_SES", "AWS_ENDPOINT_URL_SESV2"],
    resources_key: None,
    http_port: None,
};

/// The row of `postgres`.
const POSTGRES: Row = Row {
    kind: ServiceKind::Postgres,
    name: "postgres",
    family: Family::Native,
    backend: Backend::Postgres,
    port: POSTGRES_APP,
    endpoint_variables: &[],
    resources_key: None,
    http_port: None,
};

/// The row of `redis`.
const REDIS: Row = Row {
    kind: ServiceKind::Redis,
    name: "redis",
    family: Family::Native,
    backend: Backend::Redis,
    port: REDIS_APP,
    endpoint_variables: &[],
    resources_key: None,
    http_port: None,
};

/// The row of `smtp`, whose backend serves SMTP on its port and the inbox's
/// web interface and API on its HTTP port.
const SMTP: Row = Row {
    kind: ServiceKind::Smtp,
    name: "smtp",
    family: Family::Native,
    backend: Backend::Smtp,
    port: SMTP_APP,
    endpoint_variables: &[],
    resources_key: None,
    http_port: Some("mxv-smtp-http"),
};

/// The row of `mysql`.
const MYSQL: Row = Row {
    kind: ServiceKind::Mysql,
    name: "mysql",
    family: Family::Native,
    backend: Backend::Mysql,
    port: MYSQL_APP,
    endpoint_variables: &[],
    resources_key: None,
    http_port: None,
};

/// The kind registry, one row per kind in the order of [`ServiceKind::ALL`].
pub(crate) const KINDS: [Row; 9] = [DYNAMODB, S3, SQS, KMS, SES, POSTGRES, REDIS, SMTP, MYSQL];

impl ServiceKind {
    /// Every kind, in the order the manifest documents them.
    pub const ALL: [Self; 9] = [
        Self::Dynamodb,
        Self::S3,
        Self::Sqs,
        Self::Kms,
        Self::Ses,
        Self::Postgres,
        Self::Redis,
        Self::Smtp,
        Self::Mysql,
    ];

    /// Returns the kind's row of [`KINDS`].
    const fn row(self) -> &'static Row {
        match self {
            Self::Dynamodb => &DYNAMODB,
            Self::S3 => &S3,
            Self::Sqs => &SQS,
            Self::Kms => &KMS,
            Self::Ses => &SES,
            Self::Postgres => &POSTGRES,
            Self::Redis => &REDIS,
            Self::Smtp => &SMTP,
            Self::Mysql => &MYSQL,
        }
    }

    /// Returns the kind as a manifest writes it, such as `dynamodb`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        self.row().name
    }

    /// Returns the kind that a manifest writes as `text`, or `None`.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        KINDS
            .iter()
            .find(|row| row.name == text)
            .map(|row| row.kind)
    }

    /// Returns the kind's family.
    #[must_use]
    pub const fn family(self) -> Family {
        self.row().family
    }

    /// Returns the backend that serves the kind.
    #[must_use]
    pub const fn backend(self) -> Backend {
        self.row().backend
    }

    /// Returns the name of the port in the workspace's port ledger that
    /// the kind's backend serves it on: `mxv-dynamodb` for dynamodb, and
    /// `mxv-aws`, Rustack's one port, for s3, sqs, kms and ses, and the
    /// name of the host app for each native kind, such as `mxv-smtp`.
    #[must_use]
    pub const fn port(self) -> &'static str {
        self.row().port
    }

    /// Returns the AWS SDKs' endpoint variables of the kind, such as
    /// `AWS_ENDPOINT_URL_DYNAMODB`, or none for a native kind. ses has two,
    /// one for each of SES's APIs.
    #[must_use]
    pub const fn endpoint_variables(self) -> &'static [&'static str] {
        self.row().endpoint_variables
    }

    /// Returns the key of the resources that a service of this kind
    /// declares, such as `tables`, or `None` for a kind that declares none.
    #[must_use]
    pub const fn resources_key(self) -> Option<&'static str> {
        self.row().resources_key
    }

    /// Returns the name of the second port in the workspace's port ledger
    /// that the kind's backend serves its HTTP interface on,
    /// `mxv-smtp-http` for smtp, or `None` for a kind with one port.
    #[must_use]
    pub const fn http_port(self) -> Option<&'static str> {
        self.row().http_port
    }
}

impl fmt::Display for ServiceKind {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// Reports whether `name` is a valid DynamoDB table or index name: 3 to
/// 255 letters, digits, `_`, `-` and `.`.
#[must_use]
pub(crate) fn is_table_name(name: &str) -> bool {
    (3..=255).contains(&name.len())
        && name
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || "_-.".contains(character))
}

/// Reports whether `name` is a valid S3 bucket name: 3 to 63 lowercase
/// letters, digits, `-` and `.`, which starts and ends with a letter or a
/// digit and holds no `..`.
#[must_use]
pub(crate) fn is_bucket_name(name: &str) -> bool {
    let edge = |character: Option<char>| {
        character
            .is_some_and(|character| character.is_ascii_lowercase() || character.is_ascii_digit())
    };
    (3..=63).contains(&name.len())
        && name.chars().all(|character| {
            character.is_ascii_lowercase() || character.is_ascii_digit() || "-.".contains(character)
        })
        && edge(name.chars().next())
        && edge(name.chars().last())
        && !name.contains("..")
}

/// Reports whether `name` is a valid SQS standard queue name: 1 to 80
/// letters, digits, `-` and `_`.
#[must_use]
pub(crate) fn is_queue_name(name: &str) -> bool {
    (1..=80).contains(&name.len())
        && name
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || "-_".contains(character))
}

/// Reports whether `name` is a valid KMS alias name after `alias/`: 1 to
/// 250 letters, digits, `/`, `_` and `-`, which does not start with
/// `aws/`, the prefix AWS keeps for its own keys.
#[must_use]
pub(crate) fn is_key_name(name: &str) -> bool {
    (1..=250).contains(&name.len())
        && name
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || "/_-".contains(character))
        && !name.starts_with("aws/")
}
