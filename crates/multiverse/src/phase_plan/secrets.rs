//! The secret and generated variables of a host process's starmap file:
//! each variable whose source is `secret` or `generated`.
//!
//! The plan names each such variable and holds no value. A secret whose
//! bind names a reference, such as a 1Password reference, is read only for
//! a unit that a person granted that reference to, and a person grants it
//! once for the repository, the unit and the reference, in phase's secret
//! grant file. A secret without a bind is read from the login Keychain,
//! where a person saves it with `security add-generic-password` under the
//! service and account that its [`SecretFailure::keychain`] names, and a
//! generated variable is created in the Keychain on first use. Neither
//! needs a grant, because mxv reads no reference for them. The Keychain
//! keeps both under the service `starmap.mxv-<workspace id>` and the
//! account `<unit>/<NAME>`, so two workspaces of one repository hold
//! separate values, and `mxv remove` deletes them with [`forget_keychain`].
//! A caller that names a [`KeychainPlace::Scratch`] directory, which only
//! mxv's tests do, keeps both in that directory in place of the login
//! Keychain, so that no test reads or deletes an item of the person's
//! Keychain.
//!
//! [`UnitSecrets::resolve`] reads a unit's values through starmap-resolve
//! under one deadline of [`SECRET_WAIT`], before phase starts anything.
//! The values stay in memory, in [`SecretValues`], until phase starts the
//! unit through [`WithSecrets`], the environment source that adds them to
//! the manifest's own. A value that cannot be read leaves only its unit
//! out: a variable that is optional stays unset, with a warning, and any
//! other fails the unit with a [`SecretFailure`]. A secret that the
//! manifest's `env` writes a value for fails its unit the same way,
//! before any build, and the value never reaches the unit. starmap 0.4.3 refuses a
//! default on a secret or generated variable, so no variable that mxv
//! reads here takes a default, and the branch of [`Fallback`] that would
//! give one is not reached.
//!
//! A `secret` entry of a workspace manifest's `[deployed.<folder>]` table,
//! under the consumer's `<checkout>/<unit>`, chooses the reference of a
//! variable that the consumer's starmap file declares `source = "secret"`,
//! in place of the file's own bind. mxv reads it as it reads the file's
//! own reference, with the same grant, and names the workspace manifest as
//! the file that chose it when it asks a person for the grant. An entry
//! for a variable that the file does not declare as a secret fails the
//! unit's plan before any build.

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant, SystemTime};

use phase::{
    AppName, AppliedEnvironment, EnvironmentError, EnvironmentSource, ProcessName, SecretRead,
    WorkspaceId,
};
use sha2::{Digest as _, Sha256};
use starmap::{Bindings, Bound, Mode, Name, Secret, SecretRef, Source, Spec, Unset};
use starmap_resolve::{
    Context, Keychain, Lookup, Places, ResolveProblem, Resolver, SecretError, resolve,
};

use super::{Inputs, ManifestEnvironment, Unrunnable, UnrunnableKind, placed, provided};
use crate::error::Error;
use crate::manifest::deployed::{ConsumerValue, consumer_shown, table_name};
use crate::manifest::{Manifest, Process};
use crate::name::quoted;
use crate::needs::{SecretKind, SecretVariable};
use crate::phase_plan::CallerEnvironment;
use crate::runs::ProcessNote;

mod scratch;
mod sources;
#[cfg(test)]
mod tests;

pub use scratch::KeychainPlace;
use scratch::ScratchKeychain;
pub(crate) use sources::HostReader;
pub use sources::{SecretSource, SourceFailure};

/// How long the secrets of one unit may take to resolve, from the first
/// store's read to the last one's answer. A 1Password prompt that waits
/// for the person counts against it, and a unit whose secrets pass it
/// fails alone.
pub const SECRET_WAIT: Duration = Duration::from_secs(20);

/// The store of a secret whose bind names a 1Password reference.
pub const ONE_PASSWORD: &str = "1password";

/// The store of a generated value and of a secret without a bind.
pub const KEYCHAIN: &str = "keychain";

/// The program that reads 1Password references.
const OP: &str = "op";

/// The variables of mxv's own environment that tell `op` which account to
/// use or that it need not prompt, which starmap's agent reads. No unit's
/// process receives them.
const ONE_PASSWORD_VARIABLES: &[&str] = &["OP_ACCOUNT", "OP_SERVICE_ACCOUNT_TOKEN"];

/// The prefix of the variables that hold a session that `op signin`
/// printed.
const ONE_PASSWORD_SESSION: &str = "OP_SESSION_";

/// Reports whether `name` is a variable of mxv's environment that `op` and
/// starmap's agent read, which no unit's process receives.
pub(crate) fn reads_one_password(name: &str) -> bool {
    ONE_PASSWORD_VARIABLES.contains(&name) || name.starts_with(ONE_PASSWORD_SESSION)
}

/// Why a unit did not start because of one of its secret variables.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum SecretProblem {
    /// No person granted the unit the variable's reference, because no
    /// terminal could ask, `--no-input` was given, or the answer was not
    /// yes.
    NotGranted,
    /// The store could not give the value, or did not answer within
    /// [`SECRET_WAIT`].
    Unavailable {
        /// Why, in a clause that holds no value.
        reason: String,
    },
    /// The manifest's `env` writes a value for the variable, which the
    /// unit's starmap file declares `source = "secret"`, so mxv neither
    /// reads the secret nor lets the value stand in for it.
    SetInManifest,
    /// A `[secrets.*]` table's source that a person granted gave no value.
    Source(SourceFailure),
}

/// A unit that `up` left out because of one of its secret variables, which
/// is required and declares no default.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct SecretFailure {
    /// The unit.
    pub unit: String,
    /// The variable.
    pub variable: String,
    /// Where its value comes from.
    pub source: SecretSource,
    /// The file that chose its reference: the starmap file that declares
    /// it, or the workspace manifest whose `[deployed.*]` table gives it.
    pub file: PathBuf,
    /// What is wrong.
    pub problem: SecretProblem,
    /// The name of the manifest's `[secrets.*]` table that is named after
    /// the variable, in any case, or `None` when no table is. It holds the
    /// name and not the `sign_in`, because mxv never quotes a `sign_in` or
    /// sends the reader to one: a repository can write one that prints a
    /// secret, and no person approved it.
    pub sign_in_table: Option<String>,
    /// The Keychain item that holds the value of a secret without a bind,
    /// where a person saves it, or `None` for any other variable.
    pub keychain: Option<KeychainItem>,
}

/// The login Keychain item of a secret without a bind: a generic password
/// whose service and account these are.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct KeychainItem {
    /// The service, `starmap.mxv-<workspace id>`.
    pub service: String,
    /// The account, `<app>/<NAME>`, where the app is the unit's name when
    /// it is already lower case letters, digits and hyphens, and otherwise
    /// starmap's form of the name with a short hash of it after it.
    pub account: String,
}

impl KeychainItem {
    /// Returns the command that saves the item's value. `security` asks
    /// for the value when `-w` comes last, so it never reaches a command
    /// line.
    #[must_use]
    pub fn save_command(&self) -> String {
        format!(
            "security add-generic-password -U -s {} -a {} -w",
            self.service, self.account
        )
    }
}

/// One secret that a person is asked to let mxv read: the unit that reads
/// it, the variable, the store and the reference, and the file that names
/// it.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct AskedSecret {
    /// The unit.
    pub unit: String,
    /// The variable.
    pub variable: String,
    /// The store, such as `1password`.
    pub store: String,
    /// The reference.
    pub reference: String,
    /// Where the value comes from, which the question names.
    pub source: SecretSource,
    /// The file that chose the reference: the starmap file that names it,
    /// the workspace manifest whose `[deployed.*]` table gives it, or the
    /// `mxv.toml` whose `[secrets.*]` table names its source.
    pub file: PathBuf,
}

/// What a declared variable falls back to when its value cannot be read.
#[derive(Debug)]
enum Fallback {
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
struct Declared {
    /// The variable.
    name: Name,
    /// Where its value comes from.
    source: SecretSource,
    /// What it falls back to.
    fallback: Fallback,
    /// The file that chose its reference: the starmap file, or the
    /// workspace manifest for a deployed table's `secret` entry.
    chosen_by: PathBuf,
}

/// A reference that a deployed table's `secret` entry chooses for a
/// variable of a unit's starmap file.
#[derive(Debug)]
struct Chosen {
    /// The variable.
    variable: Name,
    /// The 1Password reference, as the workspace manifest parsed it.
    reference: starmap::OnePasswordRef,
    /// The workspace manifest that holds the entry.
    file: PathBuf,
}

/// The secret and generated variables of one host process's starmap file.
#[derive(Debug)]
pub(crate) struct UnitSecrets {
    /// The unit.
    unit: String,
    /// The file's spec.
    spec: Spec,
    /// The directory that the unit's source is.
    source: PathBuf,
    /// Each variable, in the spec's order.
    declared: Vec<Declared>,
    /// A warning for each `[secrets.*]` source table that the unit's file
    /// does not read through, which `resolve` gives with the unit's notes.
    notes: Vec<ProcessNote>,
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
                let Some(Source::Secret { .. }) =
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
                            deployed.file.display(),
                            consumer_shown(consumer),
                            provided::file_shown(file, &root).1,
                            variable_q = quoted(variable.as_str()),
                        ),
                    });
                };
                chosen.push(Chosen {
                    variable: variable.clone(),
                    reference: reference.clone(),
                    file: deployed.file.clone(),
                });
            }
        }
    }
    Ok(chosen)
}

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
fn with_chosen(name: &str, spec: Spec, chosen: &[Chosen]) -> Result<Spec, Unrunnable> {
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
        .map_err(|error: toml::de::Error| failed(error.message().to_owned()))?;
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
            provided::refused_codes(&error)
        ))
    })
}

/// Returns the secret and generated variables of `spec`, the starmap file
/// `file` of `process`, named `name`, as [`of_unit`] does once it has read
/// the file.
///
/// # Errors
///
/// Returns the errors of [`of_unit`] other than those of reading the file.
fn of_spec(
    inputs: &Inputs<'_>,
    name: &str,
    process: &Process,
    spec: Spec,
    file: PathBuf,
) -> Result<Option<UnitSecrets>, Unrunnable> {
    let chosen = chosen(inputs, name, process, &spec, &file)?;
    let spec = with_chosen(name, spec, &chosen)?;
    let tables = sources::tables(inputs, name, process)?;
    let notes = sources::ignored(name, &spec, &tables);
    let declared: Vec<Declared> = spec
        .variables()
        .filter(|(variable, _)| {
            !process.env.contains_key(variable.as_str())
                && !process.ports.contains_key(variable.as_str())
        })
        .filter_map(|(variable, declared)| {
            let source = secret_source(declared.source())?;
            // A table's source replaces a secret's bind, as a deployed
            // table's reference does; a generated value keeps its own.
            let table = tables
                .get(variable.as_str())
                .filter(|_| source != SecretSource::Generated);
            Some(Declared {
                name: variable.clone(),
                source: table.map_or(source, |(table, _)| SecretSource::Host(table.clone())),
                fallback: Fallback::of(declared),
                chosen_by: table
                    .map(|(_, file)| file.clone())
                    .or_else(|| {
                        chosen
                            .iter()
                            .find(|chosen| chosen.variable == *variable)
                            .map(|chosen| chosen.file.clone())
                    })
                    .unwrap_or_else(|| file.clone()),
            })
        })
        .collect();
    let spec = sources::without(name, spec, &declared)?;
    if declared.is_empty() && notes.is_empty() {
        return Ok(None);
    }
    if let Some(variable) = declared
        .iter()
        .find(|declared| super::PHASE_SETS.contains(&declared.name.as_str()))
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
        unit: name.to_owned(),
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
            };
            Some(SecretFailure {
                unit: name.to_owned(),
                variable: variable.as_str().to_owned(),
                sign_in_table: sign_in_table(manifest, variable.as_str()),
                source: declared.source,
                file: file.clone(),
                problem: SecretProblem::SetInManifest,
                keychain: None,
            })
        })
}

/// The secrets of a unit, read from one read of its starmap file: the
/// names that the plan gives no value, and what the needs plan records,
/// each secret or generated variable that the unit receives, by name and
/// reference, and each that its starmap file declares, with its kind.
#[derive(Debug, Default)]
pub(crate) struct PlannedSecrets {
    /// The names of the variables that the unit receives, in the spec's
    /// order, as [`names`] returns them.
    pub(crate) names: Vec<String>,
    /// The variables that the unit receives, which [`of_unit`] returns, in
    /// name order.
    pub(crate) received: Vec<SecretVariable>,
    /// Every secret and generated variable of the starmap file, including
    /// those that the manifest sets in their place.
    pub(crate) declared: BTreeMap<String, SecretKind>,
}

/// Returns the secrets of the starmap file of `process`, named `name`, as
/// the plan and the needs plan record them, or none when the plan reads no
/// starmap file or the process has none. It reads the file once, so the
/// names, the received secrets and the declared ones describe one text.
///
/// # Errors
///
/// Returns the errors of [`of_unit`].
pub(crate) fn planned(
    inputs: &Inputs<'_>,
    name: &str,
    process: &Process,
) -> Result<PlannedSecrets, Unrunnable> {
    let Some((spec, file)) = provided::spec_of(inputs, name, process)? else {
        return Ok(PlannedSecrets::default());
    };
    let declared = spec
        .variables()
        .filter_map(|(variable, declared)| {
            let kind = match declared.source() {
                Source::Secret { .. } => SecretKind::Secret,
                Source::Generated { .. } => SecretKind::Generated,
                // starmap marks the source non-exhaustive; a source that a
                // later starmap adds is no secret of mxv's until it learns
                // it.
                Source::Setting { .. } | Source::Inherited | Source::Provided(_) | _ => {
                    return None;
                }
            };
            Some((variable.as_str().to_owned(), kind))
        })
        .collect();
    let secrets = of_spec(inputs, name, process, spec, file)?;
    let names = secrets
        .as_ref()
        .map(|secrets| secrets.names().map(str::to_owned).collect())
        .unwrap_or_default();
    let mut received: Vec<SecretVariable> = secrets
        .map(|secrets| {
            secrets
                .declared
                .iter()
                .map(|declared| SecretVariable {
                    variable: declared.name.as_str().to_owned(),
                    store: declared.source.store().to_owned(),
                    reference: declared
                        .source
                        .reference()
                        .map(std::borrow::Cow::into_owned),
                    chosen_by: declared.chosen_by.clone(),
                })
                .collect()
        })
        .unwrap_or_default();
    received.sort_by(|left, right| left.variable.cmp(&right.variable));
    Ok(PlannedSecrets {
        names,
        received,
        declared,
    })
}

/// Returns the names of the secret and generated variables of `process`,
/// named `name`, which the plan names and gives no value.
///
/// # Errors
///
/// Returns the errors of [`of_unit`].
pub(crate) fn names(
    inputs: &Inputs<'_>,
    name: &str,
    process: &Process,
) -> Result<Vec<String>, Unrunnable> {
    Ok(of_unit(inputs, name, process)?
        .map(|secrets| secrets.names().map(str::to_owned).collect())
        .unwrap_or_default())
}

impl UnitSecrets {
    /// Returns the unit.
    pub(crate) fn unit(&self) -> &str {
        &self.unit
    }

    /// Returns the names of the variables.
    pub(crate) fn names(&self) -> impl Iterator<Item = &str> {
        self.declared.iter().map(|declared| declared.name.as_str())
    }

    /// Returns each reference that the unit reads, which a person grants.
    pub(crate) fn reads(&self) -> Vec<SecretRead> {
        self.declared
            .iter()
            .filter_map(|declared| {
                let (store, reference) = (declared.source.store(), declared.source.reference()?);
                Some(SecretRead::new(declared.name.as_str(), store, &reference))
            })
            .collect()
    }

    /// Returns the secret of `reads`, which no person granted, as a person
    /// is asked about it.
    pub(crate) fn asked(&self, reads: &[SecretRead]) -> Vec<AskedSecret> {
        reads
            .iter()
            .filter_map(|read| {
                let declared = self
                    .declared
                    .iter()
                    .find(|declared| declared.name.as_str() == read.variable())?;
                Some(AskedSecret {
                    unit: self.unit.clone(),
                    variable: read.variable().to_owned(),
                    store: read.store().to_owned(),
                    reference: read.reference().to_owned(),
                    source: declared.source.clone(),
                    file: declared.chosen_by.clone(),
                })
            })
            .collect()
    }

    /// Returns the failure of the first required variable of `missing`,
    /// the reads that no person granted, or `None` when each of them falls
    /// back to a default or may stay unset. `manifest` gives the sign-in.
    pub(crate) fn not_granted(
        &self,
        missing: &[SecretRead],
        manifest: &Manifest,
    ) -> Option<SecretFailure> {
        self.declared
            .iter()
            .filter(|declared| matches!(declared.fallback, Fallback::Required))
            .find(|declared| {
                missing
                    .iter()
                    .any(|read| read.variable() == declared.name.as_str())
            })
            .map(|declared| self.failure(declared, SecretProblem::NotGranted, manifest))
    }

    /// Returns the failure of every required variable that `reason`
    /// keeps from being read, such as a secret grant file that cannot be
    /// read, or `None` when the unit reads no reference.
    pub(crate) fn unreadable(&self, reason: &str, manifest: &Manifest) -> Option<SecretFailure> {
        self.declared
            .iter()
            .filter(|declared| declared.source.reference().is_some())
            .find(|declared| matches!(declared.fallback, Fallback::Required))
            .map(|declared| {
                self.failure(
                    declared,
                    SecretProblem::Unavailable {
                        reason: reason.to_owned(),
                    },
                    manifest,
                )
            })
    }

    /// Returns the failure of `declared` with `problem`.
    fn failure(
        &self,
        declared: &Declared,
        problem: SecretProblem,
        manifest: &Manifest,
    ) -> SecretFailure {
        SecretFailure {
            unit: self.unit.clone(),
            variable: declared.name.as_str().to_owned(),
            source: declared.source.clone(),
            file: declared.chosen_by.clone(),
            problem,
            sign_in_table: sign_in_table(manifest, declared.name.as_str()),
            keychain: None,
        }
    }

    /// Reads the value of each variable through `resolvers` by `deadline`,
    /// for the workspace whose stable id is `id`. A reference that
    /// `granted` lacks is never read. A variable whose value cannot be read
    /// takes its default, or stays unset when it is optional, with a
    /// warning that names it; any other fails the unit. `manifest` gives
    /// the sign-in of a failure.
    pub(crate) fn resolve(
        &self,
        id: &WorkspaceId,
        resolvers: &[&dyn Resolver],
        host: &HostReader<'_>,
        granted: &[SecretRead],
        deadline: Instant,
        manifest: &Manifest,
    ) -> Resolved {
        let mut hosted = sources::read(host, &self.declared, granted, deadline);
        let allowed: BTreeSet<&str> = granted.iter().map(SecretRead::reference).collect();
        let guards: Vec<Guarded<'_>> = resolvers
            .iter()
            .map(|inner| Guarded {
                inner: *inner,
                allowed: &allowed,
            })
            .collect();
        let caller = Bindings::new();
        let workspace = keychain_workspace(id);
        let app = keychain_app(&self.unit);
        let places = Places::new(self.source.clone()).workspace(
            workspace.clone(),
            app.clone(),
            self.source.clone(),
        );
        let mut context = Context::new(places, &caller, deadline);
        for guard in &guards {
            context = context.resolver(guard);
        }
        let mut resolution = resolve(&self.spec, Mode::Local, &context);
        let mut values = Vec::new();
        let mut notes = self.notes.clone();
        for declared in &self.declared {
            let problem = if let Some(read) = hosted.remove(declared.name.as_str()) {
                match read {
                    Ok(secret) => {
                        values.push((declared.name.as_str().to_owned(), secret));
                        continue;
                    }
                    Err(problem) => problem,
                }
            } else if let Some(Bound::Secret(secret)) = resolution.bindings.get(&declared.name) {
                values.push((declared.name.as_str().to_owned(), secret.duplicate()));
                continue;
            } else if declared
                .source
                .reference()
                .is_some_and(|reference| !allowed.contains(&*reference))
            {
                SecretProblem::NotGranted
            } else {
                let index = resolution
                    .failures
                    .iter()
                    .position(|failure| failure.name == declared.name);
                match index {
                    Some(index) => SecretProblem::Unavailable {
                        reason: describe(&resolution.failures.swap_remove(index).problem, declared),
                    },
                    // An optional variable that no store holds stays
                    // unset, as starmap leaves it.
                    None => continue,
                }
            };
            match &declared.fallback {
                Fallback::Required => {
                    let mut failure = self.failure(declared, problem, manifest);
                    if declared.source == SecretSource::Saved {
                        failure.keychain = Some(KeychainItem {
                            service: format!("starmap.{}", workspace.as_str()),
                            account: format!("{}/{}", app.as_str(), declared.name.as_str()),
                        });
                    }
                    return Resolved::Failed(failure);
                }
                Fallback::Default(default) => {
                    values.push((declared.name.as_str().to_owned(), default.duplicate()));
                    notes.push(self.fell_back(declared, &problem, "started it with the default"));
                }
                Fallback::Optional => {
                    notes.push(self.fell_back(declared, &problem, "left it unset"));
                }
            }
        }
        Resolved::Ready { values, notes }
    }

    /// Returns the warning that `declared` fell back, as `did` says,
    /// because of `problem`.
    fn fell_back(&self, declared: &Declared, problem: &SecretProblem, did: &str) -> ProcessNote {
        let why = problem.why(&declared.source);
        let from = declared.source.described();
        ProcessNote::SecretDefaulted {
            variable: declared.name.as_str().to_owned(),
            message: format!(
                "could not read the secret {} from {from}, because {why}, so mxv {did}",
                declared.name.as_str()
            ),
        }
    }
}

/// What [`UnitSecrets::resolve`] read for one unit.
#[derive(Debug)]
pub(crate) enum Resolved {
    /// The unit starts with these values, and with a warning for each
    /// variable that fell back.
    Ready {
        /// The value of each variable that has one.
        values: Vec<(String, Secret)>,
        /// One warning for each variable that fell back.
        notes: Vec<ProcessNote>,
    },
    /// A required variable has no value, so the unit does not start.
    Failed(SecretFailure),
}

/// Returns why `problem` left `declared` without a value, in a clause that
/// holds no value.
fn describe(problem: &ResolveProblem, declared: &Declared) -> String {
    let keychain = !matches!(declared.source, SecretSource::Reference { .. });
    match problem {
        ResolveProblem::NoResolver if keychain && !cfg!(target_os = "macos") => {
            KEYCHAIN_ONLY_ON_MACOS.to_owned()
        }
        ResolveProblem::Secret(error) => describe_secret(error, keychain).to_owned(),
        ResolveProblem::Deadline => format!(
            "the stores did not answer within {} seconds",
            SECRET_WAIT.as_secs()
        ),
        ResolveProblem::Unbound => "the login Keychain holds no value saved for it".to_owned(),
        ResolveProblem::NoResolver => "no store reads it".to_owned(),
        // A problem of providers or places, or one that a later
        // starmap-resolve adds, has no words of mxv's own.
        ResolveProblem::NoProvider(_)
        | ResolveProblem::Provider(_)
        | ResolveProblem::NoPlace(_)
        | _ => "starmap could not resolve it".to_owned(),
    }
}

/// The reason mxv gives for a generated or saved variable off macOS.
const KEYCHAIN_ONLY_ON_MACOS: &str =
    "the Keychain, which keeps generated and saved secrets, exists only on macOS";

/// Returns why `error` left a variable without a value, in words of mxv's
/// own that hold no value, no reference and no text of a store or a
/// program. `keychain` says whether the login Keychain keeps the variable.
fn describe_secret(error: &SecretError, keychain: bool) -> &'static str {
    match error {
        SecretError::Unsupported if keychain && !cfg!(target_os = "macos") => {
            KEYCHAIN_ONLY_ON_MACOS
        }
        SecretError::Locked => "the secret store is locked",
        SecretError::NotFound => "the secret store has no such item or field",
        SecretError::Denied => "access to the secret store was refused",
        SecretError::Unsupported => "no resolver handles this secret",
        SecretError::Deadline => "the secret store did not answer in time",
        // starmap-resolve reads the Keychain in-process, and its error
        // holds only the Security framework's text or fixed words. mxv
        // still names it in words of its own, so that a later
        // starmap-resolve cannot print more.
        SecretError::Program(_) if keychain => "the login Keychain could not return it",
        SecretError::Program(error) => describe_one_password(error),
        // This arm exists only because SecretError is #[non_exhaustive],
        // so mxv must match variants that a later starmap-resolve adds. Such
        // a variant may hold any text, so mxv never prints it.
        _ => "the secret store could not return it",
    }
}

/// Returns why the 1Password CLI left a variable without a value, as
/// `error` from starmap-resolve says, in words of mxv's own.
///
/// The words are chosen by the kind of `error` and, for output that `op`
/// should not have printed, by the fixed words that starmap-resolve starts
/// its own message with. Nothing of the message reaches the words, because
/// `op inject` copies one failure to every reference of its batch, and the
/// last line that `op` printed can quote another variable's reference. The
/// words name only commands that print no secret value, because `op read`
/// on another variable's good reference prints that secret's value.
fn describe_one_password(error: &io::Error) -> &'static str {
    // The spawn of `op` failed, which starmap-resolve passes on as the
    // error of the spawn.
    if error.kind() == io::ErrorKind::NotFound {
        return "mxv found no 1Password CLI, `op`, on PATH; install it and sign in to it";
    }
    if error.kind() == io::ErrorKind::PermissionDenied {
        return "mxv could not start the 1Password CLI, `op`; check that the `op` on PATH is a program you can run";
    }
    if error.kind() != io::ErrorKind::InvalidData {
        return ONE_PASSWORD_FAILED;
    }
    let message = error.to_string();
    let says = |starts: &[&str]| starts.iter().any(|start| message.starts_with(start));
    if says(&[
        "op read printed text that is not UTF-8",
        "op inject printed text that is not UTF-8",
    ]) {
        "the 1Password CLI printed a value that is not UTF-8 text for this reference or another one read with it; check that each reference names a text field"
    } else if says(&["op read printed more than ", "op inject printed more than "]) {
        "the 1Password CLI printed more than mxv reads for one secret, 64 KiB, for this reference or another one read with it"
    } else if says(&["op inject printed output that does not hold each of its markers"]) {
        "the 1Password CLI printed output that mxv could not split into one value for each reference; update the 1Password CLI"
    } else {
        ONE_PASSWORD_FAILED
    }
}

/// The reason mxv gives when the 1Password CLI fails for a reason it does
/// not recognise. The checks it names print no field of an item in their
/// default table output: `op vault list` prints vault names, and `op item
/// list` prints item titles. With `--format json`, or with `OP_FORMAT=json`
/// set, `op item list` also prints each item's additional information,
/// which for a Login item is its username. It names no `op item get`,
/// because that command prints each field that is not of the concealed
/// type, and every field in JSON output or from an `op` older than 2.30.
const ONE_PASSWORD_FAILED: &str = "the 1Password CLI failed for this reference or another one read with it; check that the vault and item each reference names exist and that you can open them, with commands that print no field of an item in their default output, such as `op vault list` and `op item list --vault <vault>`";

/// Returns why the login Keychain refused to delete a workspace's items,
/// as `error` says, in words of mxv's own that hold no text of the
/// Keychain.
fn describe_forget(error: &SecretError) -> &'static str {
    match error {
        SecretError::Locked | SecretError::Denied | SecretError::Deadline => {
            describe_secret(error, true)
        }
        // This arm also takes the variants that a later starmap-resolve
        // adds, whose text mxv never prints.
        SecretError::NotFound | SecretError::Unsupported | SecretError::Program(_) | _ => {
            "the login Keychain could not delete them"
        }
    }
}

/// Returns the refusal of the Keychain to delete the items of the
/// workspace whose stable id is `id`, for `error`.
fn keychain_refused(id: &WorkspaceId, error: &SecretError) -> Error {
    Error::KeychainRefused {
        service: keychain_service(id),
        reason: describe_forget(error).to_owned(),
    }
}

/// Returns the name of the `[secrets.*]` table of `manifest` that is named
/// after `variable`, in any case. It matches by name only, so a table that
/// belongs to another variable never names this one's sign-in.
fn sign_in_table(manifest: &Manifest, variable: &str) -> Option<String> {
    manifest
        .secrets
        .keys()
        .find(|name| name.eq_ignore_ascii_case(variable))
        .cloned()
}

/// A resolver that hands each lookup to `inner`, except a reference that
/// `allowed` lacks, which it refuses without reading, so an ungranted
/// reference never reaches a store.
struct Guarded<'a> {
    /// The resolver that reads.
    inner: &'a dyn Resolver,
    /// The references that a person granted.
    allowed: &'a BTreeSet<&'a str>,
}

impl Guarded<'_> {
    /// Reports whether `lookup` names a reference that no person granted.
    fn refuses(&self, lookup: &Lookup<'_>) -> bool {
        match lookup {
            Lookup::Reference { reference, .. } => {
                !self.allowed.contains(reference_text(reference).as_str())
            }
            // mxv reads no reference for these, so they need no grant.
            Lookup::Generated { .. } | Lookup::Saved { .. } | _ => false,
        }
    }
}

/// Returns the text of `reference`, as the grant file writes it.
fn reference_text(reference: &SecretRef) -> String {
    match reference {
        SecretRef::OnePassword(reference) => reference.to_string(),
        // starmap marks the reference non-exhaustive, and mxv grants no
        // reference of a store it does not know.
        _ => String::new(),
    }
}

impl Resolver for Guarded<'_> {
    fn prepare(&self, lookups: &[Lookup<'_>], deadline: Instant) {
        let allowed: Vec<Lookup<'_>> = lookups
            .iter()
            .filter(|lookup| !self.refuses(lookup))
            .copied()
            .collect();
        self.inner.prepare(&allowed, deadline);
    }

    fn finish(&self) {
        self.inner.finish();
    }

    fn resolve(&self, lookup: Lookup<'_>, deadline: Instant) -> Result<Secret, SecretError> {
        if self.refuses(&lookup) {
            return Err(SecretError::Denied);
        }
        self.inner.resolve(lookup, deadline)
    }
}

/// Returns the starmap workspace name that the Keychain keeps the values of
/// the workspace whose stable id is `id` under: `mxv-<id>`, so its service
/// is `starmap.mxv-<id>`. A starmap name starts with a letter, and a stable
/// id may start with a digit, so the name has the prefix.
pub(crate) fn keychain_workspace(id: &WorkspaceId) -> starmap_resolve::WorkspaceName {
    let app = starmap_resolve::AppName::of_dir(Path::new(&format!("mxv-{}", id.as_str())));
    starmap_resolve::WorkspaceName::from(&app)
}

/// Returns the app of the unit `unit` in its Keychain accounts. A unit
/// name that is already an app name is kept. Any other, such as `web_api`,
/// which starmap would write as `web-api`, gets a suffix of the first 8 hex
/// digits of the SHA-256 of the name, so units `web_api` and `web-api` of
/// one workspace keep separate values.
pub(crate) fn keychain_app(unit: &str) -> starmap_resolve::AppName {
    let app = starmap_resolve::AppName::of_dir(Path::new(unit));
    if app.as_str() == unit {
        return app;
    }
    let digest = Sha256::digest(unit.as_bytes());
    let suffix: String = digest
        .iter()
        .take(4)
        .map(|byte| format!("{byte:02x}"))
        .collect();
    starmap_resolve::AppName::of_dir(Path::new(&format!("{}-{suffix}", app.as_str())))
}

/// Returns the Keychain service of the workspace whose stable id is `id`.
#[must_use]
pub fn keychain_service(id: &WorkspaceId) -> String {
    format!("starmap.{}", keychain_workspace(id).as_str())
}

/// Deletes the Keychain items of the workspace whose stable id is `id`,
/// which `mxv remove` calls before it deletes the workspace's record and
/// `mxv remove --archived` calls before it deletes the archive's record,
/// and returns how many it deleted. `place` says which Keychain holds them:
/// the login Keychain, or the directory that a test names in its place. A
/// platform without a Keychain holds none.
///
/// # Errors
///
/// Returns [`Error::KeychainRefused`] when the Keychain refuses, such as
/// when it is locked or the person refuses its prompt. Some items may then
/// be gone, and a second call deletes the rest.
pub fn forget_keychain(place: &KeychainPlace, id: &WorkspaceId) -> Result<usize, Error> {
    let workspace = keychain_workspace(id);
    let forgotten = match place {
        KeychainPlace::Scratch(dir) => ScratchKeychain::new(dir).forget(&workspace),
        KeychainPlace::Login => Keychain::new().forget(&workspace),
    };
    match forgotten {
        Ok(count) => Ok(count),
        Err(SecretError::Unsupported) => Ok(0),
        Err(error) => Err(keychain_refused(id, &error)),
    }
}

/// Returns the resolver of generated values and saved secrets at `place`.
fn keychain_at(place: &KeychainPlace) -> Box<dyn Resolver> {
    match place {
        KeychainPlace::Scratch(dir) => Box::new(ScratchKeychain::new(dir)),
        KeychainPlace::Login => Box::new(Keychain::new()),
    }
}

/// The stores that `up` reads secrets from, built for each `up` from mxv's
/// environment. [`SecretStores::system`] reads 1Password through
/// starmap's agent and `op`, and keeps generated values in the Keychain
/// that its [`KeychainPlace`] names.
#[derive(Clone)]
pub(crate) struct SecretStores(std::sync::Arc<MakeResolvers>);

/// A function that builds the resolvers for the environment that mxv's
/// `main` read.
type MakeResolvers = dyn Fn(&CallerEnvironment) -> Vec<Box<dyn Resolver>> + Send + Sync;

impl std::fmt::Debug for SecretStores {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("SecretStores")
    }
}

impl Default for SecretStores {
    fn default() -> Self {
        Self::system(KeychainPlace::Login)
    }
}

impl SecretStores {
    /// Returns the stores of the machine: 1Password, read through
    /// starmap's agent when one runs and through `op` otherwise, and the
    /// Keychain at `place`.
    pub(crate) fn system(place: KeychainPlace) -> Self {
        Self(std::sync::Arc::new(move |caller| {
            vec![one_password(caller), keychain_at(&place)]
        }))
    }

    /// Returns the resolvers for `caller`, the environment that mxv's
    /// `main` read.
    pub(crate) fn resolvers(&self, caller: &CallerEnvironment) -> Vec<Box<dyn Resolver>> {
        (self.0)(caller)
    }
}

/// Returns the resolver of 1Password for `caller`: starmap's agent, which
/// keeps values that `op` read and reads a miss with `op`, when the `op`
/// program lies on the caller's `PATH`, `OP_ACCOUNT` names an account and
/// the agent's socket is the person's own, and otherwise `op` alone. The
/// agent is never started here, so a resolution that finds none reads
/// from `op`.
fn one_password(caller: &CallerEnvironment) -> Box<dyn Resolver> {
    let program = op_program(caller);
    agent(&program, caller).unwrap_or_else(|| Box::new(starmap_resolve::OnePassword::new(program)))
}

/// Returns the `op` that mxv runs: the first executable `op` in an
/// absolute directory of the caller's `PATH`, or, when there is none, an
/// absolute path that holds none, whose start fails as an `op` that is not
/// on `PATH` does. It never names the bare `op`, which a start would look
/// up through a relative directory of `PATH` too.
pub(super) fn op_program(caller: &CallerEnvironment) -> PathBuf {
    crate::host_binary::find_program(&caller.path_dirs(), OP)
        .unwrap_or_else(|| PathBuf::from(MISSING_OP))
}

/// The path that [`op_program`] gives when no `op` is found, which no
/// machine holds.
const MISSING_OP: &str = "/nonexistent/mxv-found-no-op/op";

/// Returns starmap's agent for `program` and `caller`, or `None` when it
/// cannot be used, as [`one_password`] says.
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn agent(program: &Path, caller: &CallerEnvironment) -> Option<Box<dyn Resolver>> {
    use starmap_resolve::agent::{Agent, AgentClient, AgentSocket, CacheScope};
    let scope = CacheScope::new(program.to_path_buf(), caller.one_password()).ok()?;
    let socket = AgentSocket::for_user().ok()?;
    Some(Box::new(Agent::new(AgentClient::new(socket), scope)))
}

/// Returns `None`, because starmap's agent runs only on macOS and Linux.
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn agent(_program: &Path, _caller: &CallerEnvironment) -> Option<Box<dyn Resolver>> {
    None
}

/// The values of each unit's secret variables, which [`WithSecrets`]
/// gives phase when it starts the unit. They live only in memory, and each
/// is zeroed when it is dropped.
#[derive(Debug, Default)]
pub(crate) struct SecretValues {
    /// The values of each app, by variable name.
    values: BTreeMap<AppName, Vec<(String, Secret)>>,
}

impl SecretValues {
    /// Keeps `values` for `app`.
    pub(crate) fn insert(&mut self, app: AppName, values: Vec<(String, Secret)>) {
        self.values.insert(app, values);
    }
}

/// The environment source of `up`: the manifest's values of each process,
/// with the values of its secret variables added.
pub(crate) struct WithSecrets<'a> {
    /// The manifest's values.
    pub(crate) manifest: &'a ManifestEnvironment,
    /// The secrets.
    pub(crate) secrets: &'a SecretValues,
    /// The apps whose secrets mxv did not read, because phase was to leave
    /// them running, each with one secret variable it declares. phase
    /// resolves an environment for such an app only when its process ended
    /// after mxv asked, and then the app is refused, so that `up` fails and
    /// the next `up` reads its secrets.
    pub(crate) unread: &'a BTreeMap<AppName, String>,
}

impl EnvironmentSource for WithSecrets<'_> {
    fn resolve(
        &self,
        app: &AppName,
        process: &ProcessName,
        deadline: Instant,
    ) -> Result<Box<dyn AppliedEnvironment>, EnvironmentError> {
        if let Some(variable) = self.unread.get(app) {
            return Err(EnvironmentError::new(
                variable.clone(),
                "mxv".to_owned(),
                format!(
                    "mxv read no secret of {app}, because it was running when `up` began; run `mxv up` again to read them"
                )
                .into(),
            ));
        }
        let base = self.manifest.resolve(app, process, deadline)?;
        let secrets = self
            .secrets
            .values
            .get(app)
            .map(|values| {
                values
                    .iter()
                    .map(|(name, secret)| (name.clone(), secret.duplicate()))
                    .collect()
            })
            .unwrap_or_default();
        Ok(Box::new(AppliedSecrets { base, secrets }))
    }
}

/// The resolved variables of one process with its secrets.
struct AppliedSecrets {
    /// The manifest's values.
    base: Box<dyn AppliedEnvironment>,
    /// The secrets, by variable name, which replace a manifest value of the
    /// same name.
    secrets: Vec<(String, Secret)>,
}

impl AppliedSecrets {
    /// Returns the secret `name`, if the process has one.
    fn secret(&self, name: &str) -> Option<&Secret> {
        self.secrets
            .iter()
            .find(|(known, _)| known == name)
            .map(|(_, secret)| secret)
    }
}

impl AppliedEnvironment for AppliedSecrets {
    fn names(&self) -> BTreeSet<String> {
        let mut names = self.base.names();
        names.extend(self.secrets.iter().map(|(name, _)| name.clone()));
        names
    }

    fn expires_at(&self) -> Option<SystemTime> {
        self.base.expires_at()
    }

    /// Returns SHA-256 over `key`, the manifest values' own digest under
    /// `key`, and each secret's name and value, each followed by a zero
    /// byte.
    fn digest(&self, key: &[u8; 32]) -> [u8; 32] {
        let mut hasher = Sha256::new();
        hasher.update(key);
        hasher.update(self.base.digest(key));
        for (name, secret) in &self.secrets {
            hasher.update(name.as_bytes());
            hasher.update([0]);
            hasher.update(secret.expose().as_bytes());
            hasher.update([0]);
        }
        hasher.finalize().into()
    }

    fn apply_as(&self, command: &mut Command, reference: &dyn Fn(&str) -> Option<String>) {
        self.base.apply_as(command, &|name| {
            if self.secret(name).is_some() {
                None
            } else {
                reference(name)
            }
        });
        for (name, secret) in &self.secrets {
            if let Some(reference) = reference(name) {
                command.env(reference, secret.expose());
            }
        }
    }

    fn write_value(&self, name: &str, out: &mut dyn io::Write) -> io::Result<()> {
        match self.secret(name) {
            Some(secret) => out.write_all(secret.expose().as_bytes()),
            None => self.base.write_value(name, out),
        }
    }
}
