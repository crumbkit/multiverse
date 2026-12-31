//! `mxv add`, which adds a checkout to a workspace.

use std::path::Path;

use crumbkit::Run;
use multiverse::{
    AddOutcome, ChosenBy, Cloned, Git, Manifest, ManifestCopy, Mode, Repo, RepoOrigin, RepoSource,
    Workspace, Workspaces, in_quotes,
};

use super::ignored::clone_into;
use super::password_note::password_notes;
use super::{parse_name, repo_of, starting, store, workspaces};
use crate::cli::AddArgs;
use crate::environment::Environment;
use crate::failures::MxvFailure;
use crate::failures::add::{Given, unfinished};
use crate::failures::start::{Given as StartGiven, StartFailure};
use crate::misplaced;
use crate::processes;
use crate::rows::NewRow;
use crate::run_failures::RunFailure;

/// Who named the repository that an `mxv add` adds.
#[derive(Clone, Copy, Debug)]
pub(crate) enum NamedBy<'a> {
    /// The person, with the `--repo` of the command.
    Argument,
    /// A need of a checkout, whose `repo` a committed file holds.
    Need(&'a RepoOrigin),
}

impl NamedBy<'_> {
    /// Returns the repository to add, where `args` hold the `--repo` and the
    /// `--as` of the person. The `repo` of a need always names an origin, also
    /// when a directory has its name, so the add takes the repository whose
    /// needs the walk read.
    fn repo(
        self,
        environment: &Environment,
        workspaces: &mut Workspaces<Git>,
        args: &AddArgs,
    ) -> Result<Repo, crumbkit::Error> {
        match self {
            Self::Argument => repo_of(
                environment,
                workspaces,
                args.repo.as_deref(),
                args.folder.as_deref(),
            ),
            Self::Need(origin) => Ok(Repo::of(
                RepoSource::Origin(origin.clone()),
                ChosenBy::Committed,
            )),
        }
    }
}

/// Adds the checkout that `args` names to a workspace, or plans it on a
/// dry run. It holds the workspace's lock, which `up` and `down` take,
/// refuses a workspace that another workspace of the name replaced while
/// it waited for the lock, as [`processes::Context::lock`] does, and
/// refuses while the workspace's units run, because
/// adding a second checkout renames the first checkout's units and ports.
pub(crate) fn add(
    output: &Run,
    environment: &Environment,
    args: &AddArgs,
) -> Result<NewRow, crumbkit::Error> {
    let (row, warnings) = add_with_warnings(output, environment, args, NamedBy::Argument)?;
    Ok(row.with_warnings(&warnings))
}

/// Adds the checkout of the repository that `named` gives, as [`add`] does,
/// and returns its warnings beside the row, for a caller that prints another
/// document.
pub(crate) fn add_with_warnings(
    output: &Run,
    environment: &Environment,
    args: &AddArgs,
    named: NamedBy<'_>,
) -> Result<(NewRow, Vec<String>), crumbkit::Error> {
    let mode = if output.is_dry_run() {
        Mode::DryRun
    } else {
        Mode::Change
    };
    let root = environment.root()?;
    let mut workspaces = workspaces(environment)?;
    if output.progress_allowed() {
        workspaces = workspaces.with_mirror_notice(crate::mirror_wait_notice);
    }
    let workspace = match &args.workspace {
        Some(text) => {
            let name = parse_name(text)?;
            workspaces
                .find(&name)
                .map_err(MxvFailure::from)?
                .ok_or_else(|| MxvFailure::NotFound { name: text.clone() })?
        }
        None => {
            processes::current(&store(environment)?, environment)?.ok_or(RunFailure::NotCurrent)?
        }
    };
    let name = workspace.name.clone();
    if mode == Mode::Change {
        processes::touch_named(environment, &name);
    }
    let given = Given::new(args, name.as_str(), output.is_dry_run());
    let started = || StartGiven::Add(Box::new(given.clone()));
    let told = |error| misplaced::value::of_add(error, environment, args, &given);
    let repo = named
        .repo(environment, &mut workspaces, args)
        .map_err(told)?;
    let repo = starting(repo, args.start().as_ref(), 0, started)?;
    let manifest = copied(environment, &workspaces, args, &root.path)?;
    // The record under the lock may differ from the one read before the
    // wait, such as in its ports or volumes, so the checks below read it.
    let (_lock, workspace) = processes::lock_workspace(environment, &workspace)?;
    let running = processes::running(environment, &workspace)?;
    if !running.is_empty() {
        return Err(RunFailure::Running {
            workspace: name.to_string(),
            processes: running,
        }
        .into());
    }
    // Adding a checkout prefixes the names of the first checkout's
    // volumes, so a volume that holds data under its old name would be
    // left behind. `add` refuses before it clones anything.
    let volumes = environment
        .runs()?
        .renamed_volumes(&workspace)
        .map_err(MxvFailure::from)?;
    if !volumes.is_empty() {
        return Err(RunFailure::VolumeRenamed {
            workspace: name.to_string(),
            volumes,
            given: Box::new(given),
        }
        .into());
    }
    let outcome = workspaces
        .add(&name, &repo, mode, manifest.as_ref())
        .map_err(|error| told(MxvFailure::from(error).into()))?;
    let mut not_listed = None;
    let workspace = match outcome {
        AddOutcome::Added(workspace) | AddOutcome::Planned(workspace) => workspace,
        AddOutcome::AddedUnlisted(workspace) => {
            not_listed = unlisted(&workspace);
            workspace
        }
        AddOutcome::NotFound => {
            return Err(MxvFailure::NotFound {
                name: name.to_string(),
            }
            .into());
        }
        AddOutcome::Creating(_) => {
            return Err(MxvFailure::Creating {
                name: name.to_string(),
            }
            .into());
        }
        AddOutcome::Worktrees(_) => {
            return Err(MxvFailure::Worktrees {
                name: name.to_string(),
            }
            .into());
        }
        AddOutcome::FolderTaken {
            folder, repository, ..
        } => return Err(MxvFailure::FolderTaken { repository, folder }.into()),
        AddOutcome::StartRefused(refusal) => {
            return Err(StartFailure::new(refusal, started()).into());
        }
        AddOutcome::BranchTaken { repository, branch } => {
            return Err(MxvFailure::BranchExists { repository, branch }.into());
        }
        AddOutcome::BadFolder { folder, reason, .. } => {
            return Err(MxvFailure::BadFolder { folder, reason }.into());
        }
        AddOutcome::ManifestNeeded {
            manifest, folder, ..
        } => {
            return Err(given.needs_manifest(manifest, folder).into());
        }
        AddOutcome::ManifestRefused(error) => {
            return Err(RunFailure::manifest_of(&workspace)(error).into());
        }
        AddOutcome::Incomplete { workspace, .. } => {
            match unfinished(&workspace, Some(&environment.mirrors()?)) {
                Some(failure) => return Err(failure.into()),
                None => workspace,
            }
        }
        AddOutcome::ExistingFolderInvalid { folder, reason, .. } => {
            return Err(MxvFailure::ExistingFolderInvalid {
                name: name.to_string(),
                folder,
                reason,
            }
            .into());
        }
        AddOutcome::ResumeBlocked { path, reason, .. } => {
            return Err(MxvFailure::ResumeBlocked {
                name: name.to_string(),
                path,
                reason,
            }
            .into());
        }
    };
    let cloned = match workspace.checkouts.last() {
        Some(added) if !args.no_clone => {
            clone_into(environment, &workspaces, &workspace, &[added], mode, None)?
        }
        _ => Cloned::default(),
    };
    let mut warnings = workspace
        .manifest()
        .map(|manifest| {
            manifest
                .map(|manifest| manifest.warnings)
                .unwrap_or_default()
        })
        .unwrap_or_else(|error| vec![error.to_string()]);
    warnings.extend(not_listed);
    let notes = password_notes(&workspaces, workspace.checkouts.last(), mode);
    crate::say(&notes);
    let row = NewRow::new(&workspace, &root, cloned, None).with_notes(&notes);
    Ok((row, warnings))
}

/// Returns the workspace manifest that `--manifest` names, whose relative path
/// starts at the current directory, or `None` without the flag. `root` is the
/// root of the workspaces.
fn copied(
    environment: &Environment,
    workspaces: &Workspaces<Git>,
    args: &AddArgs,
    root: &Path,
) -> Result<Option<ManifestCopy>, crumbkit::Error> {
    let Some(file) = &args.manifest else {
        return Ok(None);
    };
    let from = match environment.current_dir() {
        Some(dir) if file.is_relative() => dir.join(file),
        _ => file.clone(),
    };
    let copy = Manifest::read_named_unchecked(&from).map_err(RunFailure::manifest)?;
    workspaces
        .check_manifest_source(&from, root)
        .map_err(MxvFailure::from)?;
    Ok(Some(copy))
}

/// Returns the warning that the `AGENTS.md` of `workspace` does not list its
/// last checkout, which mxv just added.
fn unlisted(workspace: &Workspace) -> Option<String> {
    workspace.checkouts.last().map(|added| {
        format!(
            "mxv did not find the text that it wrote in {}, so it left that file as it is, and the file does not list the new checkout {}",
            in_quotes(&workspace.agents_file().display()),
            in_quotes(&added.name)
        )
    })
}
