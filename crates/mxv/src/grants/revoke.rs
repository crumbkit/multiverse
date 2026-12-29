//! The verb `revoke` and its result.
//!
//! `mxv revoke` removes the permission grant and the secret grant of each
//! repository of a workspace, in every workspace that contains the repository,
//! after a question that `--yes` answers, so an agent can revoke but never
//! grant.

use std::fmt;
use std::process::ExitCode;

use clap::Args;
use crumbkit::{Document, Prose, Run, Yes};
use multiverse::phase::Revoked;
use multiverse::{Error, GrantRepository, Runs, Store, WorkspaceName};
use schemars::JsonSchema;
use serde::Serialize;

use super::{and_list, called, in_quotes, named_apart};
use crate::environment::Environment;
use crate::failures::{MxvFailure, shown};
use crate::run_failures::{RevokeFailure, Revokee};
use crate::verbs::parse_name;

/// The document that `mxv revoke` prints.
pub(crate) const REVOKE: Document<Prose<RevokeList>> = Document::new(
    "mxv",
    "revoke",
    1,
    "Each repository whose grants the run removed, with its workspaces and whether it held a permission grant and a secret grant.",
);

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

/// Removes the permission grant and the secret grant of each repository of each
/// workspace that `args` names, and the workspace's own, after the person
/// confirms or with `--yes`. When none of them holds a grant, it asks
/// nothing. Units that run keep running.
///
/// # Errors
///
/// Returns [`MxvFailure::NotFound`] when a named workspace has no record,
/// the failure of `confirm` when no person confirms and `--yes` is absent,
/// with nothing removed, [`RevokeFailure::Busy`] when another grant holds a
/// lock, and [`RevokeFailure::Unfinished`] when a grant file cannot be opened
/// or removed.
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

/// A repository whose grants a run revokes, or a workspace.
struct Target {
    /// The repository.
    repository: GrantRepository,
    /// The named workspaces that contain it.
    workspaces: Vec<String>,
    /// The grants that it held before the run removed any. A combined file of an
    /// earlier mxv can hold the grants of several repositories, and the first of
    /// them removes it.
    held: Revoked,
}

impl Target {
    /// Reports whether the repository held a grant.
    const fn holds(&self) -> bool {
        self.held.permissions || self.held.secrets
    }

    /// Returns what a failure names.
    fn revokee(&self) -> Revokee {
        Revokee {
            name: self.repository.repository().to_owned(),
            workspace: self.repository.is_workspace(),
        }
    }
}

/// Revokes the grants of the repositories of the workspaces `names`, after
/// `confirm` accepts the question. When none of those repositories holds a
/// grant, it asks nothing and removes nothing.
///
/// # Errors
///
/// Returns the errors of [`revoke`]: [`RevokeFailure::Busy`] when another grant
/// holds a repository's lock, with the grants before it removed, and
/// [`RevokeFailure::Unfinished`] after it went through every repository when a
/// file of one could not be opened or removed.
pub(super) fn revoke_with(
    confirm: &mut dyn FnMut(&str) -> Result<(), crumbkit::Error>,
    runs: &Runs,
    store: &Store,
    names: &[WorkspaceName],
) -> Result<Prose<RevokeList>, crumbkit::Error> {
    let mut targets: Vec<Target> = Vec::new();
    for name in names {
        let workspace =
            store
                .read(name)
                .map_err(MxvFailure::from)?
                .ok_or_else(|| MxvFailure::NotFound {
                    name: name.to_string(),
                })?;
        for repository in GrantRepository::of(&workspace) {
            let mut listed = targets.iter_mut();
            if let Some(target) = listed.find(|target| target.repository.same_grant(&repository)) {
                if !target.workspaces.contains(&name.to_string()) {
                    target.workspaces.push(name.to_string());
                }
                continue;
            }
            let target = Target {
                held: runs.held(&repository),
                repository,
                workspaces: vec![name.to_string()],
            };
            // Few workspaces hold a grant of their own, so one without it is
            // not worth a line.
            if target.holds() || !target.repository.is_workspace() {
                targets.push(target);
            }
        }
    }
    // Nothing to remove needs no question. A grant written after this
    // check is left, and the report says the repository held none.
    if !targets.iter().any(Target::holds) {
        let rows = targets.into_iter().map(RevokedRow::of);
        return Ok(Prose::new(RevokeList {
            repositories: rows.collect(),
        }));
    }
    confirm(&revoke_question(&targets))?;
    let mut repositories = Vec::new();
    // The repositories of which a grant file may be left, and each failure. Two
    // repositories can fail on one file, which the failure names once.
    let mut unfinished: Vec<Target> = Vec::new();
    let mut failed: Vec<MxvFailure> = Vec::new();
    let mut finished = Vec::new();
    let mut rest = targets.into_iter();
    while let Some(mut target) = rest.next() {
        match runs.revoke(&target.repository) {
            Ok(revoked) => {
                target.held.permissions |= revoked.permissions;
                target.held.secrets |= revoked.secrets;
                finished.push(target.revokee());
                repositories.push(RevokedRow::of(target));
            }
            Err(errors) => {
                if let [Error::GrantsBusy { path }] = &errors[..] {
                    let left = std::iter::once(target).chain(rest).chain(unfinished);
                    let (left, workspaces) = names_of(&left.collect::<Vec<_>>());
                    return Err(RevokeFailure::Busy {
                        revoked: repositories.into_iter().map(|row| row.repository).collect(),
                        left,
                        path: path.clone(),
                        workspaces,
                    }
                    .into());
                }
                for error in errors.into_iter().map(MxvFailure::from) {
                    let text = error.to_string();
                    if !failed.iter().any(|known| known.to_string() == text) {
                        failed.push(error);
                    }
                }
                unfinished.push(target);
            }
        }
    }
    let mut failed = failed.into_iter();
    if let Some(error) = failed.next() {
        let (_, workspaces) = names_of(&unfinished);
        return Err(RevokeFailure::Unfinished {
            error: Box::new(error),
            others: failed.collect(),
            revoked: finished,
            left: unfinished.iter().map(Target::revokee).collect(),
            workspaces,
        }
        .into());
    }
    Ok(Prose::new(RevokeList { repositories }))
}

/// Returns the names of `targets`, and of the named workspaces that contain them.
fn names_of(targets: &[Target]) -> (Vec<String>, Vec<String>) {
    let mut workspaces: Vec<String> = Vec::new();
    for name in targets.iter().flat_map(|target| &target.workspaces) {
        if !workspaces.contains(name) {
            workspaces.push(name.clone());
        }
    }
    let names = targets.iter();
    let names = names.map(|target| target.repository.repository().to_owned());
    (names.collect(), workspaces)
}

/// Returns the question that asks a person to revoke the grants of
/// `targets`, without the `[y/N]` that `confirm` adds.
fn revoke_question(targets: &[Target]) -> String {
    let after = "Units that run keep running; the next `mxv up` or `mxv restart` asks again, except for routine access, which needs no yes.";
    if let [target] = targets {
        let name = in_quotes(target.repository.repository());
        let (of, covers) = if target.repository.is_workspace() {
            (
                format!("the workspace {name}"),
                "This covers this workspace only.".to_owned(),
            )
        } else {
            let paths = target.repository.paths().iter();
            let paths: Vec<String> = paths.map(|path| in_quotes(&shown(path))).collect();
            (
                format!("the repository {name} ({})", paths.join(", ")),
                format!(
                    "This covers every workspace that contains it, not only {}.",
                    and_list(&target.workspaces)
                ),
            )
        };
        return format!("Revoke what a person granted {of}?\n{covers} {after}\nRevoke it?");
    }
    let own = targets.iter();
    let own = own
        .filter(|target| target.repository.is_workspace())
        .count();
    let these = |count: usize, one: &str, many: &str| match count {
        0 => None,
        1 => Some(format!("this {one}")),
        count => Some(format!("these {count} {many}")),
    };
    let repositories = these(
        targets.len().saturating_sub(own),
        "repository",
        "repositories",
    );
    let workspaces = these(own, "workspace", "workspaces");
    let covers = match (&repositories, &workspaces) {
        (Some(_), None) => "This covers every workspace that contains one of them.",
        (Some(_), Some(_)) => {
            "This covers every workspace that contains one of them. For a workspace, it covers that workspace only."
        }
        (None, _) => "This covers these workspaces only.",
    };
    let of: Vec<String> = repositories.into_iter().chain(workspaces).collect();
    let mut text = format!("Revoke what a person granted {}?\n", and_list(&of));
    for target in targets {
        let all = targets.iter().map(|target| &target.repository);
        let name = named_apart(&target.repository, all);
        text.push_str(&if target.repository.is_workspace() {
            format!("  {name}\n")
        } else {
            format!("  {name}, for {}\n", and_list(&target.workspaces))
        });
    }
    format!("{text}{covers} {after}\nRevoke them?")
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
    /// How the text names the repository.
    #[serde(skip)]
    name: String,
}

impl RevokedRow {
    /// Returns the row of `target`, whose grants the run removed.
    fn of(target: Target) -> Self {
        let paths = target.repository.paths().iter();
        Self {
            repository: target.repository.repository().to_owned(),
            paths: paths.map(|path| shown(path)).collect(),
            permissions: target.held.permissions,
            secrets: target.held.secrets,
            name: called(&target.repository, &|name| in_quotes(name)),
            workspaces: target.workspaces,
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
            let name = &row.name;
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
