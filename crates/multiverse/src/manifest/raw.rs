//! The manifest as TOML holds it, before [`Manifest::parse`] checks its
//! values, and the JSON Schema of the file.
//!
//! The schema is derived from the types that the parser reads, so a key
//! that one has, the other has too. The parser reads `[needs.*]` and
//! `[provides.*]` by hand, and [`crate::needs::NeedTable`] and
//! [`crate::needs::ProvideTable`] mirror their keys. Each field's doc
//! comment is the key's description in the schema, so it is written for the
//! person or agent who writes an `mxv.toml`: it states the rule that the
//! parser enforces and the schema cannot.
//!
//! [`Manifest::parse`]: super::Manifest::parse

use std::borrow::Cow;
use std::collections::BTreeMap;

use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::Deserialize;
use serde::de::IgnoredAny;
use toml::Spanned;

use super::secret_source::RawSecret;
use super::top_level::RENAMED_TABLES;
use super::{MANIFEST_VERSION, MOST_READY_SECONDS, deployed, services, workspace_table};
use crate::file_schema::file_schema;
use crate::needs::{NeedTable, ProvideTable};

mod task;
#[cfg(test)]
pub(crate) mod tests;

pub(super) use task::RawTask;

/// The file `mxv.toml`, whose JSON Schema this type gives.
///
/// It accepts each file that [`Manifest::parse`] accepts with no warning,
/// and refuses each key that it refuses. The parser alone checks the other
/// value rules, which the schema's descriptions state.
///
/// [`Manifest::parse`]: super::Manifest::parse
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub struct ManifestFile;

impl JsonSchema for ManifestFile {
    fn inline_schema() -> bool {
        true
    }

    fn schema_name() -> Cow<'static, str> {
        "ManifestFile".into()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        let mut schema = file_schema::<RawManifest>();
        // `check_top_level` leaves the tables of other tools alone, and
        // refuses any other key that it does not know.
        schema.insert(
            "additionalProperties".to_owned(),
            serde_json::json!({
                "description": "A table of another tool, which mxv ignores.",
                "type": ["object", "array"],
                "items": {"type": "object"},
                "minItems": 1,
            }),
        );
        let refused: Vec<&str> = std::iter::once("permissions")
            .chain(RENAMED_TABLES.iter().copied())
            .collect();
        schema.insert(
            "propertyNames".to_owned(),
            serde_json::json!({"not": {"enum": refused}}),
        );
        schema
    }
}

/// The schema of a key that the parser knows only to refuse it with a
/// sentence that says why.
struct Refused;

impl JsonSchema for Refused {
    fn inline_schema() -> bool {
        true
    }

    fn schema_name() -> Cow<'static, str> {
        "Refused".into()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({"not": {}})
    }
}

/// The manifest as TOML holds it, with the spans that errors cite. It
/// declares no `deny_unknown_fields`, because another tool's top-level
/// table may share the file; `check_top_level` refuses every other
/// unknown top-level key.
#[derive(Deserialize, JsonSchema)]
pub(super) struct RawManifest {
    /// The version of this format, which is 1.
    #[schemars(with = "Option<u64>", range(min = 1, max = MANIFEST_VERSION))]
    pub(super) version: Option<Spanned<u64>>,
    /// The names of the app's ports, such as "api". mxv gives each name a
    /// free host port in each workspace. A name is 1 to 64 letters, digits,
    /// '-' and '_', starts with a letter or digit and not with "mxv-", and
    /// stands once.
    #[serde(default)]
    #[schemars(with = "Vec<String>")]
    pub(super) ports: Vec<Spanned<String>>,
    /// The names in `ports` that the proxy serves over HTTP at
    /// `<port>.<workspace>.mxv.localhost`. Two names may not differ only in
    /// case or in '-' for '_'.
    #[serde(default)]
    #[schemars(with = "Vec<String>")]
    pub(super) routes: Vec<Spanned<String>>,
    /// The programs that `mxv up` runs on the host, by name. A name is 1 to
    /// 64 lowercase letters, digits, '-' and '_', starts with a letter or
    /// digit and not with "mxv-", and no container has it.
    #[serde(default)]
    #[schemars(with = "BTreeMap<String, RawProcess>")]
    pub(super) processes: BTreeMap<Spanned<String>, RawProcess>,
    /// The containers that `mxv up` runs with docker, by name, under the
    /// name rule of `processes`.
    #[serde(default)]
    #[schemars(with = "BTreeMap<String, RawContainer>")]
    pub(super) containers: BTreeMap<Spanned<String>, RawContainer>,
    /// Globs of directories that a build makes again, such as
    /// "web/test-results/", which mxv may delete when git ignores them. Each
    /// is relative to the repository, ends with '/', and has no '..' and no
    /// wildcard in its last name.
    #[serde(default)]
    #[schemars(with = "Vec<String>")]
    pub(super) disposable: Vec<Spanned<String>>,
    /// Globs of ignored directories that `mxv new` clones from the
    /// repository, beside the ones of config.toml, under the rule of
    /// `disposable`. None is named `target`.
    #[serde(default)]
    #[schemars(with = "Vec<String>")]
    pub(super) clone_on_new: Vec<Spanned<String>>,
    /// The local services that mxv runs for processes and tasks, by name. A
    /// process or task gets one by naming it in its `needs`. A name is 1 to
    /// 64 letters, digits, '-' and '_', and starts with a letter or digit. A
    /// postgres service has at most 56, and is not named postgres, template0
    /// or template1.
    #[serde(default)]
    #[schemars(with = "BTreeMap<String, services::RawService>")]
    pub(super) service: BTreeMap<Spanned<String>, services::RawService>,
    /// The commands that `mxv run <name>` runs, such as a test suite, by
    /// name, under the name rule of `service`. `mxv up` runs none.
    #[serde(default)]
    #[schemars(with = "BTreeMap<String, RawTask>")]
    pub(super) tasks: BTreeMap<Spanned<String>, RawTask>,
    /// The credentials that the work needs, by name, under the name rule of
    /// `service`. A table holds no secret value. It has `check` and
    /// `sign_in`, or it has `source` and is named after the variable that
    /// receives the secret. A process receives it only when its starmap.toml
    /// declares that variable with `source = "secret"`, and a task only when
    /// its `secrets` lists the variable too.
    #[serde(default)]
    #[schemars(with = "BTreeMap<String, RawSecret>")]
    pub(super) secrets: BTreeMap<Spanned<String>, RawSecret>,
    /// Reserved. mxv refuses it.
    #[serde(default)]
    #[schemars(with = "Refused")]
    pub(super) actions: Option<Spanned<IgnoredAny>>,
    /// What the app uses from other repositories, by name. A local database
    /// or queue is a `service`. A name is 1 to 64 lowercase letters, digits,
    /// '-' and '_'. The process's starmap.toml names the need and the
    /// variable that receives it.
    #[serde(default)]
    #[schemars(with = "BTreeMap<String, NeedTable>")]
    #[expect(
        dead_code,
        reason = "crate::needs reads the table, and the field gives the schema its key"
    )]
    needs: Option<IgnoredAny>,
    /// The sockets that the app serves to other repositories, by name, under
    /// the name rule of `needs`. Ports and routes need no entry.
    #[serde(default)]
    #[schemars(with = "BTreeMap<String, ProvideTable>")]
    #[expect(
        dead_code,
        reason = "crate::needs reads the table, and the field gives the schema its key"
    )]
    provides: Option<IgnoredAny>,
    /// Providers that the workspace reaches at a URL and has no checkout of,
    /// by checkout folder. Only a workspace's own manifest may set it; mxv
    /// ignores it in a repository's file.
    #[serde(default)]
    #[schemars(with = "BTreeMap<String, deployed::RawDeployed>")]
    pub(super) deployed: BTreeMap<Spanned<String>, deployed::RawDeployed>,
    /// The repositories that `mxv new --from` checks out beside this one. It
    /// reads the table of this file as the origin's default branch holds it,
    /// and every other command goes on without the table. The table gives
    /// the repositories no trust.
    #[serde(default)]
    #[schemars(with = "Option<workspace_table::RawWorkspace>")]
    #[expect(
        dead_code,
        reason = "crate::manifest::workspace_table reads the table, and the field gives the schema its key"
    )]
    workspace: Option<IgnoredAny>,
}

/// One process as TOML holds it.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct RawProcess {
    /// The program and its arguments, one string each. No shell reads them,
    /// so "$PORT" is not replaced, and neither is `{port.<name>}`. mxv warns
    /// about both.
    #[schemars(with = "Vec<String>", length(min = 1))]
    pub(super) argv: Spanned<Vec<String>>,
    /// The command that `mxv up` and `mxv restart` run first to build the
    /// process, in the form of `argv`.
    #[schemars(with = "Option<Vec<String>>", length(min = 1))]
    pub(super) build: Option<Spanned<Vec<String>>>,
    /// Whether its `build` waits for a place from deadband, the machine's
    /// job limiter. The default is true. `false` needs a `build`, and is for
    /// a check or an install that compiles nothing.
    #[schemars(with = "Option<bool>")]
    pub(super) gate: Option<Spanned<bool>>,
    /// The directory that it starts in, relative to the repository and
    /// inside it. The default is the repository's root.
    #[schemars(with = "Option<String>")]
    pub(super) cwd: Option<Spanned<String>>,
    /// Variables that it receives. `{port.<name>}` in a value is the host
    /// port of a name in `ports`, and a literal brace is written twice, `{{`
    /// or `}}`. It may not set PATH, HOME or a variable that starts with LD_
    /// or DYLD_, and with `needs`, no variable that starts with AWS_ or that
    /// a service sets, nor with a postgres service one that starts with PG.
    /// It may set AWS_REGION when it needs no dynamodb, s3, sqs, kms, ses
    /// or sts service.
    #[serde(default)]
    #[schemars(with = "BTreeMap<String, String>")]
    pub(super) env: BTreeMap<Spanned<String>, Spanned<String>>,
    /// Variables that each receive a host port, such as `PORT = "api"`: the
    /// key is the variable, and the value is a name in the top-level
    /// `ports`. `env` may not set the same variable.
    #[serde(default)]
    #[schemars(with = "BTreeMap<String, String>")]
    pub(super) ports: BTreeMap<Spanned<String>, Spanned<String>>,
    /// The name in the top-level `ports` that it listens on. It must also
    /// receive that port, through its `ports` or an `env` value. One unit at
    /// most listens on a port.
    #[schemars(with = "Option<String>")]
    pub(super) listen: Option<Spanned<String>>,
    /// When the process counts as ready. The default is when its `listen`
    /// port accepts a connection, or, without `listen`, once it has run for
    /// half a second.
    #[schemars(with = "Option<RawReady>")]
    pub(super) ready: Option<Spanned<RawReady>>,
    /// The processes and containers that must be ready before it starts. In
    /// a workspace of several checkouts, `<checkout>/<name>` names one of
    /// another checkout. No cycle.
    #[serde(default)]
    #[schemars(with = "Vec<String>")]
    pub(super) depends_on: Vec<Spanned<String>>,
    /// The names in `service` that it uses, each once. `mxv up` starts them
    /// first and gives it their variables. Two of them may not set one
    /// variable to different values, such as DATABASE_URL.
    #[serde(default)]
    #[schemars(with = "Vec<String>")]
    pub(super) needs: Vec<Spanned<String>>,
    /// Runs the process in a sandbox that allows only this. Without the
    /// table it runs with no sandbox. A person must grant it before the
    /// process starts.
    #[schemars(with = "Option<RawPermissions>")]
    pub(super) permissions: Option<Spanned<RawPermissions>>,
    /// More host names for its route, such as "local.app.example.com": lower
    /// case DNS names, not localhost, not an IP address and not below
    /// mxv.localhost. Its `listen` port must be in `routes`.
    #[serde(default)]
    #[schemars(with = "Vec<String>")]
    pub(super) hosts: Vec<Spanned<String>>,
    /// The starmap file that declares the variables that it reads, relative
    /// to the repository whatever `cwd` is. The file must exist. The default
    /// is starmap.toml in `cwd`, when there is one.
    #[schemars(with = "Option<String>")]
    pub(super) starmap: Option<Spanned<String>>,
    /// Whether it runs to its end, such as a migration. It is ready when it
    /// exits with status 0. It must exit within 60 seconds, or mxv stops it
    /// and `mxv up` fails, and no key changes that limit. It takes no
    /// `listen`, `hosts` or `ready`. The default is false.
    #[schemars(with = "Option<bool>")]
    pub(super) oneshot: Option<Spanned<bool>>,
}

/// The permissions of a process as TOML holds them. A key that is not one
/// of these, such as phase's `secrets`, fails as unknown.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct RawPermissions {
    /// The paths that it may write: "$STATE", its own state directory, or a
    /// path inside the repository and relative to it, such as "target". Not
    /// the repository itself and not .git.
    #[serde(default)]
    #[schemars(with = "Vec<String>")]
    pub(super) write: Vec<Spanned<String>>,
    /// The names in the top-level `ports` that it may listen on, each one
    /// that it receives and no other unit listens on or publishes. It must
    /// hold the process's own `listen`.
    #[serde(default)]
    #[schemars(with = "Vec<String>")]
    pub(super) listen: Vec<Spanned<String>>,
    /// The processes and containers that it may connect to, each also in its
    /// `depends_on`. It also reaches the services in its `needs`, which do
    /// not stand here, and no other host.
    #[serde(default)]
    #[schemars(with = "Vec<String>")]
    pub(super) connect: Vec<Spanned<String>>,
}

/// One container as TOML holds it.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct RawContainer {
    /// The image, with a digest or a tag other than `latest`, such as
    /// "redis:7.4".
    #[schemars(with = "String")]
    pub(super) image: Spanned<String>,
    /// The arguments that replace the image's command, one string each.
    pub(super) command: Option<Vec<String>>,
    /// Variables that it receives, as they are written: a value takes no
    /// `{port.<name>}`.
    #[serde(default)]
    #[schemars(with = "BTreeMap<String, String>")]
    pub(super) env: BTreeMap<Spanned<String>, String>,
    /// The ports that it publishes, such as `6379 = "cache"`: the key is the
    /// port inside the container, from 1 to 65535, and the value is a name
    /// in the top-level `ports`.
    #[serde(default)]
    #[schemars(with = "BTreeMap<String, String>")]
    pub(super) ports: BTreeMap<Spanned<String>, Spanned<String>>,
    /// The named volumes that keep its data, such as `data = "/data"`: the
    /// key is a name of 1 to 64 letters, digits, '-' and '_', and the value
    /// is an absolute path in the container without ':' or ','.
    #[serde(default)]
    #[schemars(with = "BTreeMap<String, String>")]
    pub(super) volumes: BTreeMap<Spanned<String>, Spanned<String>>,
    /// The owner of its volumes: a numeric uid or uid:gid, such as
    /// "999:999", or "keep" to leave them as they are. It needs a volume. The
    /// default is the user that the container runs as.
    #[schemars(with = "Option<String>")]
    pub(super) owner: Option<Spanned<String>>,
    /// When the container counts as ready. It takes `port` and no `log`. The
    /// default is when the one port that it publishes accepts a connection,
    /// or, with none or several, once it has run for a short time.
    pub(super) ready: Option<RawReady>,
    /// As for a process.
    #[serde(default)]
    #[schemars(with = "Vec<String>")]
    pub(super) depends_on: Vec<Spanned<String>>,
    /// Only a process takes permissions. mxv refuses them here.
    #[serde(default)]
    #[schemars(with = "Refused")]
    pub(super) permissions: Option<Spanned<IgnoredAny>>,
    /// As for a process. Exactly one port that it publishes must be in
    /// `routes`.
    #[serde(default)]
    #[schemars(with = "Vec<String>")]
    pub(super) hosts: Vec<Spanned<String>>,
}

/// A readiness check as TOML holds it.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct RawReady {
    /// The name in the top-level `ports` that must accept a connection, one
    /// that the unit listens on, receives or publishes. The default is the
    /// one that it listens on or publishes. Not with `log`.
    #[schemars(with = "Option<String>")]
    pub(super) port: Option<Spanned<String>>,
    /// A regular expression that a line of its log must match. Not empty,
    /// and not with `port`.
    #[schemars(with = "Option<String>")]
    pub(super) log: Option<Spanned<String>>,
    /// How long to wait. The default is 60.
    #[schemars(with = "Option<u64>", range(min = 1, max = MOST_READY_SECONDS))]
    pub(super) timeout_seconds: Option<Spanned<u64>>,
}
