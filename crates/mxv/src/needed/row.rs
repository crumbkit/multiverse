//! The rows of the document that `mxv add --needed` prints, and its failures.

use crumbkit::{Batch, Row};
use multiverse::MANIFEST_FILE;
use multiverse::needs::Provider;
use multiverse::needs::follow::{self, NeededState, Walk};
use schemars::JsonSchema;
use serde::Serialize;

use super::failures::Unreachable;
use super::{Adds, key_of};
use crate::failures::add::Given;
use crate::rows::joined;

/// Returns the rows of `walk`, with a failure after them for each provider
/// that mxv could not fetch, and then the failure of the add that stopped the
/// run, under the key of the first row that needs its provider. The first row
/// that names an added provider gets the warnings of its add. `given` is what
/// the caller gave.
pub(super) fn batch(walk: &Walk, adds: Adds, given: &Given) -> Batch<NeededRow, crumbkit::Error> {
    let Adds {
        mut warned,
        stopped,
    } = adds;
    let unreachable: Vec<&follow::Needed> = walk
        .rows
        .iter()
        .filter(|row| row.state == NeededState::Unreachable)
        .collect();
    let key = |row: &follow::Needed| format!("{}/{}", row.consumer, row.need.name);
    let mut keys: Vec<String> = walk
        .rows
        .iter()
        .chain(unreachable.iter().copied())
        .map(key)
        .collect();
    if let Some(stopped) = &stopped {
        let mut left = walk
            .rows
            .iter()
            .filter(|row| row.state == NeededState::NotAdded);
        keys.push(
            left.find(|row| provider_of(row) == stopped.provider)
                .map_or_else(|| stopped.provider.clone(), key),
        );
    }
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
        batch.push(Err(Unreachable {
            origin: provider_of(row),
            consumer: row.consumer.clone(),
            need: row.need.name.clone(),
            reason: row.reason.clone().unwrap_or_default(),
            address_unknown: row.address_unknown,
            given: given.clone(),
        }
        .into()));
    }
    if let Some(stopped) = stopped {
        batch.push(Err(stopped.failure));
    }
    batch
}

/// Returns the origin key of the repository that provides the need of
/// `needed`, or the contract that names its provider.
fn provider_of(needed: &follow::Needed) -> String {
    match &needed.need.provider {
        Provider::Repo(origin) => key_of(origin),
        Provider::Contract(contract) => contract.clone(),
        other => format!("{other:?}"),
    }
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
    /// `would add` on a dry run, `not added` when its add failed or the run
    /// stopped before it, `optional` when no variable requires it
    /// in local mode, `deployed` when a `[deployed.*]` table meets it,
    /// `contract` when a contract names its provider, or `unreachable`
    /// when mxv could not fetch its provider or has no address of the
    /// person's to fetch it from.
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
    /// Why mxv could not fetch the provider, or why the run stopped before it
    /// added the provider, or null. The provider whose add failed has null,
    /// and its failure in the same document says why.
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
        let contract = match &needed.need.provider {
            Provider::Contract(contract) => Some(contract.clone()),
            Provider::Repo(_) | _ => None,
        };
        Self {
            consumer: needed.consumer.clone(),
            need: needed.need.name.clone(),
            provider: provider_of(needed),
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
