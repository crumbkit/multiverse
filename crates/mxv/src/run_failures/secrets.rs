//! The recovery, fields and message of a unit that did not start because
//! one of its secrets could not be read.

use std::fmt;

use crumbkit::{Call, Field, FieldValue, Recovery, Then};
use multiverse::{HostSource, SecretFailure, SecretProblem, SecretSource, in_quotes, printable};

use crate::caller::CONTAINER_GOES;
use crate::failures::shown;
use crate::processes::before_builds::origin;
use crate::question::seen;

use super::hints::joined;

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
    /// Whether an earlier command started the unit and it keeps running.
    pub(crate) still_runs: bool,
    /// Whether the command is `mxv restart`.
    pub(crate) restart: bool,
}

impl Withheld {
    /// Returns what mxv did not do with the unit.
    fn left(&self) -> String {
        let unit = &self.failure.consumer;
        if self.still_runs {
            format!("mxv did not restart {unit}, which still runs")
        } else {
            format!("mxv did not start {unit}")
        }
    }

    /// Returns the command that tries the unit again in the workspace
    /// `workspace`: the caller's own when the unit still runs, because `up`
    /// leaves a running unit as it is, and otherwise `mxv up`.
    fn again(&self, workspace: &str) -> Call {
        let restarts = self.restart && self.still_runs;
        let verb: &'static [&'static str] = if restarts { &["restart"] } else { &["up"] };
        Call::new(verb)
            .value("workspace", workspace)
            .value("processes", self.failure.consumer.entry())
    }

    /// Returns each variable whose approval the unit lacks with its store, for
    /// a sentence, such as `TOKEN from 1password`.
    fn wanted(&self) -> String {
        let failure = &self.failure;
        let wanted = |variable: &str, store: &str| format!("{variable} from {}", printable(store));
        let missing = failure.missing.iter();
        let missing: Vec<String> = missing
            .map(|asked| wanted(&asked.variable, &asked.store))
            .collect();
        if missing.is_empty() {
            return wanted(&failure.variable, failure.source.store());
        }
        joined(&missing.iter().map(String::as_str).collect::<Vec<_>>())
    }
}

/// Returns the recovery of [`RunFailure::Secret`] for `failure` in the
/// workspace `workspace`. Only a person gives mxv a secret: at a terminal,
/// where `up` asks for the grant of a reference, by a sign-in to the store,
/// or by saving the value in the login Keychain. The one step for an agent is
/// the `sign_in` of the `[secrets.*]` table named after the variable, when a
/// person approved that text, for that table with its current check and for
/// these repositories, and when the step prints the text as it stands.
/// Otherwise a person signs in the way they normally do, or as the
/// repository's owner says. A table's source that gave no value is fixed with
/// mxv's own words for that source, such as its sign-in, and a store whose
/// program is missing with the installation of that program.
pub(super) fn secret_recovery(workspace: &str, withheld: &Withheld) -> Recovery {
    let failure = &withheld.failure;
    let (unit, variable) = (&failure.consumer, &failure.variable);
    let store = printable(failure.source.store());
    let up = withheld.again(workspace);
    let gives = match (&failure.problem, &failure.sign_in_table, &failure.keychain) {
        // The manifest is a file that an agent can change, and `up` then
        // asks a person for the grant.
        (SecretProblem::SetInManifest, ..) => {
            return Recovery::after(
                format!(
                    "take {variable} out of the env of the process {unit} in mxv.toml, so mxv reads it from {store}; {CONTAINER_GOES}"
                ),
                Then::Run(up),
            );
        }
        // The next command reads the file and the approvals as they are now.
        (SecretProblem::Changed, ..) => {
            return Recovery::after(CONTAINER_GOES.to_owned(), Then::Run(up));
        }
        _ if failure.lacks_program() => {
            "install the 1Password CLI, `op`, so that it is on PATH, and sign in to it".to_owned()
        }
        (SecretProblem::NotGranted, ..) => {
            return Recovery::after(
                format!(
                    "only a person can do this, so do not retry: let a person at a terminal read and answer it, because the command asks that person to let mxv read {} for the unit {unit} in every workspace of the repository, later ones included, and then starts the unit in the workspace {workspace}; {CONTAINER_GOES}",
                    withheld.wanted()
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
            Some(sign_in) if printed_whole(sign_in) => {
                return Recovery::after(
                    format!(
                        "sign in with `{sign_in}`, the sign_in of `[secrets.{table}]` that a person approved; {CONTAINER_GOES}"
                    ),
                    Then::Run(up),
                );
            }
            Some(_) => format!(
                "sign in with the sign_in of `[secrets.{table}]` in the manifest, which holds a character that this text cannot print"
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
            "let a person do this: {gives}, because the command then reads {variable} for the unit {unit} of the workspace {workspace}; {CONTAINER_GOES}"
        ),
        Then::Terminal(up),
    )
}

/// Reports whether a step can print `sign_in` between backticks without a
/// change, so what runs is what the person approved.
fn printed_whole(sign_in: &str) -> bool {
    printable(sign_in) == sign_in && !sign_in.contains('`')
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
        Field::new("unit", failure.consumer.entry()),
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
    if !failure.missing.is_empty() {
        let missing = failure.missing.iter().map(|asked| &asked.variable);
        fields.push(Field::new("missing", FieldValue::list(missing)));
    }
    fields
}

/// Writes the message of [`RunFailure::Secret`].
pub(super) fn fmt_secret(formatter: &mut fmt::Formatter<'_>, withheld: &Withheld) -> fmt::Result {
    let failure = &withheld.failure;
    let left = withheld.left();
    let SecretFailure {
        consumer: unit,
        variable,
        source,
        file,
        problem,
        ..
    } = failure;
    let from = match (source.reference(), &failure.keychain) {
        _ if matches!(source, SecretSource::Host(_)) => source.described(),
        (Some(reference), _) => format!("{} in {}", in_quotes(&reference), source.store()),
        (None, Some(item)) => format!(
            "the login Keychain item of service {} and account {}",
            item.service, item.account
        ),
        (None, None) => format!("the Keychain item of {variable}"),
    };
    let from = printable(&from);
    match problem {
        SecretProblem::NotGranted => {
            write!(
                formatter,
                "no person granted the unit {unit} the secret {variable} from {from}, which {} names",
                seen(file)
            )?;
            let others = failure.missing.iter();
            for asked in others.filter(|asked| asked.variable != *variable) {
                write!(
                    formatter,
                    ", or the secret {} from {}, which {} names",
                    asked.variable,
                    origin(&asked.source),
                    seen(&asked.file)
                )?;
            }
            write!(formatter, ", so {left}")
        }
        SecretProblem::Changed => write!(
            formatter,
            "the secrets that {} declares for the unit {unit}, or their approvals, changed after mxv read them, so {left}",
            seen(file)
        ),
        SecretProblem::Unavailable { reason } => write!(
            formatter,
            "mxv could not read the secret {variable} of the unit {unit} from {from}, which {} names, because {}, so {left}",
            seen(file),
            printable(reason)
        ),
        SecretProblem::Source(kind) => {
            let SecretSource::Host(host) = source else {
                return write!(
                    formatter,
                    "mxv could not read the secret {variable} of the unit {unit} from {from}, so {left}"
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
                "mxv could not read the secret {variable} of the unit {unit} from {from}{named}, because {}, so {left}",
                kind.reason(host)
            )
        }
        SecretProblem::SetInManifest => write!(
            formatter,
            "the env of the unit {unit} in mxv.toml writes a value for {variable}, which {} declares a secret that mxv reads from {from}, so {left}",
            seen(file)
        ),
        _ => write!(
            formatter,
            "mxv could not read the secret {variable} of the unit {unit} from {from}, so {left}"
        ),
    }
}
