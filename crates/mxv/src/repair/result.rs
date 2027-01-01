//! What `mxv repair --orphans` did with what no record names, and the text
//! that says so.

use std::fmt;

use multiverse::printable;
use schemars::JsonSchema;
use serde::Serialize;

use super::orphans::OrphanRow;

/// What `mxv repair --orphans` did.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum RepairState {
    /// The sweep deleted nothing.
    Unchanged,
    /// The sweep deleted at least one item.
    Swept,
    /// A dry run: the sweep would delete at least one item.
    WouldSweep,
}

/// What `mxv repair --orphans` did, or would do on a dry run.
#[derive(Debug, Serialize, JsonSchema)]
pub(crate) struct RepairResult {
    /// What the sweep did, or would do.
    pub(super) state: RepairState,
    /// One row for each item that no record names.
    pub(super) orphans: Vec<OrphanRow>,
    /// What the sweep could not finish, one sentence for each.
    pub(super) warnings: Vec<String>,
}

impl RepairResult {
    /// Returns the result of `--orphans` that deleted nothing, with no row.
    pub(super) const fn sweep() -> Self {
        Self {
            state: RepairState::Unchanged,
            orphans: Vec::new(),
            warnings: Vec::new(),
        }
    }
}

impl fmt::Display for RepairResult {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        for warning in &self.warnings {
            writeln!(formatter, "Warning: {}.", printable(warning))?;
        }
        if self.orphans.is_empty() {
            return write!(
                formatter,
                "mxv found nothing that no record names, so it changed nothing."
            );
        }
        let lines: Vec<String> = self.orphans.iter().map(ToString::to_string).collect();
        write!(formatter, "{}", lines.join("\n"))
    }
}
