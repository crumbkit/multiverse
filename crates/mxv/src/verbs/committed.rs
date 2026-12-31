//! What `mxv new --from` checks out: the repository, and then each one that
//! the `[workspace]` table of its committed `mxv.toml` lists.

use std::path::Path;

use multiverse::{
    ChosenBy, CommittedRepos, Git, Repo, RepoOrigin, RepoSource, Workspaces, each_in_quotes,
};

use super::repo_of;
use crate::cli::{NewArgs, RepoArg};
use crate::environment::Environment;
use crate::failures::MxvFailure;
use crate::failures::committed::{ListedFolder, NoTable};
use crate::failures::start::{GivenNew, GivenRepo};
use crate::run_failures::RunFailure;

/// The repositories of a `mxv new --from`.
pub(super) struct Listed {
    /// The `--from` repository, and then the listed ones in the order of the
    /// table.
    pub(super) repos: Vec<Repo>,
    /// The file that lists them, as `<origin>@<commit>:mxv.toml`.
    pub(super) file: String,
    /// The listed origins, in the order of the table.
    origins: Vec<RepoOrigin>,
    /// The same workspace with a `--repo` for each repository.
    given: GivenNew,
}

/// Reads the table of the repository `from`, which `args` gave as `--from`,
/// from the default branch of its origin. It fetches the mirror of that
/// origin on a dry run too, and contacts no listed one.
pub(super) fn listed(
    environment: &Environment,
    workspaces: &mut Workspaces<Git>,
    args: &NewArgs,
    from: &Path,
    dry_run: bool,
) -> Result<Listed, crumbkit::Error> {
    let repo = repo_of(environment, workspaces, Some(from), None)?;
    // The step gives a listed origin in the short form, because the person's
    // `--repo` of its URL would set the address that its mirror records.
    let given = |origins: &[RepoOrigin]| {
        let listed = origins.iter().map(|origin| origin.short_form().into());
        let from = GivenRepo::from(RepoArg::of(from.to_path_buf()));
        let repos = std::iter::once(from).chain(listed).collect();
        GivenNew::of(args, repos, dry_run)
    };
    match workspaces
        .committed_repos(&repo)
        .map_err(MxvFailure::from)?
    {
        CommittedRepos::Listed { file, origins } => Ok(Listed {
            repos: std::iter::once(repo)
                .chain(origins.iter().cloned().map(named_by_the_table))
                .collect(),
            file: file.to_string(),
            given: given(&origins),
            origins,
        }),
        CommittedRepos::Empty(file) => Err(NoTable::new(file, true, given(&[])).into()),
        CommittedRepos::Refused(error) => Err(RunFailure::manifest(*error).into()),
        CommittedRepos::NoTable(file) => Err(NoTable::new(file, false, given(&[])).into()),
    }
}

/// Returns the repository of `origin`, which a committed file names, so mxv
/// fetches it from the address that its mirror records and records none.
fn named_by_the_table(origin: RepoOrigin) -> Repo {
    Repo::of(RepoSource::Origin(origin), ChosenBy::Committed)
}

impl Listed {
    /// Returns the listed origins as the table gives them.
    pub(super) fn unchecked(&self) -> Vec<String> {
        self.origins.iter().map(ToString::to_string).collect()
    }

    /// Returns the line of standard error of a dry run, which names each
    /// listed origin whole, because a table that fits a terminal cuts a long
    /// cell.
    pub(super) fn unchecked_line(&self) -> String {
        format!(
            "info: a dry run asks no listed origin for anything, so mxv has not checked these: {}",
            each_in_quotes(&self.origins, ", ")
        )
    }

    /// Returns the failure `refused` of the repository at the place `index`
    /// of [`Listed::repos`], which cannot take its folder.
    pub(super) fn folder_refused(self, index: usize, refused: MxvFailure) -> ListedFolder {
        ListedFolder {
            refused,
            index,
            given: self.given,
        }
    }
}
