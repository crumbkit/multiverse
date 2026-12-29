//! The verb `grant`, which grants the permissions and the secrets that the
//! units of many workspaces' repositories wait for at one yes.
//!
//! A grant belongs to a repository, and every workspace that contains it shares
//! the grant, as `mxv up` writes it. `mxv grant` lists each repository that the
//! named workspaces, or every live workspace, wait on once, asks a person
//! at a terminal one question, and on yes writes each repository's grants
//! with exactly what the question printed. It reads no secret. No flag
//! answers the question,
//! and without a terminal, or with `--no-input`, it refuses and writes
//! nothing. `mxv revoke` is in [`revoke`].

use std::io::Write;
use std::process::ExitCode;

use clap::{ArgGroup, Args};
use crumbkit::{Document, Prose, Run};
use multiverse::{Error, GrantRepository, Runs, Store, WorkspaceName};

use crate::archive::counted;
use crate::caller::Caller;
use crate::environment::Environment;
use crate::failures::MxvFailure;
use crate::question::Question;
use crate::question::ending::Screen;
use crate::run_failures::{GrantCall, GrantFailure, Unfinished};
use crate::verbs::parse_name;

#[cfg(test)]
mod agreement_tests;
mod details;
mod entries;
mod list;
#[cfg(test)]
mod mark_tests;
mod questions;
mod revoke;
#[cfg(test)]
mod secret_tests;
mod skipped;
#[cfg(test)]
mod stopped_tests;
#[cfg(test)]
mod task_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod text_tests;
mod units;
mod waiting;
mod waits;
#[cfg(test)]
mod word_tests;

use list::{GrantList, RoutineAs};
/// The form in which mxv shows a repository's name and paths, which come
/// from its folder, which nothing checks.
pub(crate) use multiverse::{in_quotes, printable};
use questions::batch_question;
pub(crate) use questions::question;
pub(crate) use revoke::{REVOKE, RevokeArgs, finish_revoke};
use waiting::waiting;
use waits::Stopped;
pub(crate) use waits::{Asked, Waits, grant as grant_all};

/// Returns the word for `count` workspaces.
const fn workspaces_noun(count: usize) -> &'static str {
    if count == 1 {
        "workspace"
    } else {
        "workspaces"
    }
}

/// Returns the name of `repository` as `shown` gives it, or `the workspace` and
/// its name for a workspace.
fn called(repository: &GrantRepository, shown: &dyn Fn(&str) -> String) -> String {
    let name = shown(repository.repository());
    if repository.is_workspace() {
        format!("the workspace {name}")
    } else {
        name
    }
}

/// Returns the number of repositories and of workspaces in words, such as `1
/// repository and 1 workspace`. Each of `workspaces` says whether one is a
/// workspace.
fn counts(workspaces: impl Iterator<Item = bool>) -> String {
    let (own, repositories): (Vec<bool>, Vec<bool>) = workspaces.partition(|own| *own);
    let words = [
        (repositories.len(), "repository", "repositories"),
        (own.len(), "workspace", "workspaces"),
    ];
    let words = words.into_iter().filter(|(count, ..)| *count > 0);
    let words: Vec<String> = words
        .map(|(count, one, many)| counted(count, one, many))
        .collect();
    and_list(&words)
}

/// Returns the name of `repository` in quotation marks, with its path when
/// another repository of `all` has the same name. A workspace is called one, and
/// no two have one name.
fn named_apart<'a>(
    repository: &GrantRepository,
    all: impl Iterator<Item = &'a GrantRepository>,
) -> String {
    let name = called(repository, &|name| in_quotes(name));
    if repository.is_workspace() {
        return name;
    }
    let same =
        all.filter(|other| !other.is_workspace() && other.repository() == repository.repository());
    if same.count() > 1 {
        format!("{name} ({})", details::listed(repository.paths()))
    } else {
        name
    }
}

/// The document that `mxv grant` prints, with or without `--list`.
pub(crate) const GRANT: Document<Prose<GrantList>> = Document::new(
    "mxv",
    "grant-list",
    1,
    "Each repository that waits for a person's grant of its units' permissions and secrets, with its workspaces and what each unit asks for, the routine access that needs no grant, each workspace left out and why, and whether the run granted them.",
);

/// The arguments of `mxv grant`.
#[derive(Debug, Args)]
#[command(group(
    ArgGroup::new("selection")
        .required(true)
        .multiple(true)
        .args(["workspaces", "all", "list"])
))]
pub(crate) struct GrantArgs {
    /// The workspaces whose repositories to grant, separated by spaces
    #[arg(value_name = "WORKSPACE", num_args = 1..=100, conflicts_with = "all")]
    pub(crate) workspaces: Vec<String>,

    /// Grant the repositories of every live workspace
    #[arg(long, conflicts_with = "list")]
    pub(crate) all: bool,

    /// Print the repositories that wait for a grant, of the named workspaces or of every live workspace, and grant nothing
    #[arg(long)]
    pub(crate) list: bool,

    /// With --list, print every detail of each repository, with its routine access too
    #[arg(long, requires = "list", conflicts_with = "all")]
    pub(crate) verbose: bool,
}

/// The workspaces whose repositories `mxv grant` covers.
#[derive(Debug)]
pub(crate) enum Selected {
    /// Every live workspace.
    All,
    /// The named workspaces.
    Named(Vec<WorkspaceName>),
}

impl Selected {
    /// Returns the selection of `args`: the named workspaces without
    /// repeats, or every live workspace.
    fn of(args: &GrantArgs) -> Result<Self, MxvFailure> {
        if args.workspaces.is_empty() {
            return Ok(Self::All);
        }
        let mut names: Vec<WorkspaceName> = Vec::new();
        for text in &args.workspaces {
            let name = parse_name(text)?;
            if !names.contains(&name) {
                names.push(name);
            }
        }
        Ok(Self::Named(names))
    }

    /// Returns the command that grants this selection.
    fn call(&self) -> GrantCall {
        match self {
            Self::All => GrantCall::All,
            Self::Named(names) => GrantCall::Named(names.iter().map(ToString::to_string).collect()),
        }
    }

    /// Returns the command line that grants this selection, as a person
    /// types it.
    fn command(&self) -> String {
        match self {
            Self::All => "mxv grant --all".to_owned(),
            Self::Named(names) => {
                let names: Vec<String> = names.iter().map(ToString::to_string).collect();
                format!("mxv grant {}", names.join(" "))
            }
        }
    }
}

/// Returns `words` joined as a sentence lists them: `a`, `a and b`, or
/// `a, b and c`.
pub(crate) fn and_list(words: &[String]) -> String {
    match words {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// Lists the repositories that `args` selects with `--list`, or asks the
/// person at the terminal to grant them all and writes each grant on yes.
///
/// # Errors
///
/// Returns the errors of [`grant_with`].
pub(crate) fn grant(
    output: &mut Run,
    environment: &Environment,
    args: &GrantArgs,
) -> Result<Prose<GrantList>, crumbkit::Error> {
    let store = Store::new(environment.records()?);
    let runs = environment
        .runs()?
        .with_port_range(environment.port_range()?);
    let selected = Selected::of(args)?;
    if args.list {
        let waiting = waiting(&runs, &store, &selected, false)?;
        let list = GrantList::new(waiting, false, &selected);
        let routine_as = if args.verbose {
            RoutineAs::Details
        } else {
            RoutineAs::Count
        };
        return Ok(Prose::new(list.showing(routine_as)));
    }
    let can_answer = !output.no_input() && crate::person_can_answer();
    grant_with(
        &mut |question| crate::ask(output, question),
        crate::screen(),
        &mut crate::stderr_writer(),
        can_answer,
        &runs,
        &store,
        &selected,
    )
}

/// Runs `mxv grant` and prints its result. `grant` asks through
/// `&mut output`, so it runs before `finish`.
pub(crate) fn finish_grant(
    mut output: Run,
    environment: &Environment,
    args: &GrantArgs,
    caller: &Caller,
) -> ExitCode {
    let result = caller.told(grant(&mut output, environment, args));
    crumbkit::finish(output, GRANT, result)
}

/// Grants what the workspaces of `selected` wait on, passing its question
/// to `ask` and writing `Granted nothing.` to `prompt` after a no. When
/// `can_answer` is false, because no person is at a terminal, it reads the
/// repositories that wait, writes nothing and asks nothing, and refuses
/// when any wait. Otherwise it saves each missing stable id, prints one
/// question that lists every repository, reads one answer, and on yes
/// writes each repository's permission grant and then its secret grant, in
/// the order printed, with exactly what it printed. A unit that asks for more
/// or reads another reference meanwhile asks again at `mxv up`, which compares
/// under the workspace's lock.
///
/// # Errors
///
/// Returns [`GrantFailure::NeedsPerson`] without a person,
/// [`GrantFailure::Declined`] when the answer is not yes, with nothing
/// written, [`GrantFailure::Busy`] when another grant holds the lock of one of
/// a repository's grants, with the grants before it written, [`Unfinished`]
/// when a grant cannot be written for another reason, and the failures of
/// reading the workspaces.
fn grant_with(
    ask: &mut dyn FnMut(&Question) -> bool,
    screen: Screen,
    prompt: &mut dyn Write,
    can_answer: bool,
    runs: &Runs,
    store: &Store,
    selected: &Selected,
) -> Result<Prose<GrantList>, crumbkit::Error> {
    // Without a person, no id is saved and nothing is asked or written.
    let waiting = waiting(runs, store, selected, can_answer)?;
    let Some(asked) = Asked::of(&waiting.repositories) else {
        let list = GrantList::new(waiting, false, selected);
        return Ok(Prose::new(list.showing(RoutineAs::Nothing)));
    };
    if !can_answer {
        return Err(GrantFailure::NeedsPerson {
            repositories: waiting.names(),
            asked,
            call: selected.call(),
        }
        .into());
    }
    if !ask(&batch_question(screen, &waiting)) {
        let _ = prompt.write_all(b"Granted nothing.\n");
        return Err(GrantFailure::Declined {
            repositories: waiting.names(),
            asked,
            call: selected.call(),
        }
        .into());
    }
    if let Err(stopped) = grant_all(runs, &waiting.repositories) {
        return Err(match *stopped {
            Stopped {
                granted,
                left,
                first,
                error: Error::GrantsBusy { path },
            } => GrantFailure::Busy {
                granted,
                left,
                first,
                path,
                call: selected.call(),
            }
            .into(),
            stopped => Unfinished::from(Box::new(stopped)).into(),
        });
    }
    Ok(Prose::new(GrantList::new(waiting, true, selected)))
}
