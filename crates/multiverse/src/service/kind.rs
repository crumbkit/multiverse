//! The kind registry: one row of [`KINDS`] per service kind, which holds
//! every fact about the kind that the rest of mxv reads, so a new kind is
//! one new row.
//!
//! Each kind belongs to a [`Family`]. The `aws` kinds are local stand-ins
//! for AWS services, which a process reaches through the AWS SDKs'
//! variables. The `native` family is for kinds that run as their own host
//! processes, such as a database server, and has no kind yet.

use std::fmt;

use serde::{Deserialize, Serialize};

use super::{HOST, SERVICES_APP};

#[cfg(test)]
mod tests;

/// What a service is: the service that its backend serves.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ServiceKind {
    /// DynamoDB, which declares `tables`.
    Dynamodb,
    /// S3, which declares `buckets`.
    S3,
    /// SQS, which declares `queues`.
    Sqs,
    /// KMS, which declares `keys`.
    Kms,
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
    /// LocalStack, a container, which serves every s3, sqs and kms service.
    Aws,
}

impl Backend {
    /// Returns the backend's app name.
    #[must_use]
    pub const fn app(self) -> &'static str {
        match self {
            Self::Services => SERVICES_APP,
            Self::Aws => "mxv-aws",
        }
    }

    /// Reports whether the backend runs in a container.
    #[must_use]
    pub const fn is_container(self) -> bool {
        matches!(self, Self::Aws)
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
    /// The AWS SDKs' endpoint variable of the kind.
    pub(crate) endpoint_variable: &'static str,
    /// The key of the resources that a service of the kind declares.
    pub(crate) resources_key: &'static str,
}

/// The row of `dynamodb`.
const DYNAMODB: Row = Row {
    kind: ServiceKind::Dynamodb,
    name: "dynamodb",
    family: Family::Aws,
    backend: Backend::Services,
    port: "mxv-dynamodb",
    endpoint_variable: "AWS_ENDPOINT_URL_DYNAMODB",
    resources_key: "tables",
};

/// The row of `s3`.
const S3: Row = Row {
    kind: ServiceKind::S3,
    name: "s3",
    family: Family::Aws,
    backend: Backend::Aws,
    port: "mxv-aws",
    endpoint_variable: "AWS_ENDPOINT_URL_S3",
    resources_key: "buckets",
};

/// The row of `sqs`.
const SQS: Row = Row {
    kind: ServiceKind::Sqs,
    name: "sqs",
    family: Family::Aws,
    backend: Backend::Aws,
    port: "mxv-aws",
    endpoint_variable: "AWS_ENDPOINT_URL_SQS",
    resources_key: "queues",
};

/// The row of `kms`.
const KMS: Row = Row {
    kind: ServiceKind::Kms,
    name: "kms",
    family: Family::Aws,
    backend: Backend::Aws,
    port: "mxv-aws",
    endpoint_variable: "AWS_ENDPOINT_URL_KMS",
    resources_key: "keys",
};

/// The kind registry, one row per kind in the order of [`ServiceKind::ALL`].
pub(crate) const KINDS: [Row; 4] = [DYNAMODB, S3, SQS, KMS];

impl ServiceKind {
    /// Every kind, in the order the manifest documents them.
    pub const ALL: [Self; 4] = [Self::Dynamodb, Self::S3, Self::Sqs, Self::Kms];

    /// Returns the kind's row of [`KINDS`].
    const fn row(self) -> &'static Row {
        match self {
            Self::Dynamodb => &DYNAMODB,
            Self::S3 => &S3,
            Self::Sqs => &SQS,
            Self::Kms => &KMS,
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
    /// `mxv-aws`, LocalStack's one port, for s3, sqs and kms.
    #[must_use]
    pub const fn port(self) -> &'static str {
        self.row().port
    }

    /// Returns the AWS SDKs' endpoint variable of the kind, such as
    /// `AWS_ENDPOINT_URL_DYNAMODB`.
    #[must_use]
    pub const fn endpoint_variable(self) -> &'static str {
        self.row().endpoint_variable
    }

    /// Returns the key of the resources that a service of this kind
    /// declares, such as `tables`.
    #[must_use]
    pub const fn resources_key(self) -> &'static str {
        self.row().resources_key
    }
}

impl fmt::Display for ServiceKind {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}
