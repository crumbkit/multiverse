//! The recovery, fields and message of a unit that did not start, or a task
//! that did not run, because one of its secrets could not be read.

use std::fmt;

use crumbkit::{Call, Field, FieldValue, Recovery, Then};
use multiverse::{HostSource, SecretFailure, SecretProblem, SecretSource, in_quotes, printable};

use crate::caller::CONTAINER_GOES;
use crate::failures::shown;
use crate::processes::before_builds::origin;
use crate::question::seen;

use super::TaskCall;
use super::hints::joined;
use super::unrunnable::start_call;

/// A unit that `up` or `restart` left out, or a task that `mxv run` did not
/// run, because one of its secrets could not be read, with the `sign_in` of the `[secrets.*]` table named after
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
    /// Whether the caller gave `--now` to `mxv up` or `mxv restart`.
    pub(crate) now: bool,
    /// The task as the caller named it, or `None` for a unit.
    pub(crate) task: Option<TaskCall>,
}

impl Withheld {
    /// Returns what mxv did not do with the unit or the task.
    fn left(&self) -> String {
        let unit = &self.failure.consumer;
        if unit.task().is_some() {
            "mxv ran nothing".to_owned()
        } else if self.still_runs {
            format!("mxv did not restart {unit}, which still runs")
        } else {
            format!("mxv did not start {unit}")
        }
    }

    /// Returns the command that tries the unit or the task again in the
    /// workspace `workspace`: the caller's own for a task and when the unit still runs, because `up`
    /// leaves a running unit as it is, and otherwise `mxv up`.
    fn again(&self, workspace: &str) -> Call {
        if let Some(task) = &self.task {
            return task.again(workspace);
        }
        let restarts = self.restart && self.still_runs;
        let verb: &'static [&'static str] = if restarts { &["restart"] } else { &["up"] };
        start_call(verb, workspace, self.now).value("processes", self.failure.consumer.entry())
    }

    /// Returns the words after a step that say what the command stops or starts,
    /// or none for a task, whose run touches no container.
    fn goes(&self) -> String {
        if self.task.is_some() {
            String::new()
        } else {
            format!("; {CONTAINER_GOES}")
        }
    }

    /// Returns the step that runs the command again after `repair`, as `then`
    /// says. The words of a task that no command line prints leave the caller
    /// to repeat its own request.
    fn after(&self, repair: String, call: Call, then: fn(Call) -> Then) -> Recovery {
        if self.task.is_some() && !crate::calls::prints(&call) {
            return Recovery::after(repair, Then::Retry);
        }
        Recovery::after(repair, then(call))
    }

    /// Returns each variable whose approval the unit or task lacks with its store, for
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
/// program is missing with the installation of that program. A person approves
/// a task's secret at `mxv grant`.
pub(super) fn secret_recovery(workspace: &str, withheld: &Withheld) -> Recovery {
    let failure = &withheld.failure;
    let (unit, variable) = (&failure.consumer, &failure.variable);
    let goes = withheld.goes();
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
        (SecretProblem::NotGranted, ..) if unit.task().is_some() => {
            return Recovery::after(
                format!(
                    "only a person can do this, so do not retry: let a person at a terminal read and answer it, because the command asks that person to let mxv read {} for {unit}, and to grant all else that the workspace {workspace} waits for, and each grant covers every workspace that contains its repository, later ones included, except that the grant of a workspace's own units and tasks covers that workspace only",
                    withheld.wanted()
                ),
                Then::Terminal(Call::new(&["grant"]).value("workspaces", workspace)),
            );
        }
        (SecretProblem::NotGranted, ..) => {
            return Recovery::after(
                format!(
                    "only a person can do this, so do not retry: let a person at a terminal read and answer it, because the command asks that person to let mxv read {} for the unit {unit}, in every workspace that contains its repository, later ones included, or in the workspace {workspace} only when the unit belongs to that workspace itself, and then starts the unit in the workspace {workspace}; {CONTAINER_GOES}",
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
                return withheld.after(
                    format!(
                        "sign in with `{sign_in}`, the sign_in of `[secrets.{table}]` that a person approved{goes}"
                    ),
                    up,
                    Then::Run,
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
    withheld.after(
        format!(
            "let a person do this: {gives}, because the command then reads {variable} for {} of the workspace {workspace}{goes}",
            unit.described()
        ),
        up,
        Then::Terminal,
    )
}

/// Reports whether a step can print `sign_in` between backticks without a
/// change, so what runs is what the person approved.
fn printed_whole(sign_in: &str) -> bool {
    printable(sign_in) == sign_in && !sign_in.contains('`')
}

/// Returns the fields of [`RunFailure::Secret`]: the workspace, the unit or the
/// task,
/// the variable, its store and reference, the file that declares it, and
/// the name of the `[secrets.*]` table whose `sign_in` signs in to the
/// store when there is one, with its `sign_in` when a person approved it,
/// and the Keychain service and account of a secret without a bind. None
/// holds a value or an unapproved `sign_in`.
pub(super) fn secret_fields<'a>(workspace: &'a str, withheld: &'a Withheld) -> Vec<Field<'a>> {
    let failure = &withheld.failure;
    let consumer = failure.consumer.task().map_or_else(
        || Field::new("unit", failure.consumer.entry()),
        |task| Field::new("task", task.name().as_str()),
    );
    let mut fields = vec![
        Field::new("workspace", workspace),
        consumer,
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
        consumer,
        variable,
        source,
        file,
        problem,
        ..
    } = failure;
    let unit = consumer.described();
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
                "no person granted {unit} the secret {variable} from {from}, which {} names",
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
            "the secrets that {} declares for {unit}, or their approvals, changed after mxv read them, so {left}",
            seen(file)
        ),
        SecretProblem::Unavailable { reason } => write!(
            formatter,
            "mxv could not read the secret {variable} of {unit} from {from}, which {} names, because {}, so {left}",
            seen(file),
            printable(reason)
        ),
        SecretProblem::Source(kind) => {
            let SecretSource::Host(host) = source else {
                return write!(
                    formatter,
                    "mxv could not read the secret {variable} of {unit} from {from}, so {left}"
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
                "mxv could not read the secret {variable} of {unit} from {from}{named}, because {}, so {left}",
                kind.reason(host)
            )
        }
        SecretProblem::SetInManifest => write!(
            formatter,
            "the env of {unit} in mxv.toml writes a value for {variable}, which {} declares a secret that mxv reads from {from}, so {left}",
            seen(file)
        ),
        _ => write!(
            formatter,
            "mxv could not read the secret {variable} of {unit} from {from}, so {left}"
        ),
    }
}
