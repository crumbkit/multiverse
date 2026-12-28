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

use std::collections::BTreeMap;
use std::process::ExitCode;

use crumbkit::{Batch, Code, Document, Run};
use multiverse::needs;
use multiverse::needs::follow::{
    self, Consumer, Fetch, Fetched, Known, Walk, checkout_of, walk_needs,
};
use multiverse::{
    Git, MANIFEST_FILE, Manifest, RepoOrigin, Workspace, WorkspaceKind, Workspaces, in_quotes,
    printable,
};

use crate::cli::AddArgs;
use crate::environment::Environment;
use crate::failures::MxvFailure;
use crate::failures::add::Given;
use crate::run_failures::RunFailure;
use crate::verbs::NamedBy;
use crate::{processes, verbs};

pub(crate) mod failures;
mod row;
#[cfg(test)]
mod tests;

use failures::refused;
use row::{NeededRow, batch};

/// The code of a provider that mxv could not fetch.
pub const NEEDS_UNREACHABLE: Code = Code::from_spelling("mxv::needs::unreachable");

/// The document that `mxv add --needed` prints.
pub(crate) const NEEDED: Document<Batch<NeededRow, crumbkit::Error>> = Document::new(
    "mxv",
    "needed",
    1,
    "Each need of the workspace's checkouts and of each provider that the walk added, with the checkout that provides it and what the walk did, a failure for each provider that mxv could not fetch, and the failure of the add that stopped the run.",
);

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
/// need with a failure for each provider that mxv could not fetch and for the
/// add that failed.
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
    // `mxv add` adds nothing to a workspace of worktrees, whatever the folder,
    // so the step of a refused folder would fail there.
    if !walk.adds.is_empty() && workspace.kind == WorkspaceKind::Worktree {
        let name = workspace.name.to_string();
        return Err(MxvFailure::Worktrees { name }.into());
    }
    // The dry run refuses as the run does, and the run adds nothing when a
    // later add would fail on its folder.
    let clash = walk
        .clash(|folder| workspaces.provider_folder(&workspace, folder))
        .map_err(MxvFailure::from)?;
    if let Some(clash) = clash {
        return Err(refused(clash, given));
    }
    let without = walk
        .no_manifest
        .iter()
        .map(|origin| no_manifest_line(&key_of(origin)));
    let unparsed = walk
        .unparsed
        .iter()
        .map(|(origin, reason)| unparsed_line(&key_of(origin), reason));
    crate::say(&without.chain(unparsed).collect::<Vec<_>>());
    let adds = if output.is_dry_run() {
        Adds::default()
    } else {
        add_each(output, environment, &workspace, args, &mut walk)
    };
    Ok(batch(&walk, adds, &given))
}

/// What the adds of a run gave.
#[derive(Default)]
struct Adds {
    /// The warnings of each add under the provider's folder, without one that
    /// an earlier add of the run gave.
    warned: BTreeMap<String, Vec<String>>,
    /// The add that failed, which stopped the run.
    stopped: Option<Stopped>,
}

/// An add that failed.
struct Stopped {
    /// The origin key of the provider.
    provider: String,
    /// Why the add failed.
    failure: crumbkit::Error,
}

/// Adds each provider of `walk` to `workspace` with `mxv add`, in the
/// order the walk found them, and marks each one added. It stops at the
/// first add that fails and marks the providers that are left as not added,
/// so the providers added before it stay, and a rerun adds the rest.
///
/// It returns the warnings of each add, and also prints each on standard
/// error right after its add, so a run that is killed has shown them.
fn add_each(
    output: &Run,
    environment: &Environment,
    workspace: &Workspace,
    args: &AddArgs,
    walk: &mut Walk,
) -> Adds {
    let adds = walk.adds.clone();
    let mut warned: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (index, (origin, folder)) in adds.iter().enumerate() {
        let add = AddArgs {
            workspace: Some(workspace.name.to_string()),
            repo: None,
            folder: None,
            branch: None,
            pr: None,
            no_clone: args.no_clone,
            // A workspace of one checkout needs its manifest when it gains
            // its second, so only the first add takes it.
            manifest: args.manifest.clone().filter(|_| index == 0),
            dry_run: args.dry_run,
            // `mxv add` reads the flag only for the next step of a
            // refusal, which repeats the caller's `--needed`.
            needed: true,
        };
        let mut warnings =
            match verbs::add_with_warnings(output, environment, &add, NamedBy::Need(origin)) {
                Ok((_, warnings)) => warnings,
                Err(failure) => {
                    let provider = key_of(origin);
                    walk.not_added(folder, &stopped_reason(&provider));
                    let stopped = Some(Stopped { provider, failure });
                    return Adds { warned, stopped };
                }
            };
        warnings.retain(|warning| !warned.values().flatten().any(|earlier| earlier == warning));
        crate::warn(&warnings);
        warned.insert(folder.clone(), warnings);
        walk.added(folder);
    }
    Adds {
        warned,
        stopped: None,
    }
}

/// Returns why a run did not reach a provider, after the add of the one whose
/// origin's key is `failed` failed.
fn stopped_reason(failed: &str) -> String {
    format!(
        "mxv stopped before adding it, because the add of {} failed",
        in_quotes(failed)
    )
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
        in_quotes(key)
    )
}

/// Returns the line of standard error that says that the `mxv.toml` of the
/// provider whose origin's key is `key` does not parse, for `reason`, so the
/// walk follows each of its needs, with each control and format character of
/// both escaped. `reason` leaves out each value that could be a secret.
fn unparsed_line(key: &str, reason: &str) -> String {
    format!(
        "info: {} has an mxv.toml on its default branch that does not parse, so mxv follows each of its needs as required: {}",
        in_quotes(key),
        printable(reason)
    )
}

/// Returns the origin key of `origin`, such as `github.com/acme/auth`, or
/// the origin as the manifest gives it, without an SSH user other than
/// `git`, when it has no key.
fn key_of(origin: &RepoOrigin) -> String {
    origin
        .origin_key()
        .unwrap_or_else(|| origin.without_another_user())
}
