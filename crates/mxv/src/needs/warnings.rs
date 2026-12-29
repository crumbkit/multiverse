//! The warnings of a checkout's `mxv.toml` that `mxv needs` and
//! `mxv definition` print beside the tables that the needs parser refuses.

use std::path::Path;

use multiverse::{MANIFEST_FILE, Manifest, MistakeKind};

use super::WarningRow;

/// The code of the warning of a top-level table that mxv ignores although
/// its name is close to one of mxv's own, such as `[need.x]`.
const IGNORED_TABLE: &str = "mxv::manifest::ignored_table";
/// The code of the warning of the `[deployed.*]` tables of a checkout's
/// own `mxv.toml`, which mxv ignores.
const DEPLOYED_IGNORED: &str = "mxv::deployed::ignored";
/// The code of a mistake of a kind that this file does not name yet.
const MISTAKE: &str = "mxv::manifest::mistake";

/// Returns the code of the warning of a mistake of the kind `kind`.
const fn code(kind: MistakeKind) -> &'static str {
    match kind {
        MistakeKind::PortPlaceholder => "mxv::manifest::port_placeholder",
        MistakeKind::VariableWord => "mxv::manifest::variable_word",
        MistakeKind::UnservedRoute => "mxv::manifest::unserved_route",
        MistakeKind::WorkspaceTable => "mxv::manifest::workspace_table",
        _ => MISTAKE,
    }
}

/// Returns the warnings of the manifest `manifest` of the checkout `root`,
/// whose text is `text`, that no table's parser gives: each top-level table
/// that mxv ignores although its name is close to one of mxv's own, the
/// checkout's own `[deployed.*]` tables, and each mistake that mxv accepts,
/// in the order of their lines.
pub(crate) fn manifest_warnings(text: &str, manifest: &Manifest, root: &Path) -> Vec<WarningRow> {
    let row = |code: &str, line, message| WarningRow {
        code: code.to_owned(),
        file: MANIFEST_FILE.to_owned(),
        line,
        message,
    };
    let mut warnings: Vec<WarningRow> = multiverse::ignored_tables(text)
        .into_iter()
        .map(|table| row(IGNORED_TABLE, Some(table.line), table.message))
        .collect();
    // Only the workspace manifest marks a provider as deployed, so mxv up
    // ignores these tables of a checkout's own file. The warning names no
    // folder, because a folder can hold any text but a `/`.
    if let Some(first) = manifest
        .deployed
        .values()
        .min_by_key(|deployed| deployed.line)
    {
        warnings.push(row(
            DEPLOYED_IGNORED,
            Some(first.line),
            "mxv ignores the [deployed.*] tables of a checkout's own mxv.toml, because only the workspace manifest marks a provider as deployed".to_owned(),
        ));
    }
    warnings.extend(
        multiverse::mistakes(text, manifest, root)
            .into_iter()
            .map(|mistake| row(code(mistake.kind), mistake.line, mistake.message)),
    );
    warnings.sort_by_key(|warning| warning.line);
    warnings
}
