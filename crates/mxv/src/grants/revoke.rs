//! The verb `revoke` and its result.
//!
//! `mxv revoke` removes the permission grant and the secret grant of a
//! workspace's current set of checkouts after a question that `--yes`
//! answers, so an agent can revoke but never grant.

use std::fmt;
use std::process::ExitCode;

use clap::Args;
use crumbkit::{Document, Prose, Run, Yes};
use multiverse::{Error, GrantRepository, Runs, Store, WorkspaceName};
use schemars::JsonSchema;
use serde::Serialize;

use super::{and_list, in_quotes};
use crate::environment::Environment;
use crate::failures::{MxvFailure, shown};
use crate::run_failures::RevokeFailure;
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
pub(super) fn revoke_with(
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
    let after = "Units that run keep running; the next `mxv up` or `mxv restart` asks again, except for routine access, which needs no yes.";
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
