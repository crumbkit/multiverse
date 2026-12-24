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
/// workspace `workspace`. Only a person gives mxv a secret: at a terminal,
/// where `up` asks for the grant of a reference, by a sign-in to the store,
/// or by saving the value in the login Keychain. A store that could not give
/// the value, when a `[secrets.*]` table is named after the variable, is
/// signed in to with the table's `sign_in` when a person approved it, and
/// otherwise the way that person normally does, or as the repository's owner
/// says. A `[secrets.*]` table's source that gave no value is fixed with
/// mxv's own words for that source, such as its sign-in.
pub(super) fn secret_recovery(workspace: &str, withheld: &Withheld) -> Recovery {
    let failure = &withheld.failure;
    let (unit, variable) = (&failure.unit, &failure.variable);
    let store = printable(failure.source.store());
    let up = Call::new(&["up"])
        .value("workspace", workspace)
        .value("processes", unit);
    let gives = match (&failure.problem, &failure.sign_in_table, &failure.keychain) {
        // The manifest is a file that an agent can change, and `up` then
        // asks a person for the grant.
        (SecretProblem::SetInManifest, ..) => {
            return Recovery::after(
                format!(
                    "take {variable} out of the env of the process {unit} in mxv.toml, so mxv reads it from {store}"
                ),
                Then::Run(up),
            );
        }
        (SecretProblem::NotGranted, ..) => {
            return Recovery::after(
                format!(
                    "let a person at a terminal read and answer it, because the command asks that person to let mxv read {variable} from {store} for the unit {unit} of the workspace {workspace}"
                ),
                Then::Terminal(up),
            );
        }
        (SecretProblem::Source(kind), ..) => {
            if let SecretSource::Host(host) = &failure.source {
                printable(&kind.remedy(host, variable))
            } else {
                format!("make the source of {variable} give its value")
            }
        }
        (_, Some(table), _) => match &withheld.sign_in {
            Some(sign_in) => format!(
                "sign in with `{}`, the sign_in of `[secrets.{table}]` that you approved",
                printable(sign_in)
            ),
            None => format!(
                "sign in to {store}, the secret store of `[secrets.{table}]`, the way you normally do, or ask the repository's owner how"
            ),
        },
        (_, None, Some(item)) => format!(
            "save the value of {variable} in the login Keychain with `{}`, which asks for it, and allow mxv to read it if the Keychain asks",
            item.save_command()
        ),
        (_, None, None) => format!("make {store} give the value of {variable}"),
    };
    Recovery::after(
        format!(
            "let a person do this: {gives}, because the command then reads {variable} for the unit {unit} of the workspace {workspace}"
        ),
        Then::Terminal(up),
    )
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
