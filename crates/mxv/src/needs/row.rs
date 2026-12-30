//! The rows of `mxv needs`: a checkout with its needs, what it provides and
//! its warnings.

use crumbkit::{Children, Row};
use multiverse::in_quotes;
use schemars::JsonSchema;
use serde::Serialize;

use super::or_none::or_none;

/// One checkout, as `needs` prints it.
#[derive(Debug, Serialize, JsonSchema)]
pub(crate) struct NeedsRow {
    /// The directory as --repo gave it, made absolute.
    pub(super) dir: String,
    /// The checkout's origin key, such as `github.com/acme/harness`: the
    /// host and path of its `origin` remote, with no scheme, user name,
    /// password or `.git`.
    pub(super) origin: String,
    /// Each `[needs.<name>]` table of the checkout's `mxv.toml`, in name
    /// order.
    #[serde(serialize_with = "or_none")]
    pub(super) needs: Vec<NeedRow>,
    /// Each port, route, unit and socket that a need's `from` can name in
    /// this checkout.
    #[serde(serialize_with = "or_none")]
    pub(super) provides: Vec<ProvideRow>,
    /// Each `[needs.*]` or `[provides.*]` table that the parser refused,
    /// each top-level table that mxv ignores although its name is close to
    /// one of mxv's own, the checkout's own `[deployed.*]` tables, which mxv
    /// ignores, and each mistake that mxv accepts, such as a `[workspace]`
    /// table that `mxv new --from` refuses, in the order of their lines.
    pub(super) warnings: Vec<WarningRow>,
}

/// One need of a checkout.
#[derive(Debug, Serialize, JsonSchema)]
pub(crate) struct NeedRow {
    /// The need's table name.
    pub(crate) name: String,
    /// The origin key of the repository that provides the need, or absent
    /// when a contract names the provider.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) repo: Option<String>,
    /// The contract that names the provider, or absent when a repository
    /// does.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) contract: Option<String>,
    /// The port, route, unit or socket of the provider that the need uses.
    pub(crate) from: String,
    /// The file of the table, relative to the checkout.
    pub(super) file: String,
    /// The line, counted from 1, of the table's name.
    pub(super) line: usize,
    /// Each provided variable of the starmap files of the checkout's
    /// processes whose bind names the need.
    pub(super) variables: Vec<VariableRow>,
}

/// A provided variable whose bind names a need.
#[derive(Debug, Serialize, JsonSchema)]
pub(super) struct VariableRow {
    /// The variable.
    pub(super) name: String,
    /// The process whose starmap file declares the variable.
    pub(super) unit: String,
    /// The starmap file, relative to the checkout.
    pub(super) file: String,
    /// Whether the starmap file requires the variable in local mode.
    pub(super) required: bool,
}

/// What a need's `from` can name.
#[derive(Clone, Copy, Debug, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum ProvideKind {
    /// A named port of the manifest.
    Port,
    /// A port that the proxy serves at a stable host name.
    Route,
    /// A process or container.
    Unit,
    /// A socket of a `[provides.<name>]` table.
    Socket,
}

/// One thing that a need's `from` can name in a checkout.
#[derive(Debug, Serialize, JsonSchema)]
pub(super) struct ProvideRow {
    /// The port's, route's, unit's or socket's name.
    pub(super) name: String,
    /// What it is.
    pub(super) kind: ProvideKind,
    /// The unit that listens on the port or route, is the unit, or serves
    /// the socket, or absent for a port that no unit listens on.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) unit: Option<String>,
    /// For a socket only: its path, relative to the checkout.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) path: Option<String>,
    /// For a socket only: the file of its table, relative to the checkout.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) file: Option<String>,
    /// For a socket only: the line, counted from 1, of its table's name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) line: Option<usize>,
}

/// A table that the parser refused or that mxv ignores, or a mistake that
/// mxv accepts.
#[derive(Clone, Debug, Serialize, JsonSchema)]
pub(crate) struct WarningRow {
    /// Why mxv warns, such as `mxv::needs::service_keys`,
    /// `mxv::manifest::ignored_table` or `mxv::manifest::unserved_route`.
    pub(crate) code: String,
    /// The file that holds it, relative to the checkout.
    pub(crate) file: String,
    /// The line, counted from 1, of the table's name or of the mistake, or
    /// null when it has none.
    pub(crate) line: Option<usize>,
    /// What is wrong and how to fix it, in a sentence.
    pub(crate) message: String,
}

impl WarningRow {
    /// Returns the warning as one line that names its file, line and
    /// code, such as `mxv.toml:30: mxv::needs::moved: ...`.
    pub(crate) fn line_text(&self) -> String {
        let place = self.line.map_or_else(
            || in_quotes(&self.file),
            |line| format!("{}:{line}", in_quotes(&self.file)),
        );
        format!("{place}: {}: {}", self.code, self.message)
    }
}

impl NeedsRow {
    /// Returns one line for each warning, which starts with `warning:`
    /// and names the file and line.
    pub(super) fn child_lines(&self) -> Vec<String> {
        self.warnings
            .iter()
            .map(|warning| format!("warning: {}", warning.line_text()))
            .collect()
    }
}

impl Row for NeedsRow {
    const COLUMNS: &'static [&'static str] = &["dir", "origin", "needs", "provides"];
    const CHILDREN: Option<Children<Self>> = Some(
        Children::field("warnings").lines(Self::child_lines).help(
            "one indented line under a checkout for each table of its mxv.toml that the parser refused or that mxv ignores and for each mistake that mxv accepts, which starts with `warning:` and names the file, line and code.",
        ),
    );
    // A person copies the directory into the next command.
    const UNCUT_COLUMNS: &'static [&'static str] = &["dir"];
}
