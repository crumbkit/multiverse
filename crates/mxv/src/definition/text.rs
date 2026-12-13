//! The text form of a definition: its service, commit, mode and digest,
//! then its warnings, units, needs, provides and tasks, each as a section
//! with a table that crumbkit's spacing lays out.

use std::fmt;

use super::document::{Definition, NeedEntry, UnitEntry};

/// The width of the labels of the first lines, the longest of which is
/// `selection`.
const LABEL_WIDTH: usize = 9;

/// The text that a section without rows prints.
const NONE: &str = "  (none)";

/// The text of an empty cell.
const EMPTY: &str = "-";

impl fmt::Display for Definition {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let commit = match &self.commit {
            None => "(none)".to_owned(),
            Some(commit) => {
                let short = commit.get(..12).unwrap_or(commit);
                if self.dirty {
                    format!("{short} (the working tree has changes)")
                } else {
                    short.to_owned()
                }
            }
        };
        let mut header = vec![
            ("service", self.service.clone()),
            ("commit", commit),
            ("mode", self.mode.as_str().to_owned()),
        ];
        if let Some(selection) = &self.selection {
            header.push(("selection", selection.join(", ")));
        }
        header.push(("digest", self.digest.clone()));
        let mut sections: Vec<String> = vec![
            header
                .iter()
                .map(|(label, value)| format!("{label:<LABEL_WIDTH$}  {value}"))
                .collect::<Vec<_>>()
                .join("\n"),
        ];
        if !self.warnings.is_empty() {
            let lines: Vec<String> = self
                .warnings
                .iter()
                .map(|warning| format!("  {}", warning.line_text()))
                .collect();
            sections.push(format!("warnings\n{}", lines.join("\n")));
        }
        sections.push(section("units", &self.unit_rows()));
        sections.push(section("needs", &self.need_rows()));
        sections.push(section(
            "provides",
            &table(
                &["name", "unit", "path"],
                self.provides
                    .iter()
                    .map(|provide| {
                        vec![
                            provide.name.clone(),
                            provide.unit.clone(),
                            provide.path.clone(),
                        ]
                    })
                    .collect(),
            ),
        ));
        if self.selection.is_none() {
            sections.push(section(
                "tasks",
                &table(
                    &["name", "needs"],
                    self.tasks
                        .iter()
                        .map(|task| vec![task.name.clone(), joined(&task.needs)])
                        .collect(),
                ),
            ));
        }
        formatter.write_str(&sections.join("\n\n"))
    }
}

impl Definition {
    /// Returns the lines of the table of units.
    fn unit_rows(&self) -> Vec<String> {
        table(
            &["address", "form", "ports", "needs", "variables"],
            self.units
                .iter()
                .map(|unit| {
                    let (address, form, ports, needs, variables) = match unit {
                        UnitEntry::Command(unit) => (
                            &unit.address,
                            "command",
                            &unit.ports,
                            &unit.needs,
                            &unit.variables,
                        ),
                        UnitEntry::Image(unit) => (
                            &unit.address,
                            "image",
                            &unit.ports,
                            &unit.needs,
                            &unit.variables,
                        ),
                    };
                    let secrets = variables.iter().filter(|variable| variable.secret).count();
                    let counted = match secrets {
                        0 => variables.len().to_string(),
                        1 => format!("{}, 1 secret", variables.len()),
                        many => format!("{}, {many} secrets", variables.len()),
                    };
                    vec![
                        address.clone(),
                        form.to_owned(),
                        joined(ports),
                        joined(needs),
                        counted,
                    ]
                })
                .collect(),
        )
    }

    /// Returns the lines of the table of needs, each with the units that
    /// use it, or `tasks only` for a need that only tasks list.
    fn need_rows(&self) -> Vec<String> {
        table(
            &["name", "kind", "provider", "used by"],
            self.needs
                .iter()
                .map(|need| {
                    let name = need.name();
                    let users: Vec<String> = self
                        .units
                        .iter()
                        .filter_map(|unit| {
                            let (address, needs) = match unit {
                                UnitEntry::Command(unit) => (&unit.address, &unit.needs),
                                UnitEntry::Image(unit) => (&unit.address, &unit.needs),
                            };
                            needs.iter().any(|used| used == name).then(|| {
                                address
                                    .rsplit_once('#')
                                    .map_or(address.as_str(), |(_, unit)| unit)
                                    .to_owned()
                            })
                        })
                        .collect();
                    let used_by = if !users.is_empty() {
                        users.join(", ")
                    } else if self.checkout_needs.iter().any(|only| only == name) {
                        "tasks only".to_owned()
                    } else {
                        EMPTY.to_owned()
                    };
                    let (kind, provider) = match need {
                        NeedEntry::Service(service) => (Some(service.kind.clone()), None),
                        NeedEntry::Repo(need) => (
                            need.kind.clone(),
                            need.provider.as_ref().map(|provider| provider.repo.clone()),
                        ),
                    };
                    vec![
                        name.to_owned(),
                        kind.unwrap_or_else(|| EMPTY.to_owned()),
                        provider.unwrap_or_else(|| EMPTY.to_owned()),
                        used_by,
                    ]
                })
                .collect(),
        )
    }
}

/// Returns the section `title` with `lines` under it, or `(none)` when it
/// has no lines.
fn section(title: &str, lines: &[String]) -> String {
    if lines.is_empty() {
        format!("{title}\n{NONE}")
    } else {
        format!("{title}\n{}", lines.join("\n"))
    }
}

/// Returns `names` joined by commas, or `-` when there are none.
fn joined(names: &[String]) -> String {
    if names.is_empty() {
        EMPTY.to_owned()
    } else {
        names.join(", ")
    }
}

/// Returns the lines of a table with the header `columns` and `rows`,
/// each indented by two spaces, with two spaces between columns and each
/// column but the last as wide as its widest cell, or no lines when there
/// are no rows.
pub(super) fn table(columns: &[&str], rows: Vec<Vec<String>>) -> Vec<String> {
    if rows.is_empty() {
        return Vec::new();
    }
    let header: Vec<String> = columns.iter().map(|column| (*column).to_owned()).collect();
    let mut widths: Vec<usize> = header.iter().map(|cell| cell.chars().count()).collect();
    for row in &rows {
        for (width, cell) in widths.iter_mut().zip(row) {
            *width = (*width).max(cell.chars().count());
        }
    }
    std::iter::once(header)
        .chain(rows)
        .map(|row| {
            let last = row.len().saturating_sub(1);
            let cells: Vec<String> = row
                .iter()
                .zip(&widths)
                .enumerate()
                .map(|(index, (cell, width))| {
                    if index == last {
                        cell.clone()
                    } else {
                        format!("{cell:<width$}")
                    }
                })
                .collect();
            format!("  {}", cells.join("  "))
        })
        .collect()
}
