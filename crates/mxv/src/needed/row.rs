//! The rows of the document that `mxv add --needed` prints, and its failures.

use std::collections::BTreeMap;

use crumbkit::{Batch, Row};
use multiverse::MANIFEST_FILE;
use multiverse::needs::Provider;
use multiverse::needs::follow::{self, NeededState, Walk};
use schemars::JsonSchema;
use serde::Serialize;

use super::{Unreachable, key_of};
use crate::failures::add::Given;
use crate::rows::joined;

/// Returns the rows of `walk`, with a failure after them for each provider
/// that mxv could not fetch. `warned` holds the warnings of each add under
/// the provider's folder, which the first row that names the added provider
/// gets. `given` is what the caller gave.
pub(super) fn batch(
    walk: &Walk,
    mut warned: BTreeMap<String, Vec<String>>,
    given: &Given,
) -> Batch<NeededRow, crumbkit::Error> {
    let unreachable: Vec<&follow::Needed> = walk
        .rows
        .iter()
        .filter(|row| row.state == NeededState::Unreachable)
        .collect();
    let keys: Vec<String> = walk
        .rows
        .iter()
        .chain(unreachable.iter().copied())
        .map(|row| format!("{}/{}", row.consumer, row.need.name))
        .collect();
    let mut batch = Batch::new(&["add"], "needed", &keys);
    for row in &walk.rows {
        let warnings = row
            .folder
            .as_ref()
            .filter(|_| row.state == NeededState::Added)
            .and_then(|folder| warned.remove(folder))
            .unwrap_or_default();
        batch.push(Ok(NeededRow::of(row, &warnings)));
    }
    for row in unreachable {
        let origin = match &row.need.provider {
            Provider::Repo(origin) => key_of(origin),
            Provider::Contract(contract) => contract.clone(),
            other => format!("{other:?}"),
        };
        batch.push(Err(Unreachable {
            origin,
            consumer: row.consumer.clone(),
            need: row.need.name.clone(),
            reason: row.reason.clone().unwrap_or_default(),
            given: given.clone(),
        }
        .into()));
    }
    batch
}

/// One need that the walk visited, as `mxv add --needed` prints it.
#[derive(Debug, Serialize, JsonSchema)]
pub(crate) struct NeededRow {
    /// The folder of the checkout that declares the need, or that a
    /// provider gets when the walk adds it.
    consumer: String,
    /// The need's table name.
    need: String,
    /// The origin key of the repository that provides the need, such as
    /// `github.com/acme/auth`, or the contract that names its provider.
    provider: String,
    /// `present` when a checkout of the workspace provides it, `added`,
    /// `would add` on a dry run, `optional` when no variable requires it
    /// in local mode, `deployed` when a `[deployed.*]` table meets it,
    /// `contract` when a contract names its provider, or `unreachable`
    /// when mxv could not fetch its provider.
    state: &'static str,
    /// The contract that names the provider, or null when a repository
    /// does.
    contract: Option<String>,
    /// The file that declares the need, relative to the workspace.
    file: String,
    /// The line, counted from 1, of the need's table name.
    line: usize,
    /// The folder of the checkout that provides the need, or the folder
    /// of its `[deployed.*]` table, or null.
    folder: Option<String>,
    /// Why mxv could not fetch the provider, or null.
    reason: Option<String>,
    /// The sentences, joined with `; `, that `mxv add` of the provider warns
    /// with, such as the one that `AGENTS.md` does not list the new checkout,
    /// or null. The first row that names an added provider holds them, and a
    /// sentence that several adds give stands only in the first.
    warnings: Option<String>,
}

impl NeededRow {
    /// Returns the row of `needed`, with the `warnings` of its add.
    fn of(needed: &follow::Needed, warnings: &[String]) -> Self {
        let (provider, contract) = match &needed.need.provider {
            Provider::Repo(origin) => (key_of(origin), None),
            Provider::Contract(contract) => (contract.clone(), Some(contract.clone())),
            other => (format!("{other:?}"), None),
        };
        Self {
            consumer: needed.consumer.clone(),
            need: needed.need.name.clone(),
            provider,
            state: needed.state.as_str(),
            contract,
            file: format!("{}/{MANIFEST_FILE}", needed.consumer),
            line: needed.need.line,
            folder: needed.folder.clone(),
            reason: needed.reason.clone(),
            warnings: joined(warnings),
        }
    }
}

impl Row for NeededRow {
    const COLUMNS: &'static [&'static str] = &["consumer", "need", "provider", "state"];
    // An agent reads the file, line and folder of each need from the JSON.
    const WHOLE: bool = true;
    // A person copies the folder into the next command.
    const UNCUT_COLUMNS: &'static [&'static str] = &["consumer"];
}
