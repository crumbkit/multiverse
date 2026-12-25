//! Reads which variables of a starmap file are secret or generated, where
//! the value of each comes from, and which file chose its reference.

use std::path::{Path, PathBuf};

use phase::SecretRead;
use starmap::{Mode, Name, Secret, SecretRef, Source, Spec, Unset};

use super::problem::sign_in_table;
use super::reparsed::with_chosen;
use super::sources::SourceTables;
use super::{
    Consumer, ONE_PASSWORD, SecretFailure, SecretProblem, SecretSource, UnitSecrets, sources,
};
use crate::manifest::deployed::{ConsumerValue, consumer_shown, table_name};
use crate::manifest::{Manifest, Process};
use crate::name::quoted;
use crate::phase_plan::{Inputs, PHASE_SETS, Unrunnable, UnrunnableKind, placed, provided};

/// What a declared variable falls back to when its value cannot be read.
#[derive(Debug)]
pub(super) enum Fallback {
    /// The variable must have a value, so its unit fails.
    Required,
    /// The variable may stay unset.
    Optional,
    /// The variable takes this default, as its spec writes it. starmap
    /// 0.4.3 refuses a default on a secret or generated variable, so no
    /// variable that mxv reads takes this branch.
    Default(Secret),
}

impl Fallback {
    /// Returns what the variable `variable` falls back to in local mode.
    fn of(variable: &starmap::Variable) -> Self {
        match variable.unset().in_mode(Mode::Local) {
            Unset::Required => Self::Required,
            Unset::Optional => Self::Optional,
            Unset::Default(value) => Self::Default(Secret::new(value.to_string())),
        }
    }
}

/// One secret or generated variable of a unit's starmap file.
#[derive(Debug)]
pub(super) struct Declared {
    /// The variable.
    pub(super) name: Name,
    /// Where its value comes from.
    pub(super) source: SecretSource,
    /// What it falls back to.
    pub(super) fallback: Fallback,
    /// The file that chose its reference: the starmap file, or the
    /// workspace manifest for a deployed table's `secret` entry.
    pub(super) chosen_by: PathBuf,
    /// Whether a task that lists it can receive it: it has a reference that no
    /// deployed table alone gives, because such a table names a unit.
    pub(super) for_tasks: bool,
}

impl Declared {
    /// Returns the variable `variable`, which the starmap file `file` declares
    /// as `declared`, or `None` when it is neither a secret nor generated. A
    /// source of `tables` replaces a secret's bind, as a reference of `chosen`
    /// does; a generated value keeps its own.
    pub(super) fn of(
        variable: &Name,
        declared: &starmap::Variable,
        tables: &SourceTables,
        chosen: &[Chosen],
        file: &Path,
    ) -> Option<Self> {
        let source = secret_source(declared.source())?;
        let table = tables
            .get(variable.as_str())
            .filter(|_| source != SecretSource::Generated);
        let chosen = chosen.iter().find(|chosen| chosen.variable == *variable);
        let chosen_by = match (table, chosen) {
            (Some((_, file)), _) => file,
            (None, Some(chosen)) => &chosen.file,
            (None, None) => file,
        };
        let own = chosen.is_none_or(|chosen| chosen.bound);
        let referenced = source.reference().is_some();
        Some(Self {
            name: variable.clone(),
            for_tasks: table.is_some() || (referenced && own),
            source: table.map_or(source, |(table, _)| SecretSource::Host(table.clone())),
            fallback: Fallback::of(declared),
            chosen_by: chosen_by.to_path_buf(),
        })
    }

    /// Returns the read of its reference, which a person grants, or `None`
    /// for a value that the Keychain keeps.
    pub(super) fn read(&self) -> Option<SecretRead> {
        let reference = self.source.reference()?;
        let store = self.source.store();
        Some(SecretRead::new(self.name.as_str(), store, &reference))
    }
}

/// A reference that a deployed table's `secret` entry chooses for a
/// variable of a unit's starmap file.
#[derive(Debug)]
pub(super) struct Chosen {
    /// The variable.
    pub(super) variable: Name,
    /// The 1Password reference, as the workspace manifest parsed it.
    pub(super) reference: starmap::OnePasswordRef,
    /// The workspace manifest that holds the entry.
    pub(super) file: PathBuf,
    /// Whether the starmap file gives the variable a bind of its own.
    pub(super) bound: bool,
}

/// Returns the secret and generated variables of the starmap file of
/// `process`, named `name`, or `None` when the plan reads no starmap file,
/// the process has none, or it declares no such variable. A variable that
/// the manifest's `env` or `ports` sets is left out: a secret that `env`
/// sets fails its unit through [`set_in_manifest`], and any other takes
/// the manifest's value.
///
/// # Errors
///
/// Returns the errors of reading the starmap file, and [`Unrunnable`] for a
/// variable that phase gives every process itself, such as `PATH`.
pub(crate) fn of_unit(
    inputs: &Inputs<'_>,
    name: &str,
    process: &Process,
) -> Result<Option<UnitSecrets>, Unrunnable> {
    let Some((spec, file)) = provided::spec_of(inputs, name, process)? else {
        return Ok(None);
    };
    of_spec(inputs, name, process, spec, file)
}

/// Returns the references that the deployed tables of the workspace
/// manifest choose for the variables of `spec`, the starmap file `file` of
/// `process`, named `name`.
///
/// # Errors
///
/// Returns [`Unrunnable`] of [`UnrunnableKind::Plan`] for an entry whose
/// variable `spec` does not declare `source = "secret"`.
fn chosen(
    inputs: &Inputs<'_>,
    name: &str,
    process: &Process,
    spec: &Spec,
    file: &Path,
) -> Result<Vec<Chosen>, Unrunnable> {
    if inputs.manifest.deployed.is_empty() {
        return Ok(Vec::new());
    }
    let consumers = provided::consumers(inputs, name, process)?;
    let mut chosen = Vec::new();
    for deployed in inputs.manifest.deployed.values() {
        for consumer in &consumers {
            let Some(variables) = deployed.consumers.get(consumer) else {
                continue;
            };
            for (variable, value) in variables {
                let ConsumerValue::Secret(reference) = value else {
                    continue;
                };
                let Some(Source::Secret { bind }) =
                    spec.variable(variable).map(starmap::Variable::source)
                else {
                    // The file is named relative to the checkout that
                    // `provided::spec_of` names it from.
                    let root = placed(inputs, name, process)
                        .map_or_else(|_| inputs.checkout.to_path_buf(), |(source, _)| source);
                    return Err(Unrunnable {
                        kind: UnrunnableKind::Plan,
                        unit: Some(name.to_owned()),
                        message: format!(
                            "{} of {} gives {variable_q} of {} a secret reference, and the starmap file {} does not declare {variable_q} with source = \"secret\"",
                            table_name(&deployed.folder),
                            crate::printable::in_quotes(&deployed.file.display()),
                            consumer_shown(consumer),
                            provided::file_shown(file, &root).1,
                            variable_q = quoted(variable.as_str())
                        ),
                    });
                };
                chosen.push(Chosen {
                    variable: variable.clone(),
                    reference: reference.clone(),
                    file: deployed.file.clone(),
                    bound: bind.is_some(),
                });
            }
        }
    }
    Ok(chosen)
}

/// Returns the secret and generated variables of `spec`, the starmap file
/// `file` of `process`, named `name`, as [`of_unit`] does once it has read
/// the file.
///
/// # Errors
///
/// Returns the errors of [`of_unit`] other than those of reading the file.
pub(super) fn of_spec(
    inputs: &Inputs<'_>,
    name: &str,
    process: &Process,
    spec: Spec,
    file: PathBuf,
) -> Result<Option<UnitSecrets>, Unrunnable> {
    let chosen = chosen(inputs, name, process, &spec, &file)?;
    let spec = with_chosen(name, spec, &chosen)?;
    let tables = if inputs.manifest.secret_sources.is_empty() {
        SourceTables::new()
    } else {
        sources::tables(inputs, &placed(inputs, name, process)?.0)
    };
    let notes = sources::ignored(name, &spec, &tables);
    let declared: Vec<Declared> = spec
        .variables()
        .filter(|(variable, _)| {
            !process.env.contains_key(variable.as_str())
                && !process.ports.contains_key(variable.as_str())
        })
        .filter_map(|(variable, declared)| {
            Declared::of(variable, declared, &tables, &chosen, &file)
        })
        .collect();
    let spec = sources::without(name, spec, &declared)?;
    if declared.is_empty() && notes.is_empty() {
        return Ok(None);
    }
    if let Some(variable) = declared
        .iter()
        .find(|declared| PHASE_SETS.contains(&declared.name.as_str()))
    {
        return Err(Unrunnable {
            kind: UnrunnableKind::Plan,
            unit: Some(name.to_owned()),
            message: format!(
                "the starmap file of the process `{name}` declares {} as a secret, which phase gives every process from mxv's own environment",
                variable.name.as_str()
            ),
        });
    }
    let (source, _) = placed(inputs, name, process)?;
    Ok(Some(UnitSecrets {
        consumer: Consumer::Unit(name.to_owned()),
        spec,
        source,
        declared,
        notes,
    }))
}

/// Returns where the value of a variable whose source is `source` comes
/// from, or `None` when it is neither a secret nor generated.
fn secret_source(source: &Source) -> Option<SecretSource> {
    Some(match source {
        Source::Secret { bind: Some(bind) } => match bind.reference() {
            SecretRef::OnePassword(reference) => SecretSource::Reference {
                store: ONE_PASSWORD.to_owned(),
                reference: reference.to_string(),
            },
            // starmap marks the reference non-exhaustive, so a store that a
            // later starmap adds is read by no resolver here until mxv
            // learns it.
            _ => return None,
        },
        Source::Secret { bind: None } => SecretSource::Saved,
        Source::Generated { .. } => SecretSource::Generated,
        // starmap marks the source non-exhaustive; a source that a later
        // starmap adds is no secret of mxv's until it learns it.
        Source::Setting { .. } | Source::Inherited | Source::Provided(_) | _ => return None,
    })
}

/// Returns the failure of the unit `name` when the manifest's `env` of
/// `process` writes a value for a variable that the unit's starmap file
/// declares `source = "secret"`, for the first such variable in the
/// file's order, or `None` when it writes none. The unit does not start,
/// and neither do the units that depend on it, so the value never stands
/// in for the secret. A generated variable that `env` sets takes the
/// manifest's value, as it did before. A starmap file that cannot be read
/// gives `None`, because the plan reports it. `manifest` gives the
/// sign-in.
pub(crate) fn set_in_manifest(
    inputs: &Inputs<'_>,
    name: &str,
    process: &Process,
    manifest: &Manifest,
) -> Option<SecretFailure> {
    let (spec, file) = provided::spec_of(inputs, name, process).ok()??;
    spec.variables()
        .filter(|(variable, _)| process.env.contains_key(variable.as_str()))
        .find_map(|(variable, declared)| {
            if !matches!(declared.source(), Source::Secret { .. }) {
                return None;
            }
            let declared = Declared {
                name: variable.clone(),
                source: secret_source(declared.source())?,
                fallback: Fallback::Required,
                chosen_by: file.clone(),
                for_tasks: false,
            };
            Some(SecretFailure {
                consumer: Consumer::Unit(name.to_owned()),
                variable: variable.as_str().to_owned(),
                sign_in_table: sign_in_table(manifest, variable.as_str()),
                source: declared.source,
                file: file.clone(),
                problem: SecretProblem::SetInManifest,
                keychain: None,
                missing: Vec::new(),
            })
        })
}
