//! The starmap specs that mxv edits and parses again, and the failures of
//! that second parse.
//!
//! starmap 0.4 cannot change a parsed [`Spec`], so mxv edits a spec's TOML
//! and parses it again. The spec it parses is not the file the person
//! wrote, and starmap's own message may quote a secret's reference, so a
//! failure names starmap's problem codes alone.

use std::collections::BTreeSet;

use starmap::{Spec, SpecError};

use super::declared::Chosen;
use crate::phase_plan::{Unrunnable, UnrunnableKind};
use crate::printable::in_quotes;

/// Returns `spec` with the reference of the bind of each variable of
/// `chosen` replaced by its chosen 1Password reference. Every other key of
/// the bind, such as `cache`, stays.
///
/// starmap 0.4 cannot set a bind's reference on a parsed [`Spec`], so this
/// edits the spec's TOML and parses it again; a starmap setter replaces
/// this round trip once one exists.
///
/// # Errors
///
/// Returns [`Unrunnable`] of [`UnrunnableKind::Plan`] when the spec with
/// the references does not parse. The failure names the workspace
/// manifests that chose them and starmap's problem codes, and quotes no
/// reference.
pub(super) fn with_chosen(name: &str, spec: Spec, chosen: &[Chosen]) -> Result<Spec, Unrunnable> {
    if chosen.is_empty() {
        return Ok(spec);
    }
    let mut manifests: Vec<String> = Vec::new();
    for chosen in chosen {
        let shown = chosen.file.display().to_string();
        if !manifests.contains(&shown) {
            manifests.push(shown);
        }
    }
    let manifests = manifests.join(" and ");
    let failed = |reason: String| Unrunnable {
        kind: UnrunnableKind::Plan,
        unit: Some(name.to_owned()),
        message: format!(
            "the secret references that {manifests} chooses for `{name}` cannot be applied to its starmap file: {reason}"
        ),
    };
    let mut table: toml::Table = spec
        .to_toml()
        .parse()
        .map_err(|error: toml::de::Error| failed(in_quotes(error.message())))?;
    for chosen in chosen {
        let entry = table
            .get_mut("variables")
            .and_then(|variables| variables.get_mut(chosen.variable.as_str()))
            .and_then(toml::Value::as_table_mut)
            .ok_or_else(|| failed(format!("it has no entry {}", chosen.variable.as_str())))?;
        // Only the reference changes, so a `cache = false` that the file
        // wrote on its bind still keeps the value out of every cache.
        let bind = entry
            .entry("bind")
            .or_insert_with(|| toml::Value::Table(toml::Table::new()))
            .as_table_mut()
            .ok_or_else(|| {
                failed(format!(
                    "the bind of {} is not a table",
                    chosen.variable.as_str()
                ))
            })?;
        bind.insert(
            "one-password".to_owned(),
            toml::Value::String(chosen.reference.as_str().to_owned()),
        );
    }
    let text = toml::to_string(&table).map_err(|error| failed(error.to_string()))?;
    // starmap's own message may quote the reference, so only its codes
    // reach the failure.
    Spec::parse(&text).map_err(|error| {
        failed(format!(
            "starmap rejected a reference ({}); check the manifest's secret references",
            refused_codes(&error)
        ))
    })
}

/// Returns `spec` with only the variables that `keep` holds for, so starmap
/// reads no store for another one. It also drops the `[mode]` table when its
/// variable goes, and each group that loses a member, because starmap refuses
/// a table that names a variable the file does not declare. Neither decides a
/// value: starmap-resolve takes the mode from its caller and reads no group.
///
/// starmap 0.4 cannot remove a variable from a parsed [`Spec`], so this edits
/// the spec's TOML and parses it again, as [`with_chosen`] does.
///
/// # Errors
///
/// Returns the reason that the spec without the others does not parse, which
/// names starmap's problem codes and quotes no bind.
pub(super) fn keeping(spec: Spec, keep: impl Fn(&str) -> bool) -> Result<Spec, String> {
    let mut table: toml::Table = spec
        .to_toml()
        .parse()
        .map_err(|error: toml::de::Error| in_quotes(error.message()))?;
    if let Some(declared) = table
        .get_mut("variables")
        .and_then(toml::Value::as_table_mut)
    {
        declared.retain(|variable, _| keep(variable));
    }
    let kept = |name: Option<&toml::Value>| name.and_then(toml::Value::as_str).is_some_and(&keep);
    if let Some(mode) = table.get("mode")
        && !kept(mode.get("variable"))
    {
        table.remove("mode");
    }
    if let Some(groups) = table.get_mut("groups").and_then(toml::Value::as_table_mut) {
        groups.retain(|_, group| {
            let members = group.get("variables").and_then(toml::Value::as_array);
            members.is_some_and(|members| members.iter().all(|member| kept(Some(member))))
        });
    }
    let text = toml::to_string(&table).map_err(|error| error.to_string())?;
    // starmap's own message may quote a bind's value, so only its codes
    // reach the failure.
    Spec::parse(&text).map_err(|error| {
        format!(
            "starmap rejected the result ({}); check the manifest's secret sources and the starmap binds",
            refused_codes(&error)
        )
    })
}

/// Returns the code of each problem that `error` names, each once, in the
/// order of its first problem, joined with ", ". The text names no line
/// and no problem's own message.
fn refused_codes(error: &SpecError) -> String {
    let mut seen = BTreeSet::new();
    let codes: Vec<&str> = error
        .problems()
        .iter()
        .map(|problem| problem.kind().code())
        .filter(|code| seen.insert(*code))
        .collect();
    codes.join(", ")
}
