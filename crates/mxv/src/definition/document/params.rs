//! The resources of a service in `mxv/definition/v1`.

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::Serialize;

/// The resources and roles that a service declares. A field is absent when
/// the service declares none of its kind.
#[derive(Debug, Default, Serialize, JsonSchema)]
pub(crate) struct Params {
    /// The tables of a dynamodb service, by name.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) tables: BTreeMap<String, TableParam>,
    /// The buckets of an s3 service.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) buckets: Vec<String>,
    /// The queues of an sqs service, by name.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) queues: BTreeMap<String, QueueParam>,
    /// The keys of a kms service.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) keys: Vec<String>,
    /// The IAM roles of an sts service, which the app assumes, by name.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) roles: BTreeMap<String, RoleParam>,
}

/// A DynamoDB table.
#[derive(Debug, Serialize, JsonSchema)]
pub(crate) struct TableParam {
    /// The partition key as `<name>:<type>`, such as `pk:S`.
    pub(crate) hash: String,
    /// The sort key as `<name>:<type>`, or null.
    pub(crate) range: Option<String>,
    /// The attribute that holds each item's expiry time, or null.
    pub(crate) ttl: Option<String>,
    /// The global secondary indexes, by name.
    pub(crate) indexes: BTreeMap<String, IndexParam>,
}

/// A global secondary index of a table.
#[derive(Debug, Serialize, JsonSchema)]
pub(crate) struct IndexParam {
    /// The partition key as `<name>:<type>`.
    pub(crate) hash: String,
    /// The sort key as `<name>:<type>`, or null.
    pub(crate) range: Option<String>,
}

/// An SQS queue.
#[derive(Debug, Serialize, JsonSchema)]
pub(crate) struct QueueParam {
    /// How long a received message stays hidden, in seconds, or null for
    /// SQS's default.
    pub(crate) visibility_timeout_seconds: Option<u32>,
}

/// An IAM role. It has no field yet, and a reader ignores a field that it
/// does not know.
#[derive(Debug, Serialize, JsonSchema)]
pub(crate) struct RoleParam {}
