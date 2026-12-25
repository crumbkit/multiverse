//! The fields of `mxv/definition/v1`, the document that `mxv definition`
//! prints. Every list is in name order, except the words of a command.

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::Serialize;

use crate::needs::WarningRow;

/// The service definition of one checkout: what its repository needs,
/// provides and runs.
#[derive(Debug, Serialize, JsonSchema)]
pub(crate) struct Definition {
    /// The repository's origin key, such as `github.com/acme/app`, which
    /// names the service.
    pub(crate) service: String,
    /// The commit that the checkout has checked out, or null before its
    /// first commit.
    pub(crate) commit: Option<String>,
    /// Whether the checkout's working tree has changes or untracked files
    /// that the commit does not hold.
    pub(crate) dirty: bool,
    /// The units that `--unit` chose, or null for every unit.
    pub(crate) selection: Option<Vec<String>>,
    /// The starmap mode whose unset rule decided each variable's
    /// `required` field: `production` unless `--mode` chose `local`.
    pub(crate) mode: Mode,
    /// Each kind of service that the needs use.
    pub(crate) kinds_used: Vec<KindUsed>,
    /// Each service that mxv.toml declares under `[service.<name>]` and
    /// each need of another repository under `[needs.<name>]`, or with
    /// `--unit` only those that the chosen units use.
    pub(crate) needs: Vec<NeedEntry>,
    /// Each socket that mxv.toml declares under `[provides.<name>]`, or
    /// with `--unit` only those of the chosen units.
    pub(crate) provides: Vec<Provide>,
    /// Each process and container, or with `--unit` the chosen ones.
    pub(crate) units: Vec<UnitEntry>,
    /// Each task of `[tasks.<name>]`, or none with `--unit`.
    pub(crate) tasks: Vec<Task>,
    /// The needs that only tasks list, or none with `--unit`.
    pub(crate) checkout_needs: Vec<String>,
    /// Each table of mxv.toml that mxv ignores, such as a `[deployed.*]`
    /// table or a table whose name is close to one of mxv's own.
    pub(crate) warnings: Vec<WarningRow>,
    /// The SHA-256 digest of the canonical JSON (RFC 8785) of every other
    /// field except `commit`, `dirty` and `warnings`, as `sha256:` and
    /// lowercase hex. It covers `mode`, so the two modes give two digests.
    pub(crate) digest: String,
}

/// A starmap mode, whose unset rule decides whether a unit needs a
/// variable.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, JsonSchema, clap::ValueEnum)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Mode {
    /// The mode of a developer's machine.
    Local,
    /// The mode of a deployed service.
    #[default]
    Production,
}

impl Mode {
    /// Returns the starmap mode of the same name.
    pub(crate) const fn starmap(self) -> multiverse::unit_variables::Mode {
        match self {
            Self::Local => multiverse::unit_variables::Mode::Local,
            Self::Production => multiverse::unit_variables::Mode::Production,
        }
    }

    /// Returns the mode's name, as the document writes it.
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Production => "production",
        }
    }
}

/// A kind of service that the definition uses.
#[derive(Debug, Serialize, JsonSchema)]
pub(crate) struct KindUsed {
    /// The kind, such as `mxv/postgres`.
    pub(crate) kind: String,
    /// The kind's version, `1.0` for each kind built into mxv.
    pub(crate) version: String,
    /// The digest of the kind's own definition, null for a kind built into
    /// mxv.
    pub(crate) digest: Option<String>,
}

/// A service or a need of another repository.
#[derive(Debug, Serialize, JsonSchema)]
#[serde(untagged)]
pub(crate) enum NeedEntry {
    /// A `[service.<name>]` table.
    Service(ServiceNeed),
    /// A `[needs.<name>]` table.
    Repo(RepoNeed),
}

impl NeedEntry {
    /// Returns the need's name.
    pub(crate) fn name(&self) -> &str {
        match self {
            Self::Service(service) => &service.name,
            Self::Repo(need) => &need.name,
        }
    }
}

/// A `[service.<name>]` table.
#[derive(Debug, Serialize, JsonSchema)]
pub(crate) struct ServiceNeed {
    /// The service's name.
    pub(crate) name: String,
    /// The kind and its major version, such as `mxv/postgres@1`.
    pub(crate) kind: String,
    /// The tables, buckets, queues and keys that the service declares.
    pub(crate) params: Params,
}

/// A `[needs.<name>]` table, a need of another repository.
#[derive(Debug, Serialize, JsonSchema)]
pub(crate) struct RepoNeed {
    /// The need's name.
    pub(crate) name: String,
    /// The contract that names the provider, or null when a repository
    /// does.
    pub(crate) kind: Option<String>,
    /// The repository that provides the need, or null when a contract
    /// names it.
    pub(crate) provider: Option<Provider>,
    /// The port, route, unit or socket of the provider that the need uses.
    pub(crate) from: String,
}

/// The repository that provides a need.
#[derive(Debug, Serialize, JsonSchema)]
pub(crate) struct Provider {
    /// The provider's origin key, such as `github.com/acme/dispatcher`.
    pub(crate) repo: String,
}

/// The resources that a service declares. A kind without resources has
/// none of the fields.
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

/// A socket that a unit serves.
#[derive(Debug, Serialize, JsonSchema)]
pub(crate) struct Provide {
    /// The provide's name.
    pub(crate) name: String,
    /// What it is: `socket`.
    pub(crate) kind: SocketKind,
    /// The unit that serves it.
    pub(crate) unit: String,
    /// Its path, relative to the checkout.
    pub(crate) path: String,
    /// Whether only the units of one workspace can reach it: true for a
    /// socket.
    pub(crate) workspace_only: bool,
}

/// The kind of a provide.
#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SocketKind {
    /// A Unix socket.
    Socket,
}

/// A process or a container.
#[derive(Debug, Serialize, JsonSchema)]
#[serde(untagged)]
pub(crate) enum UnitEntry {
    /// A process, which runs a command on the host.
    Command(CommandUnit),
    /// A container, which runs an image.
    Image(ImageUnit),
}

/// The form of a process.
#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum CommandForm {
    /// A command on the host.
    Command,
}

/// The form of a container.
#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ImageForm {
    /// An image that docker runs.
    Image,
}

/// A process.
#[derive(Debug, Serialize, JsonSchema)]
pub(crate) struct CommandUnit {
    /// The unit's address, `<origin key>#<unit>`.
    pub(crate) address: String,
    /// `command`.
    pub(crate) form: CommandForm,
    /// The program and its arguments, as mxv.toml writes them.
    pub(crate) argv: Vec<String>,
    /// The command that builds the process, as mxv.toml writes it, or
    /// null.
    pub(crate) build: Option<Vec<String>>,
    /// The directory it starts in, relative to the checkout.
    pub(crate) cwd: String,
    /// The ports that the process receives or listens on.
    pub(crate) ports: Vec<String>,
    /// The port that the process listens on, or null.
    pub(crate) listen: Option<String>,
    /// The ports of the unit that the proxy serves at a stable host name.
    pub(crate) routes: Vec<String>,
    /// The check that tells mxv the unit is ready, or null.
    pub(crate) ready: Option<Ready>,
    /// The units that start, and are ready, before this one.
    pub(crate) depends_on: Vec<String>,
    /// The services that the unit lists and the needs that its starmap
    /// file's binds name.
    pub(crate) needs: Vec<String>,
    /// The unit's starmap file, or null.
    pub(crate) starmap: Option<Starmap>,
    /// The unit's variables.
    pub(crate) variables: Vec<Variable>,
}

/// A container.
#[derive(Debug, Serialize, JsonSchema)]
pub(crate) struct ImageUnit {
    /// The unit's address, `<origin key>#<unit>`.
    pub(crate) address: String,
    /// `image`.
    pub(crate) form: ImageForm,
    /// The image, as mxv.toml writes it.
    pub(crate) image: String,
    /// The arguments that replace the image's command, as mxv.toml writes
    /// them, or null.
    pub(crate) command: Option<Vec<String>>,
    /// The named volumes, each with the path it mounts at.
    pub(crate) volumes: BTreeMap<String, String>,
    /// The owner of each volume's root, as `uid`, `uid:gid` or `keep`, or
    /// null.
    pub(crate) owner: Option<String>,
    /// Each container port that is published as a named port, in the
    /// order of the container port.
    pub(crate) publishes: Vec<Publish>,
    /// The ports that the container publishes.
    pub(crate) ports: Vec<String>,
    /// The ports of the unit that the proxy serves at a stable host name.
    pub(crate) routes: Vec<String>,
    /// The check that tells mxv the unit is ready, or null.
    pub(crate) ready: Option<Ready>,
    /// The units that start, and are ready, before this one.
    pub(crate) depends_on: Vec<String>,
    /// The services that the unit lists and the needs that its starmap
    /// file's binds name.
    pub(crate) needs: Vec<String>,
    /// The unit's starmap file, or null.
    pub(crate) starmap: Option<Starmap>,
    /// The unit's variables.
    pub(crate) variables: Vec<Variable>,
}

/// A container port that is published as a named port.
#[derive(Debug, Serialize, JsonSchema)]
pub(crate) struct Publish {
    /// The TCP port inside the container.
    pub(crate) container: u16,
    /// The named port it is published on.
    pub(crate) port: String,
}

/// A readiness check.
#[derive(Debug, Serialize, JsonSchema)]
pub(crate) struct Ready {
    /// The port that accepts a connection once the unit is ready.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) port: Option<String>,
    /// The pattern of the log line that the unit writes once it is ready,
    /// as mxv.toml writes it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) log: Option<String>,
    /// How long mxv waits, in whole seconds.
    pub(crate) timeout_seconds: u32,
}

/// A starmap file.
#[derive(Debug, Serialize, JsonSchema)]
pub(crate) struct Starmap {
    /// The file, relative to the checkout.
    pub(crate) path: String,
    /// The SHA-256 digest of its bytes, as `sha256:` and lowercase hex.
    pub(crate) digest: String,
}

/// A variable of a unit, without its value.
#[derive(Debug, Serialize, JsonSchema)]
pub(crate) struct Variable {
    /// The variable's name.
    pub(crate) name: String,
    /// Whether the starmap file declares it as a secret or a generated
    /// value.
    pub(crate) secret: bool,
    /// Whether the unit needs it: whether the starmap file requires it in
    /// the definition's `mode`, or true for a variable that only mxv.toml
    /// names.
    pub(crate) required: bool,
    /// What feeds its value: `port:<port>`, `need:<need>.<output>`,
    /// `constant` or `environment`.
    pub(crate) fed_by: Vec<String>,
}

/// A task of `[tasks.<name>]`.
#[derive(Debug, Serialize, JsonSchema)]
pub(crate) struct Task {
    /// The task's name.
    pub(crate) name: String,
    /// The program and its arguments, as mxv.toml writes them.
    pub(crate) argv: Vec<String>,
    /// The directory it runs in, relative to the checkout.
    pub(crate) dir: String,
    /// The services whose variables it receives.
    pub(crate) needs: Vec<String>,
    /// The variables whose secrets it receives, when it lists any.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) secrets: Vec<String>,
    /// The starmap file that its `starmap` key names, relative to the checkout.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) starmap: Option<String>,
}

impl Task {
    /// Returns the task `task` of mxv.toml, named `name`.
    pub(crate) fn of(name: &str, task: &multiverse::Task) -> Self {
        Self {
            name: name.to_owned(),
            argv: task.argv.words().to_vec(),
            dir: task.dir.display().to_string(),
            needs: super::sorted(&task.needs),
            secrets: super::sorted(&task.secrets),
            starmap: task.starmap.as_ref().map(|file| file.display().to_string()),
        }
    }
}
