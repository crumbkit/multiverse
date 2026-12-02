//! The recovery, fields and message of a unit that did not start because
//! one of its secrets could not be read.

use std::fmt;

use crumbkit::{Call, Field, Recovery, Then};
use multiverse::{SecretFailure, SecretProblem};

use crate::failures::shown;

/// Returns the recovery of [`RunFailure::Secret`] for `failure` in the
/// workspace `workspace`. Only a person at a terminal can grant a
/// reference, because `up` asks there. A store that could not give the
/// value, when a `[secrets.*]` table is named after the variable, is signed
/// in to the way the person normally does, or as the repository's owner
/// says. The recovery names the table and never sends the reader to its
/// `sign_in`, which a repository can write as a command that prints a
/// secret and no person approved. A secret without a bind is saved in the login
/// Keychain with the `security` command that names its service and
/// account, which asks for the value.
pub(super) fn secret_recovery(workspace: &str, failure: &SecretFailure) -> Recovery {
    let up = Call::new(&["up"])
        .value("workspace", workspace)
        .value("processes", &failure.unit);
    match (&failure.problem, &failure.sign_in_table) {
        (SecretProblem::NotGranted, _) => Recovery::Terminal(up),
        (SecretProblem::SetInManifest, _) => Recovery::after(
            format!(
                "remove {} from the env of the process {} in mxv.toml, so mxv reads it from {}",
                failure.variable,
                failure.unit,
                failure.source.store()
            ),
            Then::Run(up),
        ),
        (_, Some(table)) => Recovery::after(
            format!(
                "sign in to {}, the secret store of `[secrets.{table}]`, the way you normally do, or ask the repository's owner how",
                failure.source.store()
            ),
            Then::Run(up),
        ),
        (_, None) if failure.keychain.is_some() => {
            let save = failure
                .keychain
                .as_ref()
                .map(multiverse::KeychainItem::save_command)
                .unwrap_or_default();
            Recovery::after(
                format!(
                    "save the value of {} in the login Keychain with `{save}`, which asks for it, and allow mxv to read it if the Keychain asks",
                    failure.variable
                ),
                Then::Run(up),
            )
        }
        (_, None) => Recovery::after(
            format!(
                "make {} give the value of {}",
                failure.source.store(),
                failure.variable
            ),
            Then::Run(up),
        ),
    }
}

/// Returns the fields of [`RunFailure::Secret`]: the workspace, the unit,
/// the variable, its store and reference, the file that declares it, and
/// the name of the `[secrets.*]` table whose `sign_in` signs in to the
/// store when there is one, and the Keychain service and account of a
/// secret without a bind. None holds a value or a `sign_in`.
pub(super) fn secret_fields<'a>(workspace: &'a str, failure: &'a SecretFailure) -> Vec<Field<'a>> {
    let mut fields = vec![
        Field::new("workspace", workspace),
        Field::new("unit", &failure.unit),
        Field::new("variable", &failure.variable),
        Field::new("store", failure.source.store()),
    ];
    if let Some(reference) = failure.source.reference() {
        fields.push(Field::new("reference", reference));
    }
    fields.push(Field::new("file", shown(&failure.file)));
    if let Some(table) = &failure.sign_in_table {
        fields.push(Field::new("sign_in_table", table));
    }
    if let Some(item) = &failure.keychain {
        fields.push(Field::new("keychain_service", &item.service));
        fields.push(Field::new("keychain_account", &item.account));
    }
    fields
}

/// Writes the message of [`RunFailure::Secret`].
pub(super) fn fmt_secret(
    formatter: &mut fmt::Formatter<'_>,
    failure: &SecretFailure,
) -> fmt::Result {
    let SecretFailure {
        unit,
        variable,
        source,
        file,
        problem,
        ..
    } = failure;
    let from = match (source.reference(), &failure.keychain) {
        (Some(reference), _) => format!("{reference} in {}", source.store()),
        (None, Some(item)) => format!(
            "the login Keychain item of service {} and account {}",
            item.service, item.account
        ),
        (None, None) => format!("the Keychain item of {variable}"),
    };
    match problem {
        SecretProblem::NotGranted => write!(
            formatter,
            "no person granted the unit {unit} the secret {variable} from {from}, which {} names, so mxv did not start {unit}",
            shown(file)
        ),
        SecretProblem::Unavailable { reason } => write!(
            formatter,
            "mxv could not read the secret {variable} of the unit {unit} from {from}, which {} names, because {reason}, so mxv did not start {unit}",
            shown(file)
        ),
        SecretProblem::SetInManifest => write!(
            formatter,
            "the env of the unit {unit} in mxv.toml writes a value for {variable}, which {} declares a secret, so mxv did not start {unit}; remove {variable} from the env so mxv reads it from {from}",
            shown(file)
        ),
        _ => write!(
            formatter,
            "mxv could not read the secret {variable} of the unit {unit} from {from}, so mxv did not start {unit}"
        ),
    }
}
