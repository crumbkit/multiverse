//! `mxv add --needed`, which follows the required needs of a workspace's
//! checkouts to the repositories that provide them and adds each one that
//! the workspace lacks.
//!
//! The walk itself is [`multiverse::needs::follow::follow`]. This module
//! reads each checkout's needs from its `mxv.toml` and starmap files, reads
//! a provider that the workspace lacks from the default branch of its
//! origin's mirror, and adds each provider with `mxv add`. A dry run
//! fetches the mirrors that it reads, which changes no workspace, and adds
//! nothing.

use std::fmt;
use std::process::ExitCode;

use crumbkit::{Batch, Code, Document, Failure, Field, Recovery, Row, Run, Then};
use multiverse::needs::follow::{
    self, Clash, Consumer, Fetch, Fetched, Holder, Known, NeededState, Walk, checkout_of,
    walk_needs,
};
use multiverse::needs::{self, Provider};
use multiverse::{Git, MANIFEST_FILE, Manifest, RepoOrigin, Workspace, Workspaces, printable};
use schemars::JsonSchema;
use serde::Serialize;

use crate::cli::AddArgs;
use crate::command::{line, named};
use crate::environment::Environment;
use crate::failures::add::Given;
use crate::failures::steps::Steps;
use crate::failures::{CHECKOUT_NAME_TAKEN, GIT, MxvFailure};
use crate::run_failures::RunFailure;
use crate::{processes, verbs};

#[cfg(test)]
mod tests;

/// The code of a provider that mxv could not fetch.
pub const NEEDS_UNREACHABLE: Code = Code::from_spelling("mxv::needs::unreachable");

/// The document that `mxv add --needed` prints.
pub(crate) const NEEDED: Document<Batch<NeededRow, crumbkit::Error>> = Document::new(
    "mxv",
    "needed",
    1,
    "Each need of the workspace's checkouts and of each provider that the walk added, with the checkout that provides it and what the walk did, and a failure for each provider that mxv could not fetch.",
);

/// A provider that mxv could not fetch. An origin that no command line
/// prints leaves out the first of its steps, which `#[derive(Failure)]`
/// cannot do, so the impl is written by hand.
#[derive(Debug)]
pub(crate) struct Unreachable {
    /// The provider's origin key.
    pub(crate) origin: String,
    /// The folder of the checkout that needs it.
    pub(crate) consumer: String,
    /// The need.
    pub(crate) need: String,
    /// git's reason, which holds no password.
    pub(crate) reason: String,
    /// The `mxv add --needed` that the caller ran, which the last step
    /// repeats.
    pub(crate) given: Given,
}

impl Unreachable {
    /// Returns the next steps: the command that shows whether git can read
    /// the provider's origin, and then the same `mxv add --needed`.
    fn steps(&self) -> Steps {
        let again = Recovery::after(
            format!("check that you can fetch {}", named(&self.origin)),
            Then::Run(self.given.again()),
        );
        let url = format!("https://{}", self.origin);
        if line("git", &[&"ls-remote", &url]).is_none() {
            return again.into();
        }
        Steps::from(Recovery::program(GIT, ["ls-remote", &url])).or(again)
    }
}

impl Failure for Unreachable {
    fn code(&self) -> Code<'_> {
        NEEDS_UNREACHABLE
    }

    fn recovery(&self) -> Recovery {
        self.steps().recovery
    }

    fn alternatives(&self) -> Vec<Recovery> {
        self.steps().alternatives
    }

    fn fields(&self) -> Vec<Field<'_>> {
        vec![
            Field::new("origin", &self.origin),
            Field::new("consumer", &self.consumer),
            Field::new("need", &self.need),
            Field::new("reason", &self.reason),
        ]
    }
}

impl fmt::Display for Unreachable {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "mxv could not fetch {}, which {} needs for {}",
            printable(&self.origin),
            printable(&self.consumer),
            printable(&self.need)
        )
    }
}

impl std::error::Error for Unreachable {}

/// Two providers of the walk whose repositories share a last name, so both
/// would take one folder.
#[derive(Debug, Failure)]
#[failure(
    code = CHECKOUT_NAME_TAKEN,
    recovery = Recovery::Run(given.in_another_folder(second)),
    field(folder = folder, first = first, second = second)
)]
pub(crate) struct SharedFolder {
    /// The folder that both would take.
    pub(crate) folder: String,
    /// The origin key of the provider that the walk found first.
    pub(crate) first: String,
    /// The origin key of the provider that the walk found second.
    pub(crate) second: String,
    /// The `mxv add --needed` that the caller ran, whose workspace and
    /// flags the next step keeps.
    pub(crate) given: Given,
}

impl fmt::Display for SharedFolder {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "the checkouts of {} and {} would both take the folder {}",
            printable(&self.first),
            printable(&self.second),
            printable(&self.folder)
        )
    }
}

impl std::error::Error for SharedFolder {}

/// Returns the failure of `clash`: [`MxvFailure::FolderTaken`], which
/// `mxv add` of the provider would print, when a checkout of the workspace
/// has the folder, or [`SharedFolder`] when an earlier provider of the walk
/// would take it. `given` is what the caller gave.
fn refused(clash: Clash, given: Given) -> crumbkit::Error {
    let second = key_of(&clash.origin);
    match clash.holder {
        Holder::Provider(first) => SharedFolder {
            folder: clash.folder,
            first: key_of(&first),
            second,
            given,
        }
        .into(),
        Holder::Checkout | _ => MxvFailure::FolderTaken {
            repository: second.into(),
            folder: clash.folder,
        }
        .into(),
    }
}

/// Runs `mxv add --needed` and prints its result.
pub(crate) fn finish(output: Run, environment: &Environment, args: &AddArgs) -> ExitCode {
    let result = needed(&output, environment, args);
    crumbkit::finish(output, NEEDED, result)
}

/// Reads a provider's needs from the mirror of its origin.
struct Mirrors<'a> {
    /// The workspaces, which keep the mirrors.
    workspaces: &'a Workspaces<Git>,
}

impl Fetch for Mirrors<'_> {
    fn fetch(&mut self, origin: &RepoOrigin) -> Fetched {
        self.workspaces
            .provider_needs(origin)
            .unwrap_or_else(|error| Fetched::Unreachable(MxvFailure::from(error).to_string()))
    }
}

/// Walks the needs of the workspace that `args` names, adds each provider
/// that it lacks unless the run is a dry run, and returns a row for each
/// need with a failure for each provider that mxv could not fetch.
fn needed(
    output: &Run,
    environment: &Environment,
    args: &AddArgs,
) -> Result<Batch<NeededRow, crumbkit::Error>, crumbkit::Error> {
    let mut workspaces = verbs::workspaces(environment)?;
    if output.progress_allowed() {
        workspaces = workspaces.with_mirror_notice(crate::mirror_wait_notice);
    }
    let workspace = match &args.workspace {
        Some(text) => {
            let name = verbs::parse_name(text)?;
            workspaces
                .find(&name)
                .map_err(MxvFailure::from)?
                .ok_or_else(|| MxvFailure::NotFound { name: text.clone() })?
        }
        None => processes::current(&verbs::store(environment)?, environment)?
            .ok_or(RunFailure::NotCurrent)?,
    };
    let given = Given::new(args, workspace.name.as_str(), output.is_dry_run());
    let start = consumers(&workspace)?;
    let mirrors = environment.mirrors()?;
    let found = |origin: &RepoOrigin| checkout_of(&workspace, Some(&mirrors), origin);
    let deployed = workspace
        .manifest()
        .ok()
        .flatten()
        .map(|manifest| manifest.deployed)
        .unwrap_or_default();
    let known = Known {
        checkout_of: &found,
        deployed: &deployed,
    };
    let mut walk = follow::follow(
        &start,
        &known,
        &mut Mirrors {
            workspaces: &workspaces,
        },
    );
    // The dry run refuses as the run does, and the run adds nothing when a
    // later add would fail on its folder.
    if let Some(clash) = walk.clash(
        workspace
            .checkouts
            .iter()
            .map(|checkout| checkout.name.as_str()),
    ) {
        return Err(refused(clash, given));
    }
    crate::say(
        &walk
            .no_manifest
            .iter()
            .map(|origin| no_manifest_line(&key_of(origin)))
            .collect::<Vec<_>>(),
    );
    if !output.is_dry_run() {
        add_each(output, environment, &workspace, args, &mut walk)?;
    }
    Ok(batch(&walk, &given))
}

/// Adds each provider of `walk` to `workspace` with `mxv add`, in the
/// order the walk found them, and marks each one added. It stops at the
/// first add that fails and returns its failure, so the providers added
/// before it stay, and a rerun adds the rest.
fn add_each(
    output: &Run,
    environment: &Environment,
    workspace: &Workspace,
    args: &AddArgs,
    walk: &mut Walk,
) -> Result<(), crumbkit::Error> {
    let adds = walk.adds.clone();
    for (index, (origin, folder)) in adds.iter().enumerate() {
        let add = AddArgs {
            workspace: Some(workspace.name.to_string()),
            repo: Some(origin.to_string().into()),
            folder: None,
            no_clone: args.no_clone,
            // A workspace of one checkout needs its manifest when it gains
            // its second, so only the first add takes it.
            manifest: if index == 0 {
                args.manifest.clone()
            } else {
                None
            },
            dry_run: args.dry_run,
            // `verbs::add` reads the flag only for the next step of a
            // refusal, which repeats the caller's `--needed`.
            needed: true,
        };
        verbs::add(output, environment, &add)?;
        walk.added(folder);
    }
    Ok(())
}

/// Returns each checkout of `workspace` with its needs, each with whether a
/// starmap file requires it in local mode. A checkout without `mxv.toml`
/// has no needs.
fn consumers(workspace: &Workspace) -> Result<Vec<Consumer>, crumbkit::Error> {
    let mut found = Vec::new();
    for checkout in &workspace.checkouts {
        let Some(manifest) = Manifest::read(&checkout.path).map_err(RunFailure::manifest)? else {
            found.push(Consumer::new(checkout.name.clone(), Vec::new()));
            continue;
        };
        let text = Manifest::read_text(&checkout.path.join(MANIFEST_FILE))
            .map_err(RunFailure::manifest)?
            .unwrap_or_default();
        let parsed = needs::parse(&text, &|unit| manifest.unit(unit).is_some());
        let bound = needs::need_variables(&manifest, &checkout.path).map_err(|unrunnable| {
            crate::needs::starmap_invalid(&checkout.path.display().to_string(), unrunnable)
        })?;
        found.push(Consumer::new(
            checkout.name.clone(),
            walk_needs(&parsed.declared.needs, &bound),
        ));
    }
    Ok(found)
}

/// Returns the line of standard error that says that the provider whose
/// origin's key is `key` has no manifest, so the walk follows no needs
/// from it, with each control and format character of the key escaped.
fn no_manifest_line(key: &str) -> String {
    format!(
        "info: {} has no mxv.toml on its default branch, so mxv follows no needs from it",
        printable(key)
    )
}

/// Returns the origin key of `origin`, such as `github.com/acme/auth`, or
/// the origin as the manifest gives it when it has no key.
fn key_of(origin: &RepoOrigin) -> String {
    origin.origin_key().unwrap_or_else(|| origin.to_string())
}

/// Returns the rows of `walk`, with a failure after them for each provider
/// that mxv could not fetch. `given` is what the caller gave.
fn batch(walk: &Walk, given: &Given) -> Batch<NeededRow, crumbkit::Error> {
    let unreachable: Vec<&follow::Needed> = walk
        .rows
        .iter()
        .filter(|row| row.state == NeededState::Unreachable)
        .collect();
    let keys: Vec<String> = walk
        .rows
        .iter()
        .chain(unreachable.iter().copied())
        .map(|row| format!("{}/{}", row.consumer, row.need.name))
        .collect();
    let mut batch = Batch::new(&["add"], "needed", &keys);
    for row in &walk.rows {
        batch.push(Ok(NeededRow::of(row)));
    }
    for row in unreachable {
        let origin = match &row.need.provider {
            Provider::Repo(origin) => key_of(origin),
            Provider::Contract(contract) => contract.clone(),
            other => format!("{other:?}"),
        };
        batch.push(Err(Unreachable {
            origin,
            consumer: row.consumer.clone(),
            need: row.need.name.clone(),
            reason: row.reason.clone().unwrap_or_default(),
            given: given.clone(),
        }
        .into()));
    }
    batch
}

/// One need that the walk visited, as `mxv add --needed` prints it.
#[derive(Debug, Serialize, JsonSchema)]
pub(crate) struct NeededRow {
    /// The folder of the checkout that declares the need, or that a
    /// provider gets when the walk adds it.
    consumer: String,
    /// The need's table name.
    need: String,
    /// The origin key of the repository that provides the need, such as
    /// `github.com/acme/auth`, or the contract that names its provider.
    provider: String,
    /// `present` when a checkout of the workspace provides it, `added`,
    /// `would add` on a dry run, `optional` when no variable requires it
    /// in local mode, `deployed` when a `[deployed.*]` table meets it,
    /// `contract` when a contract names its provider, or `unreachable`
    /// when mxv could not fetch its provider.
    state: &'static str,
    /// The contract that names the provider, or null when a repository
    /// does.
    contract: Option<String>,
    /// The file that declares the need, relative to the workspace.
    file: String,
    /// The line, counted from 1, of the need's table name.
    line: usize,
    /// The folder of the checkout that provides the need, or the folder
    /// of its `[deployed.*]` table, or null.
    folder: Option<String>,
    /// Why mxv could not fetch the provider, or null.
    reason: Option<String>,
}

impl NeededRow {
    /// Returns the row of `needed`.
    fn of(needed: &follow::Needed) -> Self {
        let (provider, contract) = match &needed.need.provider {
            Provider::Repo(origin) => (key_of(origin), None),
            Provider::Contract(contract) => (contract.clone(), Some(contract.clone())),
            other => (format!("{other:?}"), None),
        };
        Self {
            consumer: needed.consumer.clone(),
            need: needed.need.name.clone(),
            provider,
            state: needed.state.as_str(),
            contract,
            file: format!("{}/{MANIFEST_FILE}", needed.consumer),
            line: needed.need.line,
            folder: needed.folder.clone(),
            reason: needed.reason.clone(),
        }
    }
}

impl Row for NeededRow {
    const COLUMNS: &'static [&'static str] = &["consumer", "need", "provider", "state"];
    // An agent reads the file, line and folder of each need from the JSON.
    const WHOLE: bool = true;
    // A person copies the folder into the next command.
    const UNCUT_COLUMNS: &'static [&'static str] = &["consumer"];
}
