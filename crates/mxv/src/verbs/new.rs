//! `mxv new`, which makes a workspace, and the workspace manifest that it
//! copies into one.

use std::path::PathBuf;

use crumbkit::Run;
use multiverse::{
    Checkout, Cloned, Git, Joined, Manifest, ManifestCopy, Mode, NewOutcome, Repo, Workspace,
    WorkspaceName, WorkspaceState, Workspaces, checkout_prefix, in_quotes,
};

use super::committed::{Listed, listed};
use super::ignored::clone_into;
use super::password_note::password_notes;
use super::{parse_name, repo_of, starting, workspaces};
use crate::cli::NewArgs;
use crate::environment::Environment;
use crate::failures::MxvFailure;
use crate::failures::start::{Given, StartFailure};
use crate::misplaced;
use crate::processes;
use crate::rows::NewRow;
use crate::run_failures::RunFailure;

/// The workspace manifest that `new` copies into a new workspace, and the
/// file it comes from.
pub(super) struct Copied {
    /// The file: the `--manifest` file or a template.
    from: PathBuf,
    /// The manifest to write, which parses.
    manifest: ManifestCopy,
    /// The names of the checkouts that the manifest joins, which its units
    /// may refer to in a workspace of several repositories.
    joined: Joined,
}

/// Returns the repositories that `args` names, each with the folder that
/// its `--as` gives and the branch that its `--branch` or `--pr` names. The
/// run is a dry run when `dry_run` is true.
fn repos(
    environment: &Environment,
    workspaces: &mut Workspaces<Git>,
    args: &NewArgs,
    dry_run: bool,
) -> Result<Vec<Repo>, crumbkit::Error> {
    let mut repos = Vec::new();
    for (index, given) in args.repos.repos.iter().enumerate() {
        let repo = repo_of(
            environment,
            workspaces,
            Some(&given.path),
            given.folder.as_deref(),
        )?;
        repos.push(starting(repo, given.start.as_ref(), index, || {
            Given::new(args, dry_run)
        })?);
    }
    Ok(repos)
}

/// Returns the names that the checkouts of `repos` declare in their own
/// `mxv.toml`, prefixed as a workspace with several checkouts prefixes
/// them, for checking a workspace manifest that refers to them. A
/// repository whose `mxv.toml` does not parse adds none.
fn joined_names(workspaces: &Workspaces<Git>, repos: &[Repo]) -> Result<Joined, MxvFailure> {
    let mut joined = Joined::default();
    for repo in repos {
        let (source, folder) = workspaces.resolve(repo)?;
        joined.add_checkout(&folder);
        if let Ok(Some(own)) = Manifest::read(&source) {
            joined.add_prefixed(&own, &checkout_prefix(&folder));
        }
    }
    Ok(joined)
}

/// Returns the workspace manifest that `new` copies: the `--manifest`
/// file when `args` names one, or else, for a workspace of one
/// repository, the template in `$XDG_CONFIG_HOME/mxv/templates` that lists
/// the repository's origin, or else none. A workspace of several
/// repositories copies no template, because a template names one origin.
/// It also returns the warnings to report: the templates that it skipped,
/// and the tables of the copied manifest that mxv ignores although their
/// names are close to its own. `root` is the root of the workspaces.
fn copied(
    environment: &Environment,
    workspaces: &Workspaces<Git>,
    args: &NewArgs,
    repos: &[Repo],
    root: &std::path::Path,
) -> Result<(Option<Copied>, Vec<String>), crumbkit::Error> {
    let (copied, mut warnings) = if let Some(file) = &args.manifest {
        // A relative path is shown from the current directory, as the
        // shell that typed it reads it.
        let from = match environment.current_dir() {
            Some(dir) if file.is_relative() => dir.join(file),
            _ => file.clone(),
        };
        let joined = if repos.len() > 1 {
            joined_names(workspaces, repos)?
        } else {
            Joined::default()
        };
        // The workspace manifest of several repositories refers to names
        // that their clones declare, so the library checks it against the
        // clones once it has made them.
        let manifest = if repos.len() > 1 {
            Manifest::read_named_unchecked(&from)
        } else {
            Manifest::read_named(&from)
        }
        .map_err(RunFailure::manifest)?;
        workspaces
            .check_manifest_source(&from, root)
            .map_err(MxvFailure::from)?;
        let copied = Copied {
            from,
            manifest,
            joined,
        };
        (Some(copied), Vec::new())
    } else if let [repo] = repos {
        let templates = environment.templates()?;
        let found = workspaces
            .template(&templates, repo, root)
            .map_err(MxvFailure::from)?;
        let copied = found.template.map(|template| Copied {
            from: template.path,
            manifest: template.manifest,
            joined: Joined::default(),
        });
        (copied, found.skipped)
    } else {
        (None, Vec::new())
    };
    if let Some(copied) = &copied
        && let Ok(manifest) = copied.parse()
    {
        warnings.extend(manifest.warnings);
    }
    Ok((copied, warnings))
}

impl Copied {
    /// Returns the copied manifest, parsed with the names of the checkouts
    /// that it joins.
    pub(super) fn parse(&self) -> Result<Manifest, multiverse::ManifestError> {
        Manifest::parse_joining(self.manifest.text(), &self.from, &self.joined)
    }
}

/// Creates the workspace that `args` names, or plans it on a dry run. The
/// refusal of a `--repo` that names no repository names the one that the
/// caller means, when mxv can tell.
pub(crate) fn new(
    output: &Run,
    environment: &Environment,
    args: &NewArgs,
) -> Result<NewRow, crumbkit::Error> {
    create(output, environment, args)
        .map_err(|error| misplaced::value::of_new(error, environment, args, output.is_dry_run()))
}

/// Creates or plans the workspace, as [`new`] does.
fn create(
    output: &Run,
    environment: &Environment,
    args: &NewArgs,
) -> Result<NewRow, crumbkit::Error> {
    let name = parse_name(&args.name)?;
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
    let listed = match &args.repos.from {
        // A taken name is reported before the fetch of the repository.
        Some(from) => match workspaces.find(&name).map_err(MxvFailure::from)? {
            Some(found) => return Err(taken(&name, &found).into()),
            None => Some(listed(
                environment,
                &mut workspaces,
                args,
                from,
                output.is_dry_run(),
            )?),
        },
        None => None,
    };
    let repos = match &listed {
        Some(listed) => listed.repos.clone(),
        None => repos(environment, &mut workspaces, args, output.is_dry_run())?,
    };
    let (copied, warnings) = copied(environment, &workspaces, args, &repos, &root.path)?;
    let manifest = copied.as_ref().map(|copied| &copied.manifest);
    // The lock stays held until the ignored directories are copied, so a
    // command such as `mxv remove` cannot delete the checkouts while they
    // are made. A name that a workspace already holds is reported before
    // the lock, so it does not wait for another command that holds it.
    let lock = if mode == Mode::Change {
        if let Some(found) = workspaces.find(&name).map_err(MxvFailure::from)? {
            return Err(taken(&name, &found).into());
        }
        Some(processes::lock(environment, &name)?)
    } else {
        None
    };
    let outcome = workspaces
        .create_repos(&root.path, &name, &repos, mode, manifest)
        .map_err(MxvFailure::from)?;
    match outcome {
        NewOutcome::Created(workspace) | NewOutcome::Planned(workspace) => {
            let cloned = if args.no_clone {
                Cloned::default()
            } else {
                let checkouts: Vec<&Checkout> = workspace.checkouts.iter().collect();
                clone_into(
                    environment,
                    &workspaces,
                    &workspace,
                    &checkouts,
                    mode,
                    copied.as_ref(),
                )?
            };
            let from = copied.as_ref().map(|copied| copied.from.as_path());
            let workspace = if mode == Mode::Change && !args.board_mount.is_empty() {
                workspaces
                    .record_board_mounts(&workspace, args.board_mount.clone())
                    .map_err(MxvFailure::from)?
            } else {
                workspace
            };
            let notes = password_notes(&workspaces, &workspace.checkouts, mode);
            let planned = listed.as_ref().filter(|_| mode == Mode::DryRun);
            if let Some(listed) = planned {
                crate::say(&[listed.unchecked_line()]);
            }
            let origins = origins(args, &workspace);
            let row = NewRow::new(&workspace, &root, cloned, from)
                .with_origins(
                    origins
                        .iter()
                        .map(|(name, at)| format!("{name}: {at}"))
                        .collect(),
                )
                .with_listing(
                    listed.as_ref().map(|listed| listed.file.clone()),
                    planned.map(Listed::unchecked),
                )
                .with_warnings(&warnings)
                .with_notes(&notes);
            // The checks may take a while, so the lock is released first.
            drop(lock);
            crate::say(&notes);
            // A fitted table cuts a long cell, so a person reads each origin
            // that mxv chose on a line of its own too.
            let chosen = origins.iter().map(|(name, at)| {
                format!(
                    "note: the checkout {} is of {}",
                    in_quotes(name),
                    in_quotes(at)
                )
            });
            crate::say(&chosen.collect::<Vec<_>>());
            if mode == Mode::Change {
                crate::preflight::announce(environment, &workspace);
            }
            Ok(row)
        }
        NewOutcome::NameTaken(found) => Err(taken(&name, &found).into()),
        NewOutcome::StartRefused(refusal) => {
            Err(StartFailure::new(refusal, Given::new(args, output.is_dry_run())).into())
        }
        NewOutcome::PathTaken(path) => Err(MxvFailure::DirectoryTaken { path }.into()),
        NewOutcome::BranchTaken { repository, branch } => {
            Err(MxvFailure::BranchExists { repository, branch }.into())
        }
        NewOutcome::FolderTaken {
            index,
            folder,
            repository,
        } => Err(folder_refused(
            listed,
            index,
            MxvFailure::FolderTaken { repository, folder },
        )),
        NewOutcome::BadFolder {
            index,
            folder,
            reason,
            ..
        } => Err(folder_refused(
            listed,
            index,
            MxvFailure::BadFolder { folder, reason },
        )),
        NewOutcome::ManifestRefused(error) => Err(RunFailure::manifest(error).into()),
    }
}

/// Returns the name of each checkout of `workspace` whose repository `args`
/// gave by a short name, with the origin that mxv chose for it. The checkouts
/// are in the order of the repositories.
fn origins<'a>(args: &'a NewArgs, workspace: &'a Workspace) -> Vec<(&'a str, &'a str)> {
    let given = args.repos.repos.iter().zip(&workspace.checkouts);
    given
        .filter_map(|(repo, checkout)| Some((checkout.name.as_str(), repo.origin.as_deref()?)))
        .collect()
}

/// Returns the failure `refused` of the repository at the place `index`,
/// which cannot take its folder, with the step that fits a `--from` when
/// `listed` holds one.
fn folder_refused(listed: Option<Listed>, index: usize, refused: MxvFailure) -> crumbkit::Error {
    match listed {
        Some(listed) => listed.folder_refused(index, refused).into(),
        None => refused.into(),
    }
}

/// Returns the failure of `mxv new` for a name that the workspace `found`
/// holds: `creating` when an earlier `mxv new` did not finish it, so the
/// hint names `mxv remove`, and `exists` otherwise.
fn taken(name: &WorkspaceName, found: &Workspace) -> MxvFailure {
    if found.state() == WorkspaceState::Creating {
        MxvFailure::Creating {
            name: name.to_string(),
        }
    } else {
        MxvFailure::Exists {
            name: name.to_string(),
        }
    }
}
