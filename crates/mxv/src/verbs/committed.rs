//! What `mxv new --from` checks out: the repository, and then each one that
//! the `[workspace]` table of its committed `mxv.toml` lists.

use std::path::{Path, PathBuf};

use multiverse::{CommittedRepos, Git, Repo, RepoOrigin, Workspaces, each_in_quotes};

use super::repo_of;
use crate::cli::{NewArgs, RepoArg};
use crate::failures::MxvFailure;
use crate::failures::committed::{ListedFolder, NoTable};
use crate::failures::start::GivenNew;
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
    workspaces: &Workspaces<Git>,
    args: &NewArgs,
    from: &Path,
    dry_run: bool,
) -> Result<Listed, crumbkit::Error> {
    let repo = repo_of(Some(from), None)?;
    let given = |origins: &[RepoOrigin]| {
        let listed = origins
            .iter()
            .map(|origin| PathBuf::from(origin.to_string()));
        let paths = std::iter::once(from.to_path_buf()).chain(listed);
        GivenNew::of(args, paths.map(RepoArg::of).collect(), dry_run)
    };
    match workspaces
        .committed_repos(&repo)
        .map_err(MxvFailure::from)?
    {
        CommittedRepos::Listed { file, origins } => Ok(Listed {
            repos: std::iter::once(repo)
                .chain(origins.iter().cloned().map(Repo::listed))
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
            "info: a dry run of `--from` asks only the first repository for anything, so mxv has not checked these: {}",
            each_in_quotes(&self.origins, ", ")
        )
    }

    /// Returns the failure `refused` of the repository that cannot take the
    /// folder `folder`. The last repository with the folder is the one that
    /// mxv refused, and the `--from` repository when no listed one has it.
    pub(super) fn folder_refused(self, folder: &str, refused: MxvFailure) -> ListedFolder {
        let place = self.origins.iter().rposition(|origin| {
            origin
                .folder()
                .is_some_and(|name| name.eq_ignore_ascii_case(folder))
        });
        ListedFolder {
            refused,
            index: place.map_or(0, |place| place.saturating_add(1)),
            given: self.given,
        }
    }
}
