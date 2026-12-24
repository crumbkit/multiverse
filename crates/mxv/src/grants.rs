//! The verbs `grant` and `revoke`, which grant the permissions that the
//! units of many workspaces' repositories wait for at one yes, and remove
//! a repository's grants, and the documents they print.
//!
//! A grant belongs to a repository, and every workspace of it shares the
//! grant, as `mxv up` writes it. `mxv grant` lists each repository that the
//! named workspaces, or every live workspace, wait on once, asks a person
//! at a terminal one question, and on yes writes each repository's grant
//! with exactly what the question printed. No flag answers the question,
//! and without a terminal, or with `--no-input`, it refuses and writes
//! nothing. `mxv revoke` removes the permission grant and the secret grant
//! of a workspace's current set of checkouts after a question that `--yes`
//! answers, so an agent can revoke but never grant.

use std::fmt;
use std::io::Write;
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{ArgGroup, Args};
use crumbkit::{Document, Prose, Run, Yes};
use multiverse::phase::Growth;
use multiverse::{
    AskedSecret, Error, GrantRepository, Granting, PermissionAsk, Runs, SecretAsk, Store,
    Workspace, WorkspaceName, WorkspaceState,
};
use schemars::JsonSchema;
use serde::Serialize;

use crate::caller::Caller;
use crate::environment::Environment;
use crate::failures::{MxvFailure, shown};
use crate::processes::refuse_unfinished;
use crate::run_failures::{GrantCall, GrantFailure, RevokeFailure};
use crate::verbs::parse_name;

/// The form in which mxv shows a repository's name and paths, which come
/// from its folder, which nothing checks.
pub(crate) use multiverse::{in_quotes, printable};

mod ending;
#[cfg(test)]
mod tests;

/// The document that `mxv grant` prints, with or without `--list`.
pub(crate) const GRANT: Document<Prose<GrantList>> = Document::new(
    "mxv",
    "grant-list",
    1,
    "Each repository that waits for a person's grant of its units' permissions, with its workspaces and what each unit asks for, each workspace left out and why, and whether the run granted them.",
);

/// The document that `mxv revoke` prints.
pub(crate) const REVOKE: Document<Prose<RevokeList>> = Document::new(
    "mxv",
    "revoke",
    1,
    "Each repository whose grants the run removed, with its workspaces and whether it held a permission grant and a secret grant.",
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
}

/// The arguments of `mxv revoke`.
#[derive(Debug, Args)]
pub(crate) struct RevokeArgs {
    /// The workspaces whose repositories' grants to remove, separated by spaces
    #[arg(required = true, value_name = "WORKSPACE", num_args = 1..=100)]
    pub(crate) workspaces: Vec<String>,

    /// Revoke the grants without asking.
    #[command(flatten)]
    pub(crate) yes: Yes,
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

/// The repositories that the selected workspaces wait on, and the
/// workspaces left out.
#[derive(Debug, Default)]
pub(crate) struct Waiting {
    /// Each repository once, in name order, with what its units ask for.
    repositories: Vec<Waits>,
    /// Each workspace left out, with why.
    skipped: Vec<Skipped>,
}

/// One repository that waits, with the workspaces that wait on it.
#[derive(Debug)]
struct Waits {
    /// What the units of every listed workspace of the repository ask for.
    ask: PermissionAsk,
    /// The workspaces, in name order.
    workspaces: Vec<String>,
}

/// A workspace that `mxv grant` left out, and why.
#[derive(Clone, Debug, Serialize, JsonSchema)]
pub(crate) struct Skipped {
    /// The workspace's name.
    workspace: String,
    /// Why it was left out, such as the error of its manifest.
    reason: String,
}

impl Waiting {
    /// Adds the ask of `workspace` to the repository it names, or lists
    /// the repository when it is new.
    fn add(&mut self, ask: PermissionAsk, workspace: String) {
        for waits in &mut self.repositories {
            if waits.ask.merge(&ask) {
                waits.workspaces.push(workspace);
                return;
            }
        }
        self.repositories.push(Waits {
            ask,
            workspaces: vec![workspace],
        });
    }

    /// Returns the names of the repositories, in order.
    fn names(&self) -> Vec<String> {
        self.repositories
            .iter()
            .map(|waits| waits.ask.repository().to_owned())
            .collect()
    }

    /// Returns one sentence for each unit of each repository.
    #[cfg(test)]
    fn sentences(&self) -> Vec<String> {
        self.repositories
            .iter()
            .flat_map(|waits| waits.ask.growth().sentences())
            .collect()
    }

    /// Returns the names of the workspaces left out.
    #[cfg(test)]
    fn skipped_names(&self) -> Vec<&str> {
        self.skipped
            .iter()
            .map(|skipped| skipped.workspace.as_str())
            .collect()
    }
}

/// Returns the workspaces that `selected` names, each read from `store`:
/// every live workspace, or each named one.
///
/// # Errors
///
/// Returns [`MxvFailure::NotFound`] when a named workspace has no record,
/// and the failure of a record that cannot be read.
fn selected_workspaces(store: &Store, selected: &Selected) -> Result<Vec<Workspace>, MxvFailure> {
    match selected {
        Selected::All => Ok(store
            .list()?
            .workspaces
            .into_iter()
            .filter(|workspace| workspace.state() == WorkspaceState::Live)
            .collect()),
        Selected::Named(names) => names
            .iter()
            .map(|name| {
                store.read(name)?.ok_or_else(|| MxvFailure::NotFound {
                    name: name.to_string(),
                })
            })
            .collect(),
    }
}

/// Returns the repositories that the workspaces of `selected` wait on, each
/// once, in name order, and the workspaces left out with why. When
/// `save_ids` holds, a workspace whose record holds no stable id gets one,
/// saved under the workspace's lock, which it releases before it returns;
/// otherwise such a workspace is left out and nothing is written. It writes
/// no grant.
///
/// # Errors
///
/// Returns the failures of [`selected_workspaces`], and those of taking a
/// workspace's lock and saving its id.
pub(crate) fn waiting(
    runs: &Runs,
    store: &Store,
    selected: &Selected,
    save_ids: bool,
) -> Result<Waiting, MxvFailure> {
    let mut waiting = Waiting::default();
    for workspace in selected_workspaces(store, selected)? {
        let name = workspace.name.to_string();
        match ask_of(runs, store, &workspace, save_ids)? {
            Ok(None) => {}
            Ok(Some(ask)) => waiting.add(ask, name),
            Err(reason) => waiting.skipped.push(Skipped {
                workspace: name,
                reason,
            }),
        }
    }
    for waits in &mut waiting.repositories {
        waits.workspaces.sort();
    }
    waiting.repositories.sort_by(|left, right| {
        (left.ask.repository(), left.ask.paths()).cmp(&(right.ask.repository(), right.ask.paths()))
    });
    Ok(waiting)
}

/// Returns what the units of `workspace` ask for beyond its repository's
/// grant, `None` when the grant covers them or it has no manifest, or the
/// reason it is left out.
fn ask_of(
    runs: &Runs,
    store: &Store,
    workspace: &Workspace,
    save_ids: bool,
) -> Result<Result<Option<PermissionAsk>, String>, MxvFailure> {
    if let Err(unfinished) = refuse_unfinished(workspace, runs.mirrors()) {
        return Ok(Err(unfinished.to_string()));
    }
    let manifest = match workspace.manifest() {
        Ok(Some(manifest)) => manifest,
        Ok(None) => return Ok(Ok(None)),
        Err(error) => return Ok(Err(error.to_string())),
    };
    let id = match &workspace.id {
        Some(id) => id.clone(),
        None if save_ids => {
            let lock = runs.lock(&workspace.name)?;
            runs.stable_id(&lock, store, &workspace.name)?
        }
        None => {
            return Ok(Err(
                "its record holds no stable id yet, which `mxv grant` at a terminal or `mxv up` saves"
                    .to_owned(),
            ));
        }
    };
    Ok(match runs.granting(&id, workspace, &manifest, &[]) {
        Ok(Granting::Covered) => Ok(None),
        Ok(Granting::Asks(ask)) => Ok(Some(ask)),
        Ok(Granting::Unrunnable(unrunnable)) => Err(unrunnable.message),
        Ok(Granting::UnknownProcess(unit)) => {
            Err(format!("the manifest declares no unit named {unit}"))
        }
        Err(error) => Err(MxvFailure::from(error).to_string()),
    })
}

/// Returns the question that asks a person to grant `growth` to the
/// repository `repository` at `paths`: the repository, each unit and what
/// it asks for in plain words, and `Grant them?`, to which
/// [`crate::ask`] adds ` [y/N] `. It shows no hash.
pub(crate) fn question(repository: &str, paths: &[PathBuf], growth: &Growth) -> String {
    let paths: Vec<String> = paths.iter().map(|path| in_quotes(&shown(path))).collect();
    let mut text = format!(
        "Repository {} ({}) asks for these permissions, which a yes grants in every workspace of the repository, later ones included:\n",
        in_quotes(repository),
        paths.join(", ")
    );
    for line in growth.lines() {
        text.push_str(&printable(&line));
        text.push('\n');
    }
    let units: Vec<String> = growth.unsandboxed_apps().map(ToString::to_string).collect();
    text.push_str(&ending::unsandboxed(&units));
    text.push_str("Grant them?");
    text
}

/// Returns `words` joined as a sentence lists them: `a`, `a and b`, or
/// `a, b and c`.
fn and_list(words: &[String]) -> String {
    match words {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// Returns the paths of `ask`, each as [`printable`] shows it, joined by
/// commas.
fn paths_of(ask: &PermissionAsk) -> String {
    ask.paths()
        .iter()
        .map(|path| in_quotes(&shown(path)))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Returns the question that asks a person to grant everything that
/// `waiting` lists: each workspace left out, then each repository with its
/// paths and workspaces and what each unit asks for in plain words, how
/// many units would run outside the sandbox, and `Grant all of them?`, to
/// which [`crate::ask`] adds ` [y/N] `. It shows no hash.
fn batch_question(waiting: &Waiting) -> String {
    let mut text = String::new();
    for skipped in &waiting.skipped {
        text.push_str(&format!(
            "Skipped {}: {}\n",
            printable(&skipped.workspace),
            printable(&skipped.reason)
        ));
    }
    match waiting.repositories.len() {
        1 => text.push_str("This repository asks for these permissions, which a yes grants in every workspace of the repository, later ones included:\n\n"),
        count => text.push_str(&format!(
            "These {count} repositories ask for these permissions, which a yes grants in every workspace of each repository, later ones included:\n\n"
        )),
    }
    let mut unsandboxed = Vec::new();
    for waits in &waiting.repositories {
        text.push_str(&format!(
            "  {} ({}), for {}\n",
            in_quotes(waits.ask.repository()),
            paths_of(&waits.ask),
            and_list(&waits.workspaces)
        ));
        for line in waits.ask.growth().lines() {
            text.push_str(&format!("  {}\n", printable(&line)));
        }
        let repository = ending::brief(waits.ask.repository());
        let units = waits.ask.growth().unsandboxed_apps();
        unsandboxed.extend(units.map(|unit| format!("{unit} of {repository}")));
    }
    text.push('\n');
    text.push_str(&ending::unsandboxed(&unsandboxed));
    text.push_str("Grant all of them?");
    text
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
        return Ok(Prose::new(GrantList::new(waiting, false, &selected)));
    }
    let can_answer = !output.no_input() && crate::person_can_answer();
    grant_with(
        &mut |text| crate::ask(output, text),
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

/// Runs `mxv revoke` and prints its result. `revoke` asks for
/// confirmation through `&mut output`, so it runs before `finish`.
pub(crate) fn finish_revoke(
    mut output: Run,
    environment: &Environment,
    args: &RevokeArgs,
) -> ExitCode {
    let result = revoke(&mut output, environment, args);
    crumbkit::finish(output, REVOKE, result)
}

/// Returns the question, which names no value, that asks a person to let mxv
/// read the secrets that `ask` names: the repository, then each secret's unit,
/// variable, source and file, then `Grant them?`, to which [`crate::ask`]
/// adds ` [y/N] `. [`printable`] escapes all but the unit and the variable,
/// which are validated names.
pub(crate) fn secret_question(ask: &SecretAsk) -> String {
    let paths: Vec<String> = ask
        .paths()
        .iter()
        .map(|path| in_quotes(&shown(path)))
        .collect();
    let mut text = format!(
        "Repository {} ({}) asks mxv to read these secrets, which a yes allows in every workspace of the repository, later ones included:\n",
        in_quotes(ask.repository()),
        paths.join(", ")
    );
    for AskedSecret {
        unit,
        variable,
        source,
        file,
        ..
    } in ask.secrets()
    {
        text.push_str(&format!(
            "  {unit} reads {variable} from {}, as {} says\n",
            printable(&source.granted_words()),
            in_quotes(&shown(file))
        ));
    }
    text.push_str(&ending::secrets(ask.secrets()));
    text.push_str("Grant them?");
    text
}

/// Grants what the workspaces of `selected` wait on, passing its question
/// to `ask` and writing `Granted nothing.` to `prompt` after a no. When
/// `can_answer` is false, because no person is at a terminal, it reads the
/// repositories that wait, writes nothing and asks nothing, and refuses
/// when any wait. Otherwise it saves each missing stable id, prints one
/// question that lists every repository, reads one answer, and on yes
/// writes each repository's grant, in the order printed, with exactly the
/// growth printed. A unit whose manifest
/// widens meanwhile asks again at `mxv up`, which compares under the
/// workspace's lock.
///
/// # Errors
///
/// Returns [`GrantFailure::NeedsPerson`] without a person,
/// [`GrantFailure::Declined`] when the answer is not yes, with nothing
/// written, [`GrantFailure::Busy`] when another grant holds a repository's
/// lock, with the grants before it written, and the failures of reading the
/// workspaces and writing a grant.
fn grant_with(
    ask: &mut dyn FnMut(&str) -> bool,
    prompt: &mut dyn Write,
    can_answer: bool,
    runs: &Runs,
    store: &Store,
    selected: &Selected,
) -> Result<Prose<GrantList>, crumbkit::Error> {
    // Without a person, no id is saved and nothing is asked or written.
    let waiting = waiting(runs, store, selected, can_answer)?;
    if waiting.repositories.is_empty() {
        return Ok(Prose::new(GrantList::new(waiting, false, selected)));
    }
    if !can_answer {
        return Err(GrantFailure::NeedsPerson {
            repositories: waiting.names(),
            call: selected.call(),
        }
        .into());
    }
    if !ask(&batch_question(&waiting)) {
        let _ = prompt.write_all(b"Granted nothing.\n");
        return Err(GrantFailure::Declined {
            repositories: waiting.names(),
            call: selected.call(),
        }
        .into());
    }
    let mut granted = Vec::new();
    let mut rest = waiting.repositories.iter();
    while let Some(waits) = rest.next() {
        match runs.grant(&waits.ask) {
            Ok(()) => granted.push(waits.ask.repository().to_owned()),
            Err(Error::GrantsBusy { path }) => {
                let left = std::iter::once(waits)
                    .chain(rest)
                    .map(|waits| waits.ask.repository().to_owned())
                    .collect();
                return Err(GrantFailure::Busy {
                    granted,
                    left,
                    path,
                    call: selected.call(),
                }
                .into());
            }
            Err(error) => return Err(MxvFailure::from(error).into()),
        }
    }
    Ok(Prose::new(GrantList::new(waiting, true, selected)))
}

/// What `mxv grant` printed: the repositories that wait, or that it
/// granted, and the workspaces it left out.
#[derive(Debug, Serialize, JsonSchema)]
pub(crate) struct GrantList {
    /// Whether the run wrote the grant of every listed repository. It is
    /// false for `--list`, which grants nothing, and when no repository
    /// waits, because the run then wrote nothing.
    granted: bool,
    /// Each repository once, in name order.
    repositories: Vec<RepositoryRow>,
    /// Each workspace left out, with why, such as a manifest that cannot
    /// be read.
    skipped: Vec<Skipped>,
    /// The command that grants the listed repositories.
    #[serde(skip)]
    command: String,
}

/// One repository that waits for a grant, or that the run granted.
#[derive(Debug, Serialize, JsonSchema)]
struct RepositoryRow {
    /// The repository's name, such as its folder.
    repository: String,
    /// The repository's source directories.
    paths: Vec<String>,
    /// The workspaces of the repository that wait on it.
    workspaces: Vec<String>,
    /// One sentence for each unit that asks for more, in plain words.
    asks: Vec<String>,
    /// The lines that the text prints for the units.
    #[serde(skip)]
    lines: Vec<String>,
}

impl GrantList {
    /// Returns what `waiting` lists, and whether the run `granted` it.
    fn new(waiting: Waiting, granted: bool, selected: &Selected) -> Self {
        Self {
            granted,
            repositories: waiting
                .repositories
                .into_iter()
                .map(|waits| RepositoryRow {
                    repository: waits.ask.repository().to_owned(),
                    paths: waits.ask.paths().iter().map(|path| shown(path)).collect(),
                    workspaces: waits.workspaces,
                    asks: waits.ask.growth().sentences(),
                    lines: waits.ask.growth().lines(),
                })
                .collect(),
            skipped: waiting.skipped,
            command: selected.command(),
        }
    }

    /// Writes the repositories and their units, as the listing prints them.
    /// Each repository's name and paths are padded to the longest, so the
    /// workspaces line up in one column.
    fn fmt_repositories(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let heads: Vec<String> = self
            .repositories
            .iter()
            .map(|row| {
                let paths: Vec<String> = row.paths.iter().map(in_quotes).collect();
                format!("{} ({})", in_quotes(&row.repository), paths.join(", "))
            })
            .collect();
        let width = heads
            .iter()
            .map(|head| head.chars().count())
            .max()
            .unwrap_or(0);
        for (row, head) in self.repositories.iter().zip(&heads) {
            let noun = if row.workspaces.len() == 1 {
                "workspace"
            } else {
                "workspaces"
            };
            writeln!(
                formatter,
                "  {head:<width$}  {noun} {}",
                row.workspaces.join(", ")
            )?;
            for line in &row.lines {
                writeln!(formatter, "  {}", printable(line))?;
            }
        }
        Ok(())
    }
}

/// Prints the repositories that wait, or what the run granted.
impl fmt::Display for GrantList {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        for skipped in &self.skipped {
            writeln!(
                formatter,
                "Skipped {}: {}",
                printable(&skipped.workspace),
                printable(&skipped.reason)
            )?;
        }
        let count = self.repositories.len();
        match (self.granted, count) {
            (_, 0) => write!(formatter, "No repository waits for a person's grant."),
            (true, 1) => write!(
                formatter,
                "Granted 1 repository. `mxv up -w <name>` starts each of its workspaces without asking."
            ),
            (true, count) => write!(
                formatter,
                "Granted {count} repositories. `mxv up -w <name>` starts each workspace without asking."
            ),
            (false, count) => {
                let workspaces: usize = self
                    .repositories
                    .iter()
                    .map(|row| row.workspaces.len())
                    .sum();
                let (noun, verb) = if count == 1 {
                    ("repository", "waits")
                } else {
                    ("repositories", "wait")
                };
                let spaces = if workspaces == 1 {
                    "workspace"
                } else {
                    "workspaces"
                };
                writeln!(
                    formatter,
                    "{count} {noun} {verb} for a person's grant ({workspaces} {spaces}):\n"
                )?;
                self.fmt_repositories(formatter)?;
                write!(
                    formatter,
                    "\nA person grants them all at a terminal with: {}",
                    self.command
                )
            }
        }
    }
}

/// Removes the permission grant and the secret grant of the current set of
/// checkouts of each workspace that `args` names, after the person
/// confirms or with `--yes`. When none of them holds a grant, it asks
/// nothing. Units that run keep running.
///
/// # Errors
///
/// Returns [`MxvFailure::NotFound`] when a named workspace has no record,
/// the failure of `confirm` when no person confirms and `--yes` is absent,
/// with nothing removed, [`RevokeFailure::Busy`] when another grant holds a
/// lock, and the failure of a removal.
pub(crate) fn revoke(
    output: &mut Run,
    environment: &Environment,
    args: &RevokeArgs,
) -> Result<Prose<RevokeList>, crumbkit::Error> {
    let store = Store::new(environment.records()?);
    let runs = environment.runs()?;
    let names = args
        .workspaces
        .iter()
        .map(|text| parse_name(text))
        .collect::<Result<Vec<_>, _>>()?;
    let yes = args.yes;
    revoke_with(
        &mut |question| crate::question::confirm(output, yes, question),
        &runs,
        &store,
        &names,
    )
}

/// Revokes the grants of the repositories of the workspaces `names`, after
/// `confirm` accepts the question. When none of those repositories holds a
/// grant, it asks nothing and removes nothing.
///
/// # Errors
///
/// Returns the errors of [`revoke`], and [`RevokeFailure::Busy`] when
/// another grant holds a repository's lock, with the grants before it
/// removed.
fn revoke_with(
    confirm: &mut dyn FnMut(&str) -> Result<(), crumbkit::Error>,
    runs: &Runs,
    store: &Store,
    names: &[WorkspaceName],
) -> Result<Prose<RevokeList>, crumbkit::Error> {
    let mut targets: Vec<(GrantRepository, Vec<String>)> = Vec::new();
    for name in names {
        let workspace =
            store
                .read(name)
                .map_err(MxvFailure::from)?
                .ok_or_else(|| MxvFailure::NotFound {
                    name: name.to_string(),
                })?;
        // A workspace without a checkout and without a stable id has no
        // grant to remove.
        let Some(repository) = GrantRepository::of(&workspace) else {
            continue;
        };
        match targets
            .iter_mut()
            .find(|(target, _)| target.same_grant(&repository))
        {
            Some((_, workspaces)) => {
                if !workspaces.contains(&name.to_string()) {
                    workspaces.push(name.to_string());
                }
            }
            None => targets.push((repository, vec![name.to_string()])),
        }
    }
    // Nothing to remove needs no question. A grant written after this
    // check is left, and the report says the repository held none.
    if !targets.iter().any(|(repository, _)| runs.holds(repository)) {
        return Ok(Prose::new(RevokeList {
            repositories: targets
                .into_iter()
                .map(|(repository, workspaces)| {
                    RevokedRow::of(&repository, workspaces, false, false)
                })
                .collect(),
        }));
    }
    confirm(&revoke_question(&targets))?;
    let mut repositories = Vec::new();
    let mut rest = targets.into_iter();
    while let Some((repository, workspaces)) = rest.next() {
        match runs.revoke(&repository) {
            Ok(revoked) => repositories.push(RevokedRow::of(
                &repository,
                workspaces,
                revoked.permissions,
                revoked.secrets,
            )),
            Err(Error::GrantsBusy { path }) => {
                let left: Vec<(GrantRepository, Vec<String>)> =
                    std::iter::once((repository, workspaces))
                        .chain(rest)
                        .collect();
                return Err(RevokeFailure::Busy {
                    revoked: repositories.into_iter().map(|row| row.repository).collect(),
                    left: left
                        .iter()
                        .map(|(repository, _)| repository.repository().to_owned())
                        .collect(),
                    path,
                    workspaces: left
                        .into_iter()
                        .flat_map(|(_, workspaces)| workspaces)
                        .collect(),
                }
                .into());
            }
            Err(error) => return Err(MxvFailure::from(error).into()),
        }
    }
    Ok(Prose::new(RevokeList { repositories }))
}

/// Returns the question that asks a person to revoke the grants of
/// `targets`, without the `[y/N]` that `confirm` adds.
fn revoke_question(targets: &[(GrantRepository, Vec<String>)]) -> String {
    let after = "Units that run keep running; the next `mxv up` or `mxv restart` asks again.";
    match targets {
        [(repository, workspaces)] => {
            let noun = if workspaces.len() == 1 {
                "workspace"
            } else {
                "workspaces"
            };
            format!(
                "Revoke what a person granted the repository {} ({})?\nIt covers the {noun} {}. {after}\nRevoke it?",
                in_quotes(repository.repository()),
                repository
                    .paths()
                    .iter()
                    .map(|path| in_quotes(&shown(path)))
                    .collect::<Vec<_>>()
                    .join(", "),
                and_list(workspaces)
            )
        }
        targets => {
            let mut text = format!(
                "Revoke what a person granted these {} repositories?\n",
                targets.len()
            );
            for (repository, workspaces) in targets {
                text.push_str(&format!(
                    "  {}, for {}\n",
                    in_quotes(repository.repository()),
                    and_list(workspaces)
                ));
            }
            text.push_str(after);
            text.push_str("\nRevoke them?");
            text
        }
    }
}

/// What `mxv revoke` removed.
#[derive(Debug, Serialize, JsonSchema)]
pub(crate) struct RevokeList {
    /// Each repository of the named workspaces once.
    repositories: Vec<RevokedRow>,
}

/// What `mxv revoke` removed of one repository.
#[derive(Debug, Serialize, JsonSchema)]
struct RevokedRow {
    /// The repository's name, such as its folder.
    repository: String,
    /// The repository's source directories.
    paths: Vec<String>,
    /// The named workspaces of the repository.
    workspaces: Vec<String>,
    /// Whether the run removed a permission grant.
    permissions: bool,
    /// Whether the run removed a secret grant.
    secrets: bool,
}

impl RevokedRow {
    /// Returns the row of `repository` and its named `workspaces`, with
    /// whether the run removed its permission grant and its secret grant.
    fn of(
        repository: &GrantRepository,
        workspaces: Vec<String>,
        permissions: bool,
        secrets: bool,
    ) -> Self {
        Self {
            repository: repository.repository().to_owned(),
            paths: repository.paths().iter().map(|path| shown(path)).collect(),
            workspaces,
            permissions,
            secrets,
        }
    }
}

/// Prints one line for each repository.
impl fmt::Display for RevokeList {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.repositories.is_empty() {
            return write!(formatter, "No named workspace has a grant to revoke.");
        }
        let mut lines = Vec::new();
        for row in &self.repositories {
            let name = in_quotes(&row.repository);
            lines.push(match (row.permissions, row.secrets) {
                (true, true) => {
                    format!("Revoked the permission grant and the secret grant of {name}.")
                }
                (true, false) => {
                    format!("Revoked the permission grant of {name}, which held no secret grant.")
                }
                (false, true) => {
                    format!("Revoked the secret grant of {name}, which held no permission grant.")
                }
                (false, false) => format!("{name} held no grant, so nothing was revoked."),
            });
        }
        write!(formatter, "{}", lines.join("\n"))
    }
}
