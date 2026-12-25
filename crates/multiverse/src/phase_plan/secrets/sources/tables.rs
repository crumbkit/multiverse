//! Matches the `[secrets.*]` tables that name a source with the variables
//! of a unit's starmap file.
//!
//! A checkout's table reaches only the units of that checkout, and the
//! workspace manifest's reaches every unit; when both name a variable, the
//! checkout's own table wins for its units.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use starmap::{Source, Spec};

use super::super::declared::Declared;
use super::super::reparsed::keeping;
use super::SecretSource;
use crate::manifest::{HostSource, MANIFEST_FILE};
use crate::needs::Holder;
use crate::phase_plan::{Inputs, Unrunnable, UnrunnableKind, lexical};
use crate::runs::ProcessNote;

/// The `[secrets.*]` tables with a source, by variable, each with the file
/// that declares it.
pub(in crate::phase_plan::secrets) type SourceTables = BTreeMap<String, (HostSource, PathBuf)>;

/// Returns the `[secrets.*]` tables with a source that reach a process or a
/// task whose source is the directory `source`: the workspace manifest's, then
/// its own checkout's, which wins.
pub(in crate::phase_plan::secrets) fn tables(inputs: &Inputs<'_>, source: &Path) -> SourceTables {
    let sources = &inputs.manifest.secret_sources;
    let mut found = SourceTables::new();
    let file_name = inputs.workspace_dir.map_or(MANIFEST_FILE, |(_, file)| file);
    let workspace_file = inputs.workspace_dir.map_or_else(
        || inputs.checkout.join(file_name),
        |(dir, file)| dir.join(file),
    );
    let mut held = vec![(Holder::Workspace, workspace_file)];
    // The checkouts are every root but the last, which is the workspace's
    // own directory, as `phase_plan::roots` lists them.
    let checkouts = inputs.roots.split_last().map_or(&[][..], |(_, rest)| rest);
    if let Some(root) = checkouts
        .iter()
        .find(|root| lexical(root) == lexical(source))
        && let Some(folder) = root.file_name()
    {
        let holder = Holder::Checkout(folder.to_string_lossy().into_owned());
        held.push((holder, root.join(file_name)));
    }
    for (holder, file) in held {
        for (variable, table) in sources.get(&holder).into_iter().flatten() {
            found.insert(variable.clone(), (table.clone(), file.clone()));
        }
    }
    found
}

/// Returns `spec` without each variable of `declared` whose value a
/// `[secrets.*]` table's source gives, so starmap reads no store for it.
///
/// # Errors
///
/// Returns [`Unrunnable`] of [`UnrunnableKind::Plan`] when the spec
/// without them does not parse. The failure names starmap's problem codes
/// and quotes no bind.
pub(in crate::phase_plan::secrets) fn without(
    name: &str,
    spec: Spec,
    declared: &[Declared],
) -> Result<Spec, Unrunnable> {
    let variables: Vec<&str> = declared
        .iter()
        .filter(|declared| matches!(declared.source, SecretSource::Host(_)))
        .map(|declared| declared.name.as_str())
        .collect();
    if variables.is_empty() {
        return Ok(spec);
    }
    keeping(spec, |variable| !variables.contains(&variable)).map_err(|reason| Unrunnable {
        kind: UnrunnableKind::Plan,
        unit: Some(name.to_owned()),
        message: format!(
            "the secret sources of mxv.toml cannot replace the binds of the starmap file of `{name}`: {reason}"
        ),
    })
}

/// Returns a warning for each of `tables` whose variable the starmap file
/// `spec` of the unit `name` declares but does not read through it: one
/// the host generates, which keeps its own source, or one that is no
/// secret, such as a setting. A table whose variable the file does not
/// declare is for other units and gives this one no warning.
pub(in crate::phase_plan::secrets) fn ignored(
    name: &str,
    spec: &Spec,
    tables: &SourceTables,
) -> Vec<ProcessNote> {
    spec.variables()
        .filter(|(variable, _)| tables.contains_key(variable.as_str()))
        .filter_map(|(variable, declared)| {
            let why = match declared.source() {
                Source::Secret { .. } => return None,
                Source::Generated { .. } => format!("generates {}", variable.as_str()),
                // starmap marks the source non-exhaustive; a source that a
                // later starmap adds is no secret of mxv's either.
                Source::Setting { .. } | Source::Inherited | Source::Provided(_) | _ => {
                    format!("does not declare {} a secret", variable.as_str())
                }
            };
            Some(ProcessNote::SecretDefaulted {
                variable: variable.as_str().to_owned(),
                message: format!(
                    "mxv ignored the source of `[secrets.{}]` because the starmap file of {name} {why}",
                    variable.as_str()
                ),
            })
        })
        .collect()
}
