//! The local AWS services of a manifest, which `[service.<name>]` tables
//! declare, and the backends that mxv runs for them.
//!
//! ```toml
//! [service.store]
//! kind = "dynamodb"
//! tables.inbox = { hash = "pk:S", range = "sk:S", ttl = "expires" }
//! env = { INBOX_TABLE = "{table.inbox}" }
//!
//! [service.mail]
//! kind = "s3"
//! buckets = ["inbox-mail"]
//!
//! [service.mail-queue]
//! kind = "sqs"
//! queues.inbox-mail = { visibility_timeout_seconds = 120 }
//!
//! [service.keys]
//! kind = "kms"
//! keys = ["inbox-mail"]
//!
//! [processes.worker]
//! argv = ["cargo", "run", "--bin", "worker"]
//! needs = ["store", "mail", "mail-queue", "keys"]
//! ```
//!
//! Every dynamodb service of a workspace shares one in-memory DynamoDB,
//! which Dynoxide serves in the host app [`SERVICES_APP`], the backend
//! [`Backend::Services`]. Every s3, sqs and kms service shares one
//! LocalStack container, the app [`Backend::Aws`]. Each kind listens on
//! one port of the workspace's port ledger, which [`ServiceKind::port`]
//! names. The host app [`PROVISION_APP`] creates the declared resources
//! once the backends are ready. Each kind's facts, such as its backend,
//! port and family, are one row of the kind registry in `service/kind.rs`.
//!
//! A postgres service is one database of the workspace's cluster, which
//! the host's PostgreSQL serves in the host app [`POSTGRES_APP`], as the
//! `native` module describes.
//!
//! A process that lists a service in `needs` starts after the service's
//! backend and the provisioning, and receives the variables that
//! [`variables`] returns: for an AWS kind, the AWS SDKs' endpoint, region
//! and credential variables, which point it at the backends, and for every
//! kind the service's own `env`. No AWS value is a secret: the access keys
//! are the literal `test`, which the backends accept and real AWS refuses.
//! A postgres `{url}` carries the process's own password.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::braces::{self, BadBrace, Piece};

mod kind;
pub(crate) mod native;

pub use kind::{Backend, Family, ServiceKind};
pub(crate) use kind::{is_bucket_name, is_key_name, is_queue_name, is_table_name};
pub(crate) use native::Login;
pub use native::postgres::POSTGRES_APP;

#[cfg(test)]
mod tests;

/// The prefix of the names of mxv's own apps and ports. A manifest's
/// process, container or port may not start with it.
/// This is the value of mxv's profile, [`Host::mxv`](crate::Host::mxv);
/// another host's is [`Host::unit_prefix`](crate::Host::unit_prefix).
pub const RESERVED_PREFIX: &str = "mxv-";

/// The name of the host app that creates the declared resources.
pub const PROVISION_APP: &str = "mxv-provision";

/// The name of the host app that serves the dynamodb services in memory,
/// which runs mxv itself as `mxv phase services`.
pub const SERVICES_APP: &str = "mxv-services";

/// The line that [`SERVICES_APP`] writes to its log once it listens on
/// every port, which its readiness check waits for.
pub const SERVICES_READY: &str = "mxv-services ready";

/// The LocalStack community image, 4.14.0, pinned by its digest. Later
/// LocalStack releases need an account token, so an upgrade checks first
/// that the new tag still runs without one.
pub const LOCALSTACK_IMAGE: &str = "localstack/localstack:4.14.0@sha256:3ebc37595918b8accb852f8048fef2aff047d465167edd655528065b07bc364a";

/// The region that every process that needs a service receives.
pub const REGION: &str = "us-east-1";

/// The account id that LocalStack gives every resource.
pub const ACCOUNT: &str = "000000000000";

/// The address that every endpoint uses. The AWS SDKs choose S3's path
/// style only for an IP address, so no endpoint names `localhost`.
pub const HOST: &str = "127.0.0.1";

/// The variables that every process that needs a service receives, on top
/// of the endpoint of each kind it needs and the services' own `env`. The
/// access keys are placeholders that the backends accept. The metadata and
/// file variables stop the SDKs from reading a real profile or the instance
/// metadata service. `AWS_ENDPOINT_URL` sends a client of a kind that the
/// process does not need to the discard port on 127.0.0.1, where it fails
/// locally instead of reaching AWS.
pub const COMMON_VARIABLES: &[(&str, &str)] = &[
    ("AWS_REGION", REGION),
    ("AWS_ACCESS_KEY_ID", "test"),
    ("AWS_SECRET_ACCESS_KEY", "test"),
    ("AWS_EC2_METADATA_DISABLED", "true"),
    ("AWS_ENDPOINT_URL", "http://127.0.0.1:9"),
    ("AWS_CONFIG_FILE", "/dev/null"),
    ("AWS_SHARED_CREDENTIALS_FILE", "/dev/null"),
];

/// The prefix of the AWS SDKs' variables. A process that needs a service
/// receives only the ones mxv sets, and its manifest may set none.
pub const AWS_PREFIX: &str = "AWS_";

/// The type of a key attribute of a table: a string, a number or binary
/// data, which DynamoDB writes `S`, `N` and `B`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum AttributeType {
    /// A string.
    S,
    /// A number.
    N,
    /// Binary data.
    B,
}

/// A key attribute of a table or an index, which a manifest writes as
/// `<name>:<type>`, such as `pk:S`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyAttribute {
    /// The attribute's name.
    pub name: String,
    /// The attribute's type.
    #[serde(rename = "type")]
    pub kind: AttributeType,
}

impl KeyAttribute {
    /// Returns the attribute that `text` writes as `<name>:<type>`, or
    /// `None` when it is not one. The name holds 1 to 255 bytes.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let (name, kind) = text.rsplit_once(':')?;
        let kind = match kind {
            "S" => AttributeType::S,
            "N" => AttributeType::N,
            "B" => AttributeType::B,
            _ => return None,
        };
        (!name.is_empty() && name.len() <= 255).then(|| Self {
            name: name.to_owned(),
            kind,
        })
    }
}

/// A global secondary index of a table, which projects every attribute.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Index {
    /// The index's partition key, AWS's `HASH` key.
    pub hash: KeyAttribute,
    /// The index's sort key, AWS's `RANGE` key, or `None`.
    pub range: Option<KeyAttribute>,
}

/// A DynamoDB table, billed per request.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Table {
    /// The partition key, AWS's `HASH` key.
    pub hash: KeyAttribute,
    /// The sort key, AWS's `RANGE` key, or `None`.
    pub range: Option<KeyAttribute>,
    /// The attribute that holds each item's expiry time, or `None` when
    /// items never expire.
    pub ttl: Option<String>,
    /// The global secondary indexes, by name.
    pub indexes: BTreeMap<String, Index>,
}

/// An SQS standard queue.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Queue {
    /// How long a received message stays hidden from other receivers, in
    /// seconds, or `None` for SQS's default of 30.
    pub visibility_timeout_seconds: Option<u32>,
}

/// The longest visibility timeout of a queue, twelve hours, in seconds.
pub const MOST_VISIBILITY_SECONDS: u32 = 43_200;

/// One `[service.<name>]` table.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Service {
    /// The service's kind.
    pub kind: ServiceKind,
    /// The tables of a dynamodb service, by name.
    pub tables: BTreeMap<String, Table>,
    /// The buckets of an s3 service.
    pub buckets: BTreeSet<String>,
    /// The queues of an sqs service, by name.
    pub queues: BTreeMap<String, Queue>,
    /// The keys of a kms service, each a symmetric key with the alias
    /// `alias/<name>`.
    pub keys: BTreeSet<String>,
    /// The variables that each process that needs the service receives,
    /// whose values may name the service's endpoint and resources.
    pub env: BTreeMap<String, ServiceValue>,
}

impl Service {
    /// Returns an empty service of `kind`, with no resources and no `env`.
    #[must_use]
    pub const fn new(kind: ServiceKind) -> Self {
        Self {
            kind,
            tables: BTreeMap::new(),
            buckets: BTreeSet::new(),
            queues: BTreeMap::new(),
            keys: BTreeSet::new(),
            env: BTreeMap::new(),
        }
    }

    /// Reports whether the service declares the resource that
    /// `placeholder` names. `{port}` and `{host_port}` are declared by
    /// every service, `{endpoint}` by an AWS kind and `{url}` by a native
    /// kind.
    #[must_use]
    pub fn declares(&self, placeholder: &Placeholder) -> bool {
        let native = self.kind.family() == Family::Native;
        match placeholder {
            Placeholder::Port | Placeholder::HostPort => true,
            Placeholder::Endpoint => !native,
            Placeholder::Url => native,
            Placeholder::Table(name) => self.tables.contains_key(name),
            Placeholder::Bucket(name) => self.buckets.contains(name),
            Placeholder::Queue(name) | Placeholder::QueueUrl(name) => {
                self.queues.contains_key(name)
            }
            Placeholder::Key(name) => self.keys.contains(name),
        }
    }

    /// Returns the variables of the service's `env`, each rendered with
    /// the host port `port` of its backend, or with `<port>` in its place
    /// when the workspace holds no port for the backend yet, and with `url`
    /// for `{url}`.
    #[must_use]
    pub fn rendered_env(&self, port: Option<u16>, url: Option<&str>) -> BTreeMap<String, String> {
        self.env
            .iter()
            .map(|(variable, value)| (variable.clone(), value.render_with(port, url)))
            .collect()
    }
}

/// A placeholder of a service's `env` value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Placeholder {
    /// `{endpoint}`, the backend's `http://127.0.0.1:<port>`.
    Endpoint,
    /// `{port}`, the backend's host port.
    Port,
    /// `{host_port}`, `127.0.0.1:<port>` without a scheme, for a client
    /// such as DuckDB's httpfs that takes a host and a port.
    HostPort,
    /// `{url}`, a native service's connection URL with the process's own
    /// role and password, such as `postgres://web:<password>@...`.
    Url,
    /// `{table.<name>}`, the table's name.
    Table(String),
    /// `{bucket.<name>}`, the bucket's name.
    Bucket(String),
    /// `{queue.<name>}`, the queue's name.
    Queue(String),
    /// `{queue_url.<name>}`, the queue's URL.
    QueueUrl(String),
    /// `{key.<name>}`, the key's alias, `alias/<name>`.
    Key(String),
}

impl Placeholder {
    /// Returns the placeholder that `inside`, the text between the braces,
    /// names, or `None`.
    fn parse(inside: &str) -> Option<Self> {
        match inside {
            "endpoint" => return Some(Self::Endpoint),
            "port" => return Some(Self::Port),
            "host_port" => return Some(Self::HostPort),
            "url" => return Some(Self::Url),
            _ => {}
        }
        let (kind, name) = inside.split_once('.')?;
        if name.is_empty() {
            return None;
        }
        let name = name.to_owned();
        Some(match kind {
            "table" => Self::Table(name),
            "bucket" => Self::Bucket(name),
            "queue" => Self::Queue(name),
            "queue_url" => Self::QueueUrl(name),
            "key" => Self::Key(name),
            _ => return None,
        })
    }

    /// Returns the placeholder as a manifest writes it, such as
    /// `{table.inbox}`.
    #[must_use]
    pub fn text(&self) -> String {
        match self {
            Self::Endpoint => "{endpoint}".to_owned(),
            Self::Port => "{port}".to_owned(),
            Self::HostPort => "{host_port}".to_owned(),
            Self::Url => "{url}".to_owned(),
            Self::Table(name) => format!("{{table.{name}}}"),
            Self::Bucket(name) => format!("{{bucket.{name}}}"),
            Self::Queue(name) => format!("{{queue.{name}}}"),
            Self::QueueUrl(name) => format!("{{queue_url.{name}}}"),
            Self::Key(name) => format!("{{key.{name}}}"),
        }
    }

    /// Returns the value of the placeholder with the backend's host port
    /// `port`, or with `<port>` in its place when it is `None`, and with
    /// `url` for `{url}`, or `<url>` when it is `None`.
    fn render(&self, port: Option<u16>, url: Option<&str>) -> String {
        let port = port.map_or_else(|| "<port>".to_owned(), |port| port.to_string());
        match self {
            Self::Url => url.unwrap_or("<url>").to_owned(),
            Self::Endpoint => format!("http://{HOST}:{port}"),
            Self::Port => port,
            Self::HostPort => format!("{HOST}:{port}"),
            Self::Table(name) | Self::Bucket(name) | Self::Queue(name) => name.clone(),
            Self::QueueUrl(name) => format!("http://{HOST}:{port}/queue/{REGION}/{ACCOUNT}/{name}"),
            Self::Key(name) => format!("alias/{name}"),
        }
    }
}

/// The value of a service's `env` variable: literal text and
/// placeholders. A literal brace is written `{{` or `}}`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServiceValue {
    /// The value's literal text and placeholders, in order.
    parts: Vec<ValuePart>,
}

/// One part of a [`ServiceValue`].
#[derive(Clone, Debug, PartialEq, Eq)]
enum ValuePart {
    /// Literal text, with each doubled brace read as one brace.
    Text(String),
    /// A placeholder.
    Placeholder(Placeholder),
}

impl ServiceValue {
    /// Reads `text`, or returns the text of the first brace that is
    /// neither doubled nor part of a placeholder.
    ///
    /// # Errors
    ///
    /// Returns the text from the bad brace to the end of `text`.
    pub fn parse(text: &str) -> Result<Self, String> {
        let parts = braces::split(text, Placeholder::parse)
            .map_err(|BadBrace(bad)| bad.to_owned())?
            .into_iter()
            .map(|piece| match piece {
                Piece::Text(literal) => ValuePart::Text(literal),
                Piece::Placeholder(placeholder) => ValuePart::Placeholder(placeholder),
            })
            .collect();
        Ok(Self { parts })
    }

    /// Returns the placeholders of the value, in order.
    pub fn placeholders(&self) -> impl Iterator<Item = &Placeholder> {
        self.parts.iter().filter_map(|part| match part {
            ValuePart::Placeholder(placeholder) => Some(placeholder),
            ValuePart::Text(_) => None,
        })
    }

    /// Returns the value with each placeholder replaced, for the backend's
    /// host port `port`, or with `<port>` in its place when it is `None`.
    #[must_use]
    pub fn render(&self, port: Option<u16>) -> String {
        self.render_with(port, None)
    }

    /// Returns the value that [`ServiceValue::render`] returns, with `url`
    /// for `{url}`.
    #[must_use]
    pub fn render_with(&self, port: Option<u16>, url: Option<&str>) -> String {
        self.parts
            .iter()
            .map(|part| match part {
                ValuePart::Text(text) => text.clone(),
                ValuePart::Placeholder(placeholder) => placeholder.render(port, url),
            })
            .collect()
    }
}

/// Returns the variables of a process that needs `needed`, each service
/// by name, which logs in with `login`, with the backends' host ports in
/// `ports` by port name: the [`COMMON_VARIABLES`] and the endpoint variable
/// of each AWS kind, each service's own `env`, and libpq's variables for one
/// postgres service. A backend whose port `ports` lacks renders as
/// `<port>`.
#[must_use]
pub(crate) fn variables<'a>(
    needed: impl IntoIterator<Item = (&'a String, &'a Service)>,
    ports: &BTreeMap<String, u16>,
    login: &Login,
) -> BTreeMap<String, String> {
    let needed: Vec<(&String, &Service)> = needed.into_iter().collect();
    let aws = needed
        .iter()
        .any(|(_, service)| service.kind.family() == Family::Aws);
    let common = COMMON_VARIABLES.iter().filter(|_| aws);
    let mut variables: BTreeMap<String, String> = common
        .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
        .collect();
    for (name, service) in &needed {
        let port = ports.get(service.kind.port()).copied();
        if let Some(endpoint) = service.kind.endpoint_variable() {
            variables.insert(
                endpoint.to_owned(),
                Placeholder::Endpoint.render(port, None),
            );
        }
        let url = native::url(name, service, port, login);
        variables.extend(service.rendered_env(port, url.as_deref()));
    }
    variables.extend(native::connection_variables(&needed, ports, login));
    variables
}

/// Returns the ledger ports that `services` are served on, once each, in
/// the order of their kinds in [`ServiceKind::ALL`].
pub(crate) fn ports<'a>(services: impl IntoIterator<Item = &'a Service>) -> Vec<&'static str> {
    let kinds: BTreeSet<ServiceKind> = services.into_iter().map(|service| service.kind).collect();
    let mut ports: Vec<&'static str> = Vec::new();
    for kind in kinds {
        if !ports.contains(&kind.port()) {
            ports.push(kind.port());
        }
    }
    ports
}

/// Returns the backends that `services` need, in order.
pub(crate) fn backends<'a>(services: impl IntoIterator<Item = &'a Service>) -> BTreeSet<Backend> {
    services
        .into_iter()
        .map(|service| service.kind.backend())
        .collect()
}

/// Returns LocalStack's `SERVICES`, the kinds of `services` that it
/// serves, joined with commas in the order of [`ServiceKind::ALL`].
pub(crate) fn localstack_services<'a>(services: impl IntoIterator<Item = &'a Service>) -> String {
    let kinds: BTreeSet<ServiceKind> = services
        .into_iter()
        .map(|service| service.kind)
        .filter(|kind| kind.backend() == Backend::Aws)
        .collect();
    kinds
        .iter()
        .map(|kind| kind.as_str())
        .collect::<Vec<_>>()
        .join(",")
}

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
        // Each service's `{url}` names its own database.
        let (port, url) = (service.kind.port(), format!("<url of {name}>"));
        for (variable, value) in &service.env {
            let rendered = format!("{port} {}", value.render_with(None, Some(&url)));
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
