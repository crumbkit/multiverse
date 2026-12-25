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
//! before the first build of the command, under the deadline that the
//! command's [`Unlock`] gives. The values stay in memory, in
//! [`SecretValues`], until phase starts the unit through [`WithSecrets`], the environment source that adds them to
//! the manifest's own. A value that cannot be read leaves only its unit
//! out: a variable that is optional stays unset, with a warning, and any
//! other fails the unit with a [`SecretFailure`]. A secret that the
//! manifest's `env` writes a value for fails its unit the same way,
//! before any build, and the value never reaches the unit. starmap 0.4.3 refuses a
//! default on a secret or generated variable, so no variable that mxv
//! reads here takes a default, and the branch of [`Fallback`](declared::Fallback) that would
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

use std::collections::BTreeMap;
use std::time::Duration;

use starmap::Source;

use super::{Inputs, Unrunnable, provided};
use crate::manifest::Process;
use crate::needs::{SecretKind, SecretVariable};

mod applied;
mod consumer;
mod declared;
mod problem;
mod read_as;
mod renewed;
mod reparsed;
mod scratch;
mod sources;
mod stores;
mod task;
#[cfg(test)]
mod tests;
mod unit_secrets;
mod unlock;
mod withdrawn;

pub(crate) use applied::{SecretValues, WithSecrets};
pub use consumer::{Consumer, TaskConsumer};
use declared::of_spec;
#[cfg(test)]
use declared::{Chosen, Declared, Fallback};
pub(crate) use declared::{of_unit, set_in_manifest};
#[cfg(test)]
use problem::describe;
pub use problem::{KeychainItem, SecretFailure, SecretProblem};
pub(crate) use read_as::{Allowed, ReadAs};
pub(crate) use renewed::renew;
#[cfg(test)]
use reparsed::with_chosen;
pub use scratch::KeychainPlace;
pub(crate) use sources::HostReader;
pub use sources::{SecretSource, SourceFailure};
pub(crate) use stores::{SecretStores, reads_one_password};
pub use stores::{forget_keychain, keychain_service};
#[cfg(test)]
use stores::{op_program, reference_text};
pub use task::TaskSecrets;
pub(crate) use task::of_task;
pub use unit_secrets::AskedSecret;
pub(crate) use unit_secrets::{Resolved, UnitSecrets};
pub(crate) use unlock::Unlock;
pub use unlock::spoken;

/// How long `gh` and `aws` together may take to give one unit its secrets,
/// and then how long the other stores may take, once 1Password answered the
/// command. A unit whose secrets pass it fails alone. It is also how long
/// all units together wait for the unlock of 1Password when no person can
/// answer at the terminal.
pub const SECRET_WAIT: Duration = Duration::from_secs(20);

/// How long all units of a command together wait for a person at the
/// terminal to unlock 1Password. A host passes it to
/// [`Runs::with_unlock_wait`](crate::Runs::with_unlock_wait) when a person
/// can answer.
pub const UNLOCK_WAIT: Duration = Duration::from_secs(120);

/// The store of a secret whose bind names a 1Password reference.
pub const ONE_PASSWORD: &str = "1password";

/// The store of a generated value and of a secret without a bind.
pub const KEYCHAIN: &str = "keychain";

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
