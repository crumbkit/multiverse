//! The documents of the workspace verbs `new`, `add`, `list`, `show`, `cd`
//! and `remove`, the steps that they share, and `mxv cd`. Each other verb
//! has a module of its own, and `clean` lives outside this one.

use crumbkit::{Batch, Document, Listing, Prose};
use multiverse::{
    Checkout, ChosenBy, Git, Host, Repo, RepoSource, Store, WorkspaceName, Workspaces,
};

use crate::cli::{CdArgs, StartArg};
use crate::environment::Environment;
use crate::failures::MxvFailure;
use crate::failures::start::{Given, StartFailure};
use crate::processes;
use crate::rows::{NewRow, RemovalResult, ShowRow, WorkspaceRow};
use crate::source;

mod add;
mod committed;
mod ignored;
mod list;
mod new;
mod password_note;
mod remove;
mod services;
mod stopped;
#[cfg(test)]
mod tests;

pub(crate) use add::{NamedBy, add, add_with_warnings};
pub(crate) use list::{default_rows, finish_list, show};
pub(crate) use new::new;
pub use password_note::password_note;
pub(crate) use remove::remove;
pub(crate) use services::{service_dir, services_clause};

/// The document that `mxv new` prints.
pub(crate) const NEW: Document<NewRow> = Document::new(
    "mxv",
    "new",
    1,
    "The workspace that the run created, or would create on a dry run, and the ignored directories that it cloned into the checkout.",
);

/// The document that `mxv add` prints.
pub(crate) const ADD: Document<NewRow> = Document::new(
    "mxv",
    "add",
    1,
    "The workspace with the checkout that the run added, or would add on a dry run, and the ignored directories that it cloned into the new checkout.",
);

/// The document that `mxv list` prints.
pub(crate) const LIST: Document<Listing<WorkspaceRow>> = Document::new(
    "mxv",
    "list",
    1,
    "One page of the workspaces, in name order, and the number of workspaces.",
)
.when_empty("no workspace exists yet");

/// The document that `mxv show` prints.
pub(crate) const SHOW: Document<Batch<ShowRow, MxvFailure>> = Document::new(
    "mxv",
    "show",
    2,
    "The workspaces with the given names, with their sizes on disk when --sizes is given, and a failure for each name that no workspace has.",
);

/// The document that `mxv cd` prints.
pub(crate) const CD: Document<Prose<String>> = Document::new(
    "mxv",
    "cd",
    1,
    "The directory of the workspace or of one of its checkouts.",
);

/// The document that `mxv remove` prints.
pub(crate) const REMOVE: Document<Prose<RemovalResult>> = Document::new(
    "mxv",
    "remove",
    1,
    "What the run removed, deleted and kept, or would on a dry run.",
);

/// Returns `text` as a workspace name.
pub(crate) fn parse_name(text: &str) -> Result<WorkspaceName, MxvFailure> {
    text.parse().map_err(|reason| MxvFailure::BadName {
        name: text.to_owned(),
        reason,
    })
}

/// Returns the store of the workspace records that `environment` names.
pub(crate) fn store(environment: &Environment) -> Result<Store, MxvFailure> {
    Ok(Store::new(environment.records()?))
}

/// Returns the workspaces whose records `environment` names, made by git.
pub(crate) fn workspaces(environment: &Environment) -> Result<Workspaces<Git>, MxvFailure> {
    Ok(Workspaces::new(store(environment)?, Git)
        .with_host(Host::mxv())
        .with_mirrors(environment.mirrors()?))
}

/// Returns the workspaces whose records `environment` names, made by git,
/// with the disposable globs of the config file.
pub(crate) fn configured(environment: &Environment) -> Result<Workspaces<Git>, MxvFailure> {
    Ok(workspaces(environment)?.with_disposable(environment.config()?.disposable))
}

/// Returns the repository or origin that the `--repo` value `path` names,
/// as [`RepoSource::from_argument`] reads it, with the folder `folder`, when
/// one is given. A repository passes [`source::check`], and its path is then the top
/// directory that the check found. A path without a repository fails here, so that
/// no later step looks at it again. `workspaces` then read a submodule or a linked
/// worktree through the git directory that the check found.
fn repo_of(
    environment: &Environment,
    workspaces: &mut Workspaces<Git>,
    path: Option<&std::path::Path>,
    folder: Option<&str>,
) -> Result<Repo, crumbkit::Error> {
    let mut source =
        RepoSource::from_argument(path.unwrap_or("".as_ref())).map_err(MxvFailure::from)?;
    if let RepoSource::Path(path) = &mut source {
        let judged = source::check(environment, path)?;
        let judged = judged.map_err(MxvFailure::from)?;
        *path = judged.root;
        if let Some(inner) = judged.inner {
            workspaces.read_through(inner);
        }
    }
    let repo = Repo::of(source, ChosenBy::Person);
    match folder {
        Some(folder) => Ok(repo
            .with_folder(folder)
            .map_err(|reason| MxvFailure::BadFolder {
                folder: folder.to_owned(),
                reason,
            })?),
        None => Ok(repo),
    }
}

/// Returns `repo`, the one at the place `index` of the command line, on the
/// branch that `start` names, when the caller gave one. `given` returns what
/// the caller gave, which the refusal of a branch's name repeats.
fn starting(
    repo: Repo,
    start: Option<&StartArg>,
    index: usize,
    given: impl Fn() -> Given,
) -> Result<Repo, StartFailure> {
    match start.map(StartArg::read) {
        None => Ok(repo),
        Some(Ok(start)) => Ok(repo.starting_on(start)),
        Some(Err((branch, rule))) => Err(StartFailure::invalid(index, branch, rule, given())),
    }
}

/// Returns the directory of the workspace that `args` names, or of its
/// checkout in the folder that `args` names.
pub(crate) fn cd(environment: &Environment, args: &CdArgs) -> Result<Prose<String>, MxvFailure> {
    let name = parse_name(&args.name)?;
    let store = store(environment)?;
    let workspace = store.read(&name)?.ok_or(MxvFailure::NotFound {
        name: name.to_string(),
    })?;
    processes::touch_named(environment, &workspace.name);
    let folder_of = |checkout: &&Checkout| Some(&checkout.name) == args.checkout.as_ref();
    let workspace = processes::settled(
        || environment.runs(),
        &store,
        &workspace,
        |workspace| {
            processes::refuse_creating(workspace)?;
            let mirrors = environment.mirrors()?;
            let named = workspace.checkouts.iter().find(folder_of);
            if named.is_some_and(|checkout| workspace.is_unfinished(checkout))
                && let Some(failure) = crate::failures::add::unfinished(workspace, Some(&mirrors))
            {
                return Err(failure);
            }
            Ok(())
        },
    )?;
    let Some(folder) = &args.checkout else {
        return Ok(Prose::new(workspace.path.display().to_string()));
    };
    let checkout =
        workspace
            .checkouts
            .iter()
            .find(folder_of)
            .ok_or_else(|| MxvFailure::CheckoutNotFound {
                name: name.to_string(),
                checkout: folder.clone(),
                checkouts: workspace
                    .checkouts
                    .iter()
                    .map(|checkout| checkout.name.clone())
                    .collect(),
            })?;
    Ok(Prose::new(checkout.path.display().to_string()))
}
