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
//! [service.outbound]
//! kind = "ses"
//!
//! [processes.worker]
//! argv = ["cargo", "run", "--bin", "worker"]
//! needs = ["store", "mail", "mail-queue", "keys", "outbound"]
//! ```
//!
//! Every dynamodb service of a workspace shares one in-memory DynamoDB,
//! which Dynoxide serves in the host app [`SERVICES_APP`], the backend
//! [`Backend::Services`]. Every s3, sqs, kms, ses and sts service shares
//! the host app `mxv-aws`, the backend [`Backend::Rustack`], which runs the
//! host's Floci, or its Rustack without one, on one port and needs no
//! container. Each kind listens on
//! one port of the workspace's port ledger, which [`ServiceKind::port`]
//! names. The host app [`PROVISION_APP`] creates the declared tables,
//! buckets, queues and keys, and on Floci the declared roles, once the
//! backends are ready. Each kind's facts, such as its backend, port and
//! family, are one row of the kind registry in `service/kind.rs`.
//!
//! A postgres service is one database of the workspace's cluster, which
//! the host's PostgreSQL serves in the host app [`POSTGRES_APP`]. A redis
//! service is one database index of the Redis or Valkey of the host app
//! [`REDIS_APP`], and every smtp service shares the one Mailpit inbox of
//! the host app [`SMTP_APP`], as the `native` module describes.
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

mod clash;
mod kind;
pub(crate) mod native;
mod value;

pub(crate) use clash::{check_bindings, check_resources};
pub use kind::{Backend, Family, ServiceKind};
pub(crate) use kind::{is_bucket_name, is_key_name, is_queue_name, is_role_name, is_table_name};
pub(crate) use native::Login;
pub use native::Urls;
pub use native::mysql::MYSQL_APP;
pub use native::postgres::POSTGRES_APP;
pub use native::postgres::collation::Collation;
pub use native::postgres::extension::Extension;
pub use native::redis::REDIS_APP;
pub use native::smtp::SMTP_APP;
pub use value::{Placeholder, ServiceValue};

#[cfg(test)]
mod tests;

/// The prefix of the names of mxv's own apps and ports. A manifest's
/// process, container or port may not start with it.
/// This is the value of mxv's profile, [`Host::mxv`](crate::Host::mxv);
/// another host's is [`Host::unit_prefix`](crate::Host::unit_prefix).
pub const RESERVED_PREFIX: &str = "mxv-";

/// The name of the host app that creates the declared tables, buckets, queues
/// and keys, and on Floci the declared roles.
pub const PROVISION_APP: &str = "mxv-provision";

/// The name of the host app that serves the dynamodb services in memory,
/// which runs mxv itself as `mxv phase services`.
pub const SERVICES_APP: &str = "mxv-services";

/// The line that [`SERVICES_APP`] writes to its log once it listens on
/// every port, which its readiness check waits for.
pub const SERVICES_READY: &str = "mxv-services ready";

/// The region that every process that needs a service receives.
pub const REGION: &str = "us-east-1";

/// The account id that Floci and Rustack give every resource, and that the ARN of a
/// declared role holds.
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
    (AWS_REGION, REGION),
    ("AWS_ACCESS_KEY_ID", "test"),
    ("AWS_SECRET_ACCESS_KEY", "test"),
    ("AWS_EC2_METADATA_DISABLED", "true"),
    ("AWS_ENDPOINT_URL", "http://127.0.0.1:9"),
    ("AWS_CONFIG_FILE", "/dev/null"),
    ("AWS_SHARED_CREDENTIALS_FILE", "/dev/null"),
];

/// The prefix of the AWS SDKs' variables. A process that needs a service
/// receives only the ones mxv sets, and its manifest may set none, except
/// `AWS_REGION` when no service that it needs is of an AWS kind.
pub const AWS_PREFIX: &str = "AWS_";

/// The variable that names the region of the AWS SDKs.
pub(crate) const AWS_REGION: &str = "AWS_REGION";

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
    /// The IAM roles of an sts service, by name, which the app assumes. On
    /// Floci `mxv-provision` creates each one. Rustack accepts any role, so
    /// there it creates none.
    pub roles: BTreeSet<String>,
    /// Whether the owner role of a postgres service may create databases
    /// in the workspace's cluster. It is `false` for every other kind.
    pub createdb: bool,
    /// The extensions that mxv creates in the database of a postgres
    /// service. It is empty for every other kind.
    pub extensions: BTreeSet<Extension>,
    /// The order in which the database of a postgres service sorts text, or
    /// `None` for the order of the bytes. It is `None` for every other kind.
    pub collation: Option<Collation>,
    /// The variables that each process that needs the service receives,
    /// whose values may name the service's endpoint and resources.
    pub env: BTreeMap<String, ServiceValue>,
}

impl Service {
    /// Returns an empty service of `kind`, with no resources, no `env`, no
    /// `extensions`, no `collation` and no `createdb`.
    #[must_use]
    pub const fn new(kind: ServiceKind) -> Self {
        Self {
            kind,
            tables: BTreeMap::new(),
            buckets: BTreeSet::new(),
            queues: BTreeMap::new(),
            keys: BTreeSet::new(),
            roles: BTreeSet::new(),
            createdb: false,
            extensions: BTreeSet::new(),
            collation: None,
            env: BTreeMap::new(),
        }
    }

    /// Reports whether the service declares the resource that
    /// `placeholder` names. `{port}` and `{host_port}` are declared by
    /// every service, `{endpoint}` by an AWS kind, `{url}` by a native
    /// kind and `{database}` by a postgres or mysql service.
    #[must_use]
    pub fn declares(&self, placeholder: &Placeholder) -> bool {
        let native = self.kind.family() == Family::Native;
        match placeholder {
            Placeholder::Port | Placeholder::HostPort => true,
            Placeholder::Endpoint => !native,
            Placeholder::Url => native,
            Placeholder::Database => {
                matches!(self.kind, ServiceKind::Postgres | ServiceKind::Mysql)
            }
            Placeholder::InboxUrl => self.kind == ServiceKind::Smtp,
            Placeholder::Table(name) => self.tables.contains_key(name),
            Placeholder::Bucket(name) => self.buckets.contains(name),
            Placeholder::Queue(name) | Placeholder::QueueUrl(name) => {
                self.queues.contains_key(name)
            }
            Placeholder::Key(name) => self.keys.contains(name),
            Placeholder::RoleArn(name) => self.roles.contains(name),
        }
    }

    /// Returns the variables of the service's `env`, each rendered with
    /// the host port `port` of its backend, or with `<port>` in its place
    /// when the workspace holds no port for the backend yet, and with
    /// `urls` for the native placeholders.
    #[must_use]
    pub fn rendered_env(&self, port: Option<u16>, urls: &Urls) -> BTreeMap<String, String> {
        self.env
            .iter()
            .map(|(variable, value)| (variable.clone(), value.render_with(port, urls)))
            .collect()
    }
}

/// Reports whether a process that needs `needed` receives the
/// [`COMMON_VARIABLES`], because one of the services is of an AWS kind.
pub(crate) fn gives_aws<'a>(needed: impl IntoIterator<Item = &'a Service>) -> bool {
    needed
        .into_iter()
        .any(|service| service.kind.family() == Family::Aws)
}

/// Returns the variables of a process that needs `needed`, each service
/// by name, of the workspace's `services`, which logs in with `login`, with
/// the backends' host ports in `ports` by port name: the
/// [`COMMON_VARIABLES`] and the endpoint variable of each AWS kind, each
/// service's own `env`, and libpq's variables for one postgres service. A
/// backend whose port `ports` lacks renders as `<port>`.
#[must_use]
pub(crate) fn variables<'a>(
    needed: impl IntoIterator<Item = (&'a String, &'a Service)>,
    services: &BTreeMap<String, Service>,
    ports: &BTreeMap<String, u16>,
    login: &Login,
) -> BTreeMap<String, String> {
    let needed: Vec<(&String, &Service)> = needed.into_iter().collect();
    let aws = gives_aws(needed.iter().map(|(_, service)| *service));
    let common = COMMON_VARIABLES.iter().filter(|_| aws);
    let mut variables: BTreeMap<String, String> = common
        .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
        .collect();
    for (name, service) in &needed {
        let port = ports.get(service.kind.port()).copied();
        for endpoint in service.kind.endpoint_variables() {
            variables.insert(
                (*endpoint).to_owned(),
                Placeholder::Endpoint.render(port, &Urls::default()),
            );
        }
        let urls = native::urls(name, service, services, ports, login);
        variables.extend(service.rendered_env(port, &urls));
    }
    variables.extend(native::connection_variables(&needed, ports, login));
    variables
}

/// Returns the ledger ports that `services` are served on, once each, in
/// the order of their kinds in [`ServiceKind::ALL`], each kind's HTTP port
/// after its port.
pub(crate) fn ports<'a>(services: impl IntoIterator<Item = &'a Service>) -> Vec<&'static str> {
    let kinds: BTreeSet<ServiceKind> = services.into_iter().map(|service| service.kind).collect();
    let mut ports: Vec<&'static str> = Vec::new();
    for port in kinds
        .into_iter()
        .flat_map(|kind| std::iter::once(kind.port()).chain(kind.http_port()))
    {
        if !ports.contains(&port) {
            ports.push(port);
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
