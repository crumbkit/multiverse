//! The result of `mxv show`.

use std::collections::BTreeMap;

use crumbkit::Row;
use multiverse::{DiskUsage, DisposableSource, Manifest, Workspace, in_quotes};
use schemars::JsonSchema;
use serde::Serialize;

use super::{PlacedRow, joined, stable_id};
use crate::environment::Root;
use crate::units::Size;

/// One workspace, the workspace root that the run used and its sizes, as
/// `show` prints it.
#[derive(Debug, Serialize, JsonSchema)]
pub(crate) struct ShowRow {
    /// The workspace and the root.
    #[serde(flatten)]
    placed: PlacedRow,
    /// The workspace's stable id: 32 lowercase hex digits that mxv mints
    /// when it creates the workspace and never changes. Null for a record
    /// that an mxv before stable ids wrote and no mxv has written since.
    id: Option<String>,
    /// The bytes that the workspace's directory takes on disk, with each
    /// file that has several hard links counted once and no symbolic link
    /// followed, or null when `--sizes` was not given.
    size: Option<Size>,
    /// The bytes that the workspace's disposable directories take on disk,
    /// such as `target/` and `node_modules/`, which `mxv clean` deletes, or
    /// null when `--sizes` was not given.
    disposable: Option<Size>,
    /// Each disposable path with its checkout and the bytes it takes.
    disposable_paths: Vec<DisposablePathRow>,
    /// Each path that the disposable set matches and that mxv keeps, with
    /// the reason, such as a directory that holds a `.git` entry.
    kept_paths: Vec<String>,
    /// Why a checkout's disposable set holds fewer globs than its
    /// `mxv.toml` declares, such as an invalid manifest, or why its paths
    /// wait for a confirmation, and each table of the manifest that mxv
    /// ignores although its name is close to one of mxv's own, and each
    /// mistake that mxv accepts, such as a route that no unit can serve, or
    /// null.
    warnings: Option<String>,
    /// Each service of the workspace's manifest, by name, with the
    /// variables that a process that needs it receives, such as
    /// `AWS_ENDPOINT_URL_DYNAMODB` for a local AWS service, libpq's
    /// `PGHOST` and `PGPASSWORD` for a postgres service, and the service's
    /// own `env`. A value holds `<port>` until the first `mxv up` gives the
    /// service's backend a host port. A local AWS service's access keys are
    /// the literal `test`. A postgres service's values show `<role>` in
    /// place of the role of the process and `<password>` in place of its
    /// password, which `mxv phase provision` sets on the role at each
    /// `mxv up`, after `mxv phase postgres` starts the server. A redis
    /// service's `{url}` ends in its database index. An smtp service also
    /// lists `{url}`, where a process sends mail, and `{inbox_url}`, where
    /// a person browses the workspace's inbox and a test reads its API.
    services: BTreeMap<String, BTreeMap<String, String>>,
}

/// A disposable path of a checkout and the bytes it takes, as `show
/// --full` prints it.
#[derive(Debug, Serialize, JsonSchema)]
pub(crate) struct DisposablePathRow {
    /// The checkout's name, such as `app`.
    checkout: String,
    /// The path relative to the checkout, such as `target/`.
    path: String,
    /// The bytes that the path takes on disk.
    bytes: Size,
    /// What made the path disposable: `built_in` for a name such as
    /// `target`, `config` for a glob of the config file, or `manifest` for
    /// a glob of the repository's own `mxv.toml` and nothing else.
    source: SourceRow,
}

/// What made a path disposable.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SourceRow {
    /// One of mxv's built-in directory names, such as `target`.
    BuiltIn,
    /// A glob of the person's config file.
    Config,
    /// A glob of the workspace manifest, which the person wrote for the
    /// workspace.
    Workspace,
    /// A glob of the repository's own `mxv.toml`, and nothing else.
    Manifest,
}

impl From<DisposableSource> for SourceRow {
    fn from(source: DisposableSource) -> Self {
        match source {
            DisposableSource::BuiltIn => Self::BuiltIn,
            DisposableSource::Config => Self::Config,
            DisposableSource::Workspace => Self::Workspace,
            // A source that a later library adds counts as the least
            // trusted one.
            DisposableSource::Manifest => Self::Manifest,
            _ => Self::Manifest,
        }
    }
}

impl Row for ShowRow {
    const COLUMNS: &'static [&'static str] = &[
        "name",
        "branch",
        "path",
        "root",
        "root_source",
        "size",
        "disposable",
        "ports",
        "warnings",
    ];
    const LONG_COLUMNS: &'static [&'static str] = &[
        "id",
        "kind",
        "manifest",
        "manifest_path",
        "repositories",
        "disposable_paths",
        "kept_paths",
        "services",
    ];
    // A person copies the name into the next command.
    const UNCUT_COLUMNS: &'static [&'static str] = &["name"];
}

impl ShowRow {
    /// Returns the row with the variables of each service of `manifest`,
    /// rendered with the workspace's host ports.
    pub(crate) fn with_services(mut self, workspace: &Workspace, manifest: &Manifest) -> Self {
        self.services = manifest.service_listing(&workspace.ports);
        self
    }

    /// Returns the row of `workspace` with `root`, the root that the run
    /// used, without disk sizes.
    pub(crate) fn new(workspace: &Workspace, root: &Root) -> Self {
        Self {
            placed: PlacedRow::new(workspace, root),
            id: stable_id(workspace),
            size: None,
            disposable: None,
            disposable_paths: Vec::new(),
            kept_paths: Vec::new(),
            warnings: None,
            services: BTreeMap::new(),
        }
    }

    /// Returns the row with the sizes, disposable paths and warnings of `usage`.
    pub(crate) fn with_usage(mut self, usage: &DiskUsage) -> Self {
        self.size = Some(Size(usage.bytes));
        self.disposable = Some(Size(usage.disposable_bytes));
        self.disposable_paths = usage
            .disposable
            .iter()
            .map(|found| DisposablePathRow {
                checkout: found.checkout.clone(),
                path: found.path.clone(),
                bytes: Size(found.bytes),
                source: found.source.into(),
            })
            .collect();
        self.kept_paths = usage
            .kept
            .iter()
            .map(|kept| {
                format!(
                    "{}: {}, because {}",
                    in_quotes(&kept.checkout),
                    in_quotes(&kept.path),
                    kept.reason
                )
            })
            .collect();
        self.warnings = joined(&usage.warnings);
        self
    }

    /// Returns the row with `warnings` after the warnings it holds.
    pub(crate) fn with_warnings(mut self, warnings: &[String]) -> Self {
        let mut all: Vec<String> = self.warnings.into_iter().collect();
        all.extend_from_slice(warnings);
        self.warnings = joined(&all);
        self
    }
}
