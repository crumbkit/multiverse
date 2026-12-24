//! The keys of a `[needs.<name>]` and a `[provides.<name>]` table, as the
//! JSON Schema of `mxv.toml` holds them. [`super::parse`] reads both tables
//! by hand, so these types only mirror its keys, and a test compares the
//! two. Each field's doc comment is the key's description in the schema.

use schemars::JsonSchema;

/// One `[needs.<name>]` table.
#[derive(JsonSchema)]
#[schemars(deny_unknown_fields)]
#[expect(dead_code, reason = "only the JSON Schema reads the fields")]
pub(crate) struct NeedTable {
    /// The origin of the repository that provides it, such as
    /// "github.com/acme/dispatcher", without a user name, password or query.
    /// A need has this or `contract`, not both.
    #[schemars(default)]
    repo: String,
    /// The contract that it needs in place of a named repository: 1 to 64
    /// letters, digits, '.', '-' and '_'.
    #[schemars(default)]
    contract: String,
    /// The port, route, process, container or `provides` name of the
    /// provider that it uses, under the name rule of `needs`.
    from: String,
}

/// One `[provides.<name>]` table.
#[derive(JsonSchema)]
#[schemars(deny_unknown_fields)]
#[expect(dead_code, reason = "only the JSON Schema reads the fields")]
pub(crate) struct ProvideTable {
    /// The kind, which is "socket".
    kind: String,
    /// The name of the process or container of this file that serves it.
    unit: String,
    /// The socket's path, relative to the repository and inside it: 1 to 104
    /// letters, digits, '.', '-', '_' and '/'.
    path: String,
}
