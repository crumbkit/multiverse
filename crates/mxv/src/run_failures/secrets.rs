//! The recovery, fields and message of a unit that did not start because
//! one of its secrets could not be read.

use std::fmt;

use crumbkit::{Call, Field, Recovery, Then};
use multiverse::{HostSource, SecretFailure, SecretProblem, SecretSource, printable};

use crate::failures::shown;
use crate::question::seen;

/// A unit that `up` or `restart` left out because one of its secrets could
/// not be read, with the `sign_in` of the `[secrets.*]` table named after
/// the variable when a person approved it with the table's check.
#[derive(Debug)]
pub(crate) struct Withheld {
    /// The unit, the variable and why, which holds no value.
    pub(crate) failure: SecretFailure,
    /// The table's `sign_in`, set only when the store could not give the
    /// value and the workspace's approvals cover the table's current check
    /// and `sign_in`.
    pub(crate) sign_in: Option<String>,
}

/// Returns the recovery of [`RunFailure::Secret`] for `failure` in the
/// workspace `workspace`. Only a person at a terminal can grant a
/// reference, because `up` asks there. A store that could not give the
/// value, when a `[secrets.*]` table is named after the variable, is signed
/// in to with the table's `sign_in` when a person approved it, and
/// otherwise the way the person normally does, or as the repository's
/// owner says. A secret without a bind is saved in the login Keychain with
/// the `security` command that names its service and account, which asks
/// for the value. A `[secrets.*]` table's source that gave no value is
/// fixed with mxv's own words for that source, such as its sign-in.
pub(super) fn secret_recovery(workspace: &str, withheld: &Withheld) -> Recovery {
    let failure = &withheld.failure;
    let up = Call::new(&["up"])
        .value("workspace", workspace)
        .value("processes", &failure.unit);
    match (&failure.problem, &failure.sign_in_table) {
        (SecretProblem::NotGranted, _) => Recovery::Terminal(up),
        (SecretProblem::Source(kind), _) => Recovery::after(
            if let SecretSource::Host(host) = &failure.source {
                printable(&kind.remedy(host, &failure.variable))
            } else {
                format!("make the source of {} give its value", failure.variable)
            },
            Then::Run(up),
        ),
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
            match &withheld.sign_in {
                Some(sign_in) => format!(
                    "sign in with `{}`, the sign_in of `[secrets.{table}]` that you approved",
                    printable(sign_in)
                ),
                None => format!(
                    "sign in to {}, the secret store of `[secrets.{table}]`, the way you normally do, or ask the repository's owner how",
                    failure.source.store()
                ),
            },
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
/// store when there is one, with its `sign_in` when a person approved it,
/// and the Keychain service and account of a secret without a bind. None
/// holds a value or an unapproved `sign_in`.
pub(super) fn secret_fields<'a>(workspace: &'a str, withheld: &'a Withheld) -> Vec<Field<'a>> {
    let failure = &withheld.failure;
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
    if let Some(sign_in) = &withheld.sign_in {
        fields.push(Field::new("sign_in", sign_in));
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
        _ if matches!(source, SecretSource::Host(_)) => source.described(),
        (Some(reference), _) => format!("{reference} in {}", source.store()),
        (None, Some(item)) => format!(
            "the login Keychain item of service {} and account {}",
            item.service, item.account
        ),
        (None, None) => format!("the Keychain item of {variable}"),
    };
    let from = printable(&from);
    match problem {
        SecretProblem::NotGranted => write!(
            formatter,
            "no person granted the unit {unit} the secret {variable} from {from}, which {} names, so mxv did not start {unit}",
            seen(file)
        ),
        SecretProblem::Unavailable { reason } => write!(
            formatter,
            "mxv could not read the secret {variable} of the unit {unit} from {from}, which {} names, because {}, so mxv did not start {unit}",
            seen(file),
            printable(reason)
        ),
        SecretProblem::Source(kind) => {
            let SecretSource::Host(host) = source else {
                return write!(
                    formatter,
                    "mxv could not read the secret {variable} of the unit {unit} from {from}, so mxv did not start {unit}"
                );
            };
            // A variable of mxv's environment is named by no file of the
            // repository's own, so the message names none.
            let named = if matches!(host, HostSource::Env { .. }) {
                String::new()
            } else {
                format!(", which {} names", seen(file))
            };
            write!(
                formatter,
                "mxv could not read the secret {variable} of the unit {unit} from {from}{named}, because {}, so mxv did not start {unit}",
                kind.reason(host)
            )
        }
        SecretProblem::SetInManifest => write!(
            formatter,
            "the env of the unit {unit} in mxv.toml writes a value for {variable}, which {} declares a secret, so mxv did not start {unit}; remove {variable} from the env so mxv reads it from {from}",
            seen(file)
        ),
        _ => write!(
            formatter,
            "mxv could not read the secret {variable} of the unit {unit} from {from}, so mxv did not start {unit}"
        ),
    }
}
