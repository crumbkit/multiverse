//! Reads each `--repo` of `mxv new` with the `--as` that names its folder.

use std::path::PathBuf;

use multiverse::in_quotes;

/// One `--repo` of `mxv new`, with the folder that the `--as` right after it gives.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RepoArg {
    /// The repository, or any directory inside it, or an origin.
    pub(crate) path: PathBuf,
    /// The checkout's folder, when an `--as` gives one.
    pub(crate) folder: Option<String>,
}

/// The `--repo` and `--as` arguments of `mxv new`. Each `--as` names the
/// folder of the `--repo` right before it. In `--repo api,web --as w`
/// that is `web`, because clap gives each value of a comma list its own
/// position. Clap's derive, which reads
/// each argument on its own, cannot pair them, and this type reads their positions instead.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Repos {
    /// The repositories, in the order given.
    pub(crate) repos: Vec<RepoArg>,
}

impl clap::FromArgMatches for Repos {
    fn from_arg_matches(matches: &clap::ArgMatches) -> Result<Self, clap::Error> {
        let mut repos = Self::default();
        repos.update_from_arg_matches(matches)?;
        Ok(repos)
    }

    fn update_from_arg_matches(&mut self, matches: &clap::ArgMatches) -> Result<(), clap::Error> {
        let paths: Vec<(usize, PathBuf)> = match (
            matches.indices_of("repo"),
            matches.get_many::<PathBuf>("repo"),
        ) {
            (Some(indices), Some(values)) => indices.zip(values.cloned()).collect(),
            _ => Vec::new(),
        };
        let folders: Vec<(usize, String)> =
            match (matches.indices_of("as"), matches.get_many::<String>("as")) {
                (Some(indices), Some(values)) => indices.zip(values.cloned()).collect(),
                _ => Vec::new(),
            };
        let mut repos: Vec<(usize, RepoArg)> = paths
            .into_iter()
            .map(|(index, path)| (index, RepoArg { path, folder: None }))
            .collect();
        let conflict = |text| clap::Error::raw(clap::error::ErrorKind::ArgumentConflict, text);
        for (index, folder) in folders {
            let Some((_, repo)) = repos.iter_mut().rev().find(|(at, _)| *at < index) else {
                return Err(conflict(format!(
                    "--as {} comes before any --repo, and names the folder of the --repo right before it\n",
                    in_quotes(&folder)
                )));
            };
            if let Some(first) = &repo.folder {
                return Err(conflict(format!(
                    "--as {} and --as {} both follow --repo {}, which takes at most one\n",
                    in_quotes(&folder),
                    in_quotes(first),
                    in_quotes(&repo.path.display())
                )));
            }
            repo.folder = Some(folder);
        }
        self.repos = repos.into_iter().map(|(_, repo)| repo).collect();
        Ok(())
    }
}

impl clap::Args for Repos {
    fn augment_args(command: clap::Command) -> clap::Command {
        command
            .arg(
                clap::Arg::new("repo")
                    .long("repo")
                    .value_name("PATH|ORIGIN")
                    .value_parser(clap::value_parser!(PathBuf))
                    .action(clap::ArgAction::Append)
                    .value_delimiter(',')
                    .required(true)
                    .help("A git repository, a directory in it, or an origin URL; repeat it or use commas"),
            )
            .arg(
                clap::Arg::new("as")
                    .long("as")
                    .value_name("FOLDER")
                    .action(clap::ArgAction::Append)
                    .value_delimiter(',')
                    .requires("repo")
                    .help("The folder of the --repo before it, which defaults to the repository's name"),
            )
    }

    fn augment_args_for_update(command: clap::Command) -> clap::Command {
        Self::augment_args(command)
    }
}
