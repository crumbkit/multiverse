//! Reads each `--repo` of `mxv new` with the `--as` that names its folder and
//! the `--branch` or `--pr` that names the branch it starts on, or the `--from`
//! whose repository lists the others.

use std::num::NonZeroU64;
use std::path::PathBuf;

use crumbkit::Call;
use multiverse::{BadBranchName, Start, in_quotes};

use crate::failures::add::DRY_RUN;
use crate::misplaced;

/// The branch of the origin that a `--repo` starts on, as the caller typed
/// it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum StartArg {
    /// The value of `--branch`.
    Branch(String),
    /// The value of `--pr`.
    PullRequest(NonZeroU64),
}

impl StartArg {
    /// Returns the start as the library takes it, or the branch's name and
    /// the rule that it breaks.
    pub(crate) fn read(&self) -> Result<Start, (&str, BadBranchName)> {
        match self {
            Self::Branch(branch) => match branch.parse() {
                Ok(name) => Ok(Start::Branch(name)),
                Err(rule) => Err((branch, rule)),
            },
            Self::PullRequest(number) => Ok(Start::PullRequest(*number)),
        }
    }

    /// Returns `call` with the flag that the caller typed.
    pub(crate) fn on(&self, call: Call) -> Call {
        match self {
            Self::Branch(branch) => call.value("branch", branch),
            Self::PullRequest(number) => call.value("pr", number.to_string()),
        }
    }

    /// Returns the flag as a usage error quotes it.
    fn shown(&self) -> String {
        match self {
            Self::Branch(branch) => format!("--branch {}", in_quotes(branch)),
            Self::PullRequest(number) => format!("--pr {number}"),
        }
    }
}

/// One `--repo` of `mxv new`, with the folder that the `--as` right after it
/// gives and the branch that the `--branch` or `--pr` right after it names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RepoArg {
    /// The repository, or any directory inside it, or an origin.
    pub(crate) path: PathBuf,
    /// The checkout's folder, when an `--as` gives one.
    pub(crate) folder: Option<String>,
    /// The branch to start on, when a `--branch` or `--pr` names one.
    pub(crate) start: Option<StartArg>,
    /// The repository that a word of the command line stands for, such as
    /// `github.com/acme/widget` for the word `widget`: its origin, or its path
    /// when it has none. `None` for a `--repo` and for a word that is an origin.
    pub(crate) origin: Option<String>,
}

impl RepoArg {
    /// Returns the `--repo` of `path` with no other flag after it.
    pub(crate) const fn of(path: PathBuf) -> Self {
        Self {
            path,
            folder: None,
            start: None,
            origin: None,
        }
    }

    /// Returns the repository that a word means, which `--repo` takes as
    /// `value`, and which `origin` names when the word itself does not.
    pub(crate) fn meant(value: String, origin: Option<String>) -> Self {
        Self {
            origin,
            ..Self::of(PathBuf::from(value))
        }
    }
}

/// The `--repo`, `--as`, `--branch` and `--pr` arguments of `mxv new`, the words
/// that stand for a `--repo` each, or the `--from` that stands in their place. Each
/// `--as` names the folder of the `--repo` right before it, and each
/// `--branch` or `--pr` the branch that it starts on. In
/// `--repo api,web --as w` that is `web`, because clap gives each value of a
/// comma list its own position. Clap's derive, which reads each argument on
/// its own, cannot pair them, and this type reads their positions instead.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Repos {
    /// The repositories, in the order given. It is empty with a `--from`.
    pub(crate) repos: Vec<RepoArg>,
    /// The repository of `--from`, whose committed table lists the others.
    pub(crate) from: Option<PathBuf>,
}

/// Returns each value of the argument `id`, as `read` takes it, with its
/// position on the command line.
fn placed<T: Clone + Send + Sync + 'static, U>(
    matches: &clap::ArgMatches,
    id: &str,
    read: impl Fn(T) -> U,
) -> Vec<(usize, U)> {
    match (matches.indices_of(id), matches.get_many::<T>(id)) {
        (Some(indices), Some(values)) => indices.zip(values.cloned().map(read)).collect(),
        _ => Vec::new(),
    }
}

impl clap::FromArgMatches for Repos {
    fn from_arg_matches(matches: &clap::ArgMatches) -> Result<Self, clap::Error> {
        let mut repos = Self::default();
        repos.update_from_arg_matches(matches)?;
        Ok(repos)
    }

    fn update_from_arg_matches(&mut self, matches: &clap::ArgMatches) -> Result<(), clap::Error> {
        let mut repos: Vec<(usize, RepoArg)> = placed(matches, "repo", RepoArg::of);
        let words = placed(matches, "words", |word: PathBuf| word);
        if !words.is_empty() {
            let set = |id| matches!(matches.try_get_one::<bool>(id), Ok(Some(true)));
            let sweeps = !set("no_sweep") && !set(DRY_RUN);
            repos = misplaced::words::repositories(words, sweeps)?;
        }
        let folders: Vec<(usize, String)> = placed(matches, "as", |folder| folder);
        let mut starts = placed(matches, "branch", StartArg::Branch);
        starts.extend(placed(matches, "pr", StartArg::PullRequest));
        starts.sort_by_key(|(index, _)| *index);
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
        for (index, start) in starts {
            let Some((_, repo)) = repos.iter_mut().rev().find(|(at, _)| *at < index) else {
                return Err(conflict(format!(
                    "{} comes before any --repo, and applies to the --repo right before it\n",
                    start.shown()
                )));
            };
            if let Some(first) = &repo.start {
                return Err(conflict(format!(
                    "{} and {} both follow --repo {}, which takes at most one of them\n",
                    first.shown(),
                    start.shown(),
                    in_quotes(&repo.path.display())
                )));
            }
            repo.start = Some(start);
        }
        self.repos = repos.into_iter().map(|(_, repo)| repo).collect();
        self.from = matches.get_one::<PathBuf>("from").cloned();
        Ok(())
    }
}

impl clap::Args for Repos {
    fn augment_args(command: clap::Command) -> clap::Command {
        command
            .arg(
                clap::Arg::new("words")
                    .value_name("REPO")
                    .value_parser(clap::value_parser!(PathBuf))
                    .num_args(0..)
                    .conflicts_with_all(["repo", "from"])
                    .help("In place of --repo")
                    .long_help("Each repository, in place of a --repo: a directory in a git repository, an origin, or the last part of the origin of one repository that mxv has fetched, such as app for github.com/acme/app. mxv refuses a word that names no repository or several. The words need --no-sweep or --dry-run, so that they archive no merged workspace"),
            )
            .arg(
                clap::Arg::new("repo")
                    .long("repo")
                    .value_name("PATH|ORIGIN")
                    .value_parser(clap::value_parser!(PathBuf))
                    .action(clap::ArgAction::Append)
                    .value_delimiter(',')
                    .required_unless_present_any(["from", "words"])
                    .help("A path or origin such as github.com/acme/app; repeatable")
                    .long_help("A git repository, a directory in it, or an origin, as a URL or in the short form, such as github.com/acme/app. The command needs it, a REPO or --from. Repeat it or use commas"),
            )
            .arg(
                clap::Arg::new("as")
                    .long("as")
                    .value_name("FOLDER")
                    .action(clap::ArgAction::Append)
                    .value_delimiter(',')
                    .help("The folder of the repository before it")
                    .long_help("The folder of the --repo or REPO before it, by default the repository's name. It applies to a lone REPO wherever that stands"),
            )
            .arg(
                clap::Arg::new("branch")
                    .long("branch")
                    .value_name("BRANCH")
                    .action(clap::ArgAction::Append)
                    .help("Start the repository before it on this branch")
                    .long_help("Start on this branch of the origin of the --repo or REPO before it, instead of on a new branch. It applies to a lone REPO wherever that stands"),
            )
            .arg(
                clap::Arg::new("pr")
                    .long("pr")
                    .value_name("NUMBER")
                    .value_parser(clap::value_parser!(NonZeroU64))
                    .action(clap::ArgAction::Append)
                    .help("Start the repository before it on this pull request")
                    .long_help("Start on the branch of the origin at the head of this pull request of the --repo or REPO before it. It applies to a lone REPO wherever that stands. A pull request from a fork is refused, unless its head is the tip of a branch of the origin. Then mxv starts on that branch, and a push updates it"),
            )
            .arg(
                clap::Arg::new("from")
                    .long("from")
                    .value_name("PATH|ORIGIN")
                    .value_parser(clap::value_parser!(PathBuf))
                    .conflicts_with_all(["repo", "as", "branch", "pr"])
                    .help("Check out a repository and those that its mxv.toml lists")
                    .long_help("Check out the repository, then each repository that the `[workspace]` table of its `mxv.toml` lists, in the order listed"),
            )
    }

    fn augment_args_for_update(command: clap::Command) -> clap::Command {
        Self::augment_args(command)
    }
}
