//! The keys of the config file, as its JSON Schema holds them.
//! [`super::parse`] reads the file by hand, so [`Keys`] only mirrors its
//! keys, and a test compares the two. Each field's doc comment is the key's
//! description in the schema: it states the rule that the parser enforces
//! and the schema cannot.

use std::borrow::Cow;

use multiverse::file_schema;
use schemars::{JsonSchema, Schema, SchemaGenerator};

use super::values::{HIGHEST_PORT, LOWEST_PORT};

/// The file `config.toml`, whose JSON Schema this type gives.
pub(crate) struct ConfigFile;

impl JsonSchema for ConfigFile {
    fn inline_schema() -> bool {
        true
    }

    fn schema_name() -> Cow<'static, str> {
        "ConfigFile".into()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        file_schema::<Keys>()
    }
}

/// The keys of the file, each optional.
#[derive(JsonSchema)]
#[schemars(deny_unknown_fields)]
#[expect(dead_code, reason = "only the JSON Schema reads the fields")]
struct Keys {
    /// The directory that holds the workspaces: an absolute path, or one that
    /// starts with "~/". The variable MXV_ROOT wins over it. The default is
    /// "$XDG_DATA_HOME/mxv/workspaces", where XDG_DATA_HOME is
    /// "~/.local/share" when it is not set.
    root: Option<String>,
    /// The first and the last host port that `mxv up` gives to workspaces,
    /// the first no greater than the last. The default is [20000, 29999].
    #[schemars(inner(range(min = LOWEST_PORT, max = HIGHEST_PORT)))]
    ports_range: Option<[u16; 2]>,
    /// Globs of paths that a build makes again, such as "coverage/", which
    /// mxv may delete in every workspace when git ignores them. Each is
    /// relative to the repository, without '..' or ".git".
    disposable: Option<Vec<String>>,
    /// Globs of the ignored directories that `mxv new` clones from the
    /// repository. It replaces the default, ["node_modules/"]. Each is
    /// relative to the repository, ends with '/', has no '..' and no
    /// wildcard in its last name, and is not named `target`.
    clone_on_new: Option<Vec<String>>,
    /// How long a checkout goes unmodified before `mxv clean` cleans it: a
    /// whole number and w, d, h, m or s, such as "7d", the default.
    clean_idle: Option<String>,
    /// The size that `mxv clean --over-limit` keeps all disposable
    /// directories under: a whole number and B, KiB, MiB, GiB, TiB, KB, MB,
    /// GB or TB, such as "50GiB". It has no default.
    max_disposable: Option<String>,
    /// How long a workspace goes unmodified before `mxv clean --all` archives
    /// it, in the form of `clean_idle`. The default is "14d", and "0" turns it
    /// off.
    archive_idle: Option<String>,
    /// The age from which `mxv clean --expire` deletes a finished archive for
    /// good, in the form of `clean_idle`. The default is "30d", and "0" turns
    /// expiry off.
    retain: Option<String>,
    /// How long a running workspace goes unused before `mxv reclaim` may stop
    /// it, in the form of `clean_idle`. The default is "2h".
    stop_idle: Option<String>,
    /// The largest uncommitted file that `mxv archive` keeps, in the form of
    /// `max_disposable`. A larger one refuses the archive. The default is
    /// "100MiB".
    archive_max_file: Option<String>,
    /// The loopback address and port where the proxy serves HTTP. The default
    /// is "127.0.0.1:80".
    proxy_http: Option<String>,
    /// The loopback address and port where the proxy serves HTTPS, not the
    /// one of `proxy_http`. The default is "127.0.0.1:443".
    proxy_https: Option<String>,
    /// The `caddy` program: an absolute path, or one that starts with "~/".
    /// The default is the first `caddy` on PATH.
    caddy: Option<String>,
}
