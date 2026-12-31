//! The row of a unit in the default text of `up`, `restart` and `status`.

use crumbkit::{Children, Row, Style};
use schemars::JsonSchema;
use serde::Serialize;

use super::ProcessRow;

/// One unit of a workspace, as the default text of `up`, `restart` and
/// `status` prints it. No `--json` prints this row.
#[derive(Debug, Serialize, JsonSchema)]
pub(crate) struct UnitRow {
    /// The unit's name in the manifest.
    name: String,
    /// The unit's state, with the exit code or the signal that ended it.
    state: String,
    /// Where the running unit answers, or null when it answers nowhere.
    address: Option<String>,
    /// The lines under the unit.
    notes: Vec<String>,
    /// Whether the unit exited with a code other than 0.
    #[serde(skip)]
    problem: bool,
}

impl UnitRow {
    /// Returns the row of the unit `row`, which answers at `address`.
    pub(crate) fn new(row: &ProcessRow, address: Option<&str>) -> Self {
        let mut notes = row.child_lines();
        notes.extend(row.reason_line());
        Self {
            name: row.name.clone(),
            state: row.state_and_end(),
            address: address.map(str::to_owned),
            notes,
            problem: row.is_problem(),
        }
    }

    /// Returns the name of the unit when it reports a problem.
    pub(crate) fn problem_name(&self) -> Option<&str> {
        self.problem.then_some(self.name.as_str())
    }

    /// Reports whether the unit exited with a code other than 0.
    const fn is_problem(&self) -> bool {
        self.problem
    }

    /// Returns the lines under the unit.
    fn child_lines(&self) -> Vec<String> {
        self.notes.clone()
    }
}

impl Row for UnitRow {
    const COLUMNS: &'static [&'static str] = &["name", "state", "address"];
    const PROBLEM: Option<crumbkit::Problem<Self>> =
        Some(crumbkit::Problem::by("state", Self::is_problem));
    const CHILDREN: Option<Children<Self>> =
        Some(Children::field("notes").lines(Self::child_lines).help(
            "one indented line under a unit for each note, and for the reason of a state that mxv cannot tell.",
        ));
    // A person copies the name into `mxv logs` and opens the address.
    const UNCUT_COLUMNS: &'static [&'static str] = &["name", "address"];

    fn cell_style(&self, column: &str) -> Option<Style> {
        matches!(column, "name" | "address").then_some(Style::Emphasis)
    }
}
