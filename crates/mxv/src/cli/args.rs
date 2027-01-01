//! The arguments of mxv's verbs, except those that a verb's own module
//! holds.

use std::path::PathBuf;

use clap::{ArgGroup, Args};
use crumbkit::{DryRun, Page, Yes};

use super::repos::{Repos, StartArg};
use crate::units::parse_age;

/// The arguments of `mxv ports reset`.
#[derive(Debug, Args)]
pub(crate) struct PortsResetArgs {
    /// The workspace, which defaults to the one that holds the current directory
    #[arg(short, long, value_name = "WORKSPACE")]
    pub(crate) workspace: Option<String>,

    /// The ports of the manifest to reallocate, which default to every port
    #[arg(value_name = "PORT")]
    pub(crate) ports: Vec<String>,
}

/// The arguments of `mxv new`.
#[derive(Debug, Args)]
pub(crate) struct NewArgs {
    /// The name of the workspace, its directory and each new branch
    pub(crate) name: String,

    /// The repositories to check out, each with the folder that an --as gives it and the branch that a --branch or --pr names.
    #[command(flatten)]
    pub(crate) repos: Repos,

    /// Clone no ignored directory, such as node_modules/
    #[arg(
        long,
        long_help = "Clone none of the repositories' ignored directories, such as node_modules/, into the new checkouts"
    )]
    pub(crate) no_clone: bool,

    /// Copy FILE in as the workspace manifest
    #[arg(
        long,
        value_name = "FILE",
        long_help = "Copy FILE into the new workspace as its workspace manifest, <ROOT>/<NAME>/mxv.toml, in place of a template. The copy keeps FILE's permission bits, and you can always read and write it"
    )]
    pub(crate) manifest: Option<PathBuf>,

    /// Update board mount BOARD:PATH when swept
    #[arg(long, value_name = "MOUNT", value_parser = board_mount, action = clap::ArgAction::Append, value_delimiter = ',')]
    pub(crate) board_mount: Vec<multiverse::BoardMount>,

    /// Without it, a real run archives merged workspaces and deletes docker volumes
    #[arg(
        long,
        long_help = "Archive no merged workspace first. Without the flag, the command archives each one and deletes its docker volumes, and a dry run only names them"
    )]
    pub(crate) no_sweep: bool,

    /// Print the workspace that the command would create, and create nothing.
    #[command(flatten)]
    pub(crate) dry_run: DryRun,
}

/// Reads one `--board-mount` as the board's directory, a colon and the mount's path in the board.
fn board_mount(text: &str) -> Result<multiverse::BoardMount, String> {
    let (board, path) = text
        .rsplit_once(':')
        .ok_or("expected BOARD:PATH, such as /home/you/board:/repos/app")?;
    if !std::path::Path::new(board).is_absolute() || !path.starts_with('/') {
        return Err("BOARD must be an absolute directory and PATH must start with /".to_owned());
    }
    Ok(multiverse::BoardMount::new(
        std::path::PathBuf::from(board),
        path.to_owned(),
    ))
}

/// The arguments of `mxv add`.
#[derive(Debug, Args)]
pub(crate) struct AddArgs {
    /// The workspace, which defaults to the one that holds the current directory
    #[arg(short, long, value_name = "WORKSPACE")]
    pub(crate) workspace: Option<String>,

    /// A path in a git repository or an origin such as github.com/acme/web
    #[arg(long, value_name = "PATH|ORIGIN", required_unless_present = "needed")]
    pub(crate) repo: Option<PathBuf>,

    /// The checkout's folder, which defaults to the repository's name
    #[arg(long = "as", value_name = "FOLDER")]
    pub(crate) folder: Option<String>,

    /// Start on this branch of the origin of --repo, instead of on a new branch
    #[arg(long, value_name = "BRANCH", conflicts_with = "pr")]
    pub(crate) branch: Option<String>,

    /// Start on the branch of the origin at the head of this pull request of --repo
    ///
    /// A pull request from a fork is refused, unless its head is the tip of a branch of the origin. Then mxv starts on that branch, and a push updates it.
    #[arg(long, value_name = "NUMBER")]
    pub(crate) pr: Option<std::num::NonZeroU64>,

    /// Clone none of the repository's ignored directories, such as node_modules/, into the new checkout
    #[arg(long)]
    pub(crate) no_clone: bool,

    /// Copy FILE into the workspace as its workspace manifest once it has the new checkout, with paths relative to the workspace's directory; a workspace of one checkout with a workspace manifest needs it
    ///
    /// The copy keeps FILE's permission bits, and you can always read and write it.
    #[arg(long, value_name = "FILE")]
    pub(crate) manifest: Option<PathBuf>,

    /// Add each repository that a required need of the workspace's checkouts names and the workspace lacks, and follow the needs of each one added
    #[arg(long, conflicts_with_all = ["repo", "folder", "branch", "pr"])]
    pub(crate) needed: bool,

    /// Print the workspace that the command would make, and change nothing.
    #[command(flatten)]
    pub(crate) dry_run: DryRun,
}

impl AddArgs {
    /// Returns the branch to start on, which `--branch` or `--pr` names. clap
    /// never gives both.
    pub(crate) fn start(&self) -> Option<StartArg> {
        let branch = self.branch.clone().map(StartArg::Branch);
        branch.or_else(|| self.pr.map(StartArg::PullRequest))
    }
}

/// The arguments of `mxv cd`.
#[derive(Debug, Args)]
pub(crate) struct CdArgs {
    /// The name of the workspace
    pub(crate) name: String,

    /// The folder of one of the workspace's checkouts, whose directory to print in place of the workspace's
    #[arg(value_name = "CHECKOUT")]
    pub(crate) checkout: Option<String>,
}

/// The arguments of `mxv remove`.
#[derive(Debug, Args)]
pub(crate) struct RemoveArgs {
    /// The name of the workspace to remove
    pub(crate) name: String,

    /// Delete the archive of this name and its pins, instead of a workspace
    #[arg(long, conflicts_with_all = ["force", "delete_unmerged"])]
    pub(crate) archived: bool,

    /// Discard uncommitted changes, untracked files, ignored files such as .env and a clone's stashes, also inside its submodules, and stop running units; a checkout's unmerged branch and the workspace's volumes are still kept
    #[arg(long)]
    pub(crate) force: bool,

    /// Delete the workspace's docker volumes and the data in them
    #[arg(long)]
    pub(crate) delete_volumes: bool,

    /// Delete branches with unmerged commits, commits on a detached HEAD, and commits of a clone, a submodule or an untracked repository that no remote holds
    #[arg(long)]
    pub(crate) delete_unmerged: bool,

    /// Print what the command would remove, and remove nothing.
    #[command(flatten)]
    pub(crate) dry_run: DryRun,

    /// Remove the workspace without asking.
    #[command(flatten)]
    pub(crate) yes: Yes,
}

/// The arguments of `mxv list`.
#[derive(Debug, Args)]
pub(crate) struct ListArgs {
    /// How many workspaces to print.
    #[command(flatten)]
    pub(crate) page: Page<25, 100>,

    /// Measure each workspace's size on disk and its disposable size, which reads every file of every workspace on the page
    #[arg(long)]
    pub(crate) sizes: bool,

    /// List the archived workspaces instead
    ///
    /// EXPIRES is the date from which mxv clean --expire deletes the archive. For an archive that holds work found nowhere else, it says never and gives the reason, and mxv clean --expire keeps that archive.
    #[arg(long, conflicts_with = "sizes")]
    pub(crate) archived: bool,
}

/// The arguments of `mxv sweep`.
#[derive(Debug, Args)]
pub(crate) struct SweepArgs {
    /// Print the workspaces that the command would archive, and archive nothing.
    #[command(flatten)]
    pub(crate) dry_run: DryRun,

    /// Archive the merged workspaces without asking.
    #[command(flatten)]
    pub(crate) yes: Yes,
}

/// The arguments of `mxv clean`.
#[derive(Debug, Args)]
#[command(group(
    ArgGroup::new("selection")
        .required(true)
        // `--expire` takes names. Each other pair conflicts below.
        .multiple(true)
        .args(["names", "all", "over_limit", "expire"])
))]
pub(crate) struct CleanArgs {
    /// The workspaces, or with --expire the archives, separated by spaces
    #[arg(value_name = "NAME", num_args = 1..=100)]
    pub(crate) names: Vec<String>,

    /// Run every pass for every workspace
    #[arg(long, conflicts_with_all = ["names", "over_limit"])]
    pub(crate) all: bool,

    /// Clean idle workspaces, oldest first, down to the config file's max_disposable
    ///
    /// It stops once the disposable directories of every workspace take no more than that.
    #[arg(long, conflicts_with = "names")]
    pub(crate) over_limit: bool,

    /// Delete archives, all or named, older than retain in the config file (30d by default), after one question; --all deletes none
    #[arg(long, conflicts_with_all = ["all", "over_limit", "idle", "disposable"])]
    pub(crate) expire: bool,

    /// How long an idle checkout has been unmodified
    ///
    /// It is an age such as 7d, 36h or 0s, and defaults to the config file's clean_idle, or else 7d.
    #[arg(long, value_name = "AGE", value_parser = parse_age)]
    pub(crate) idle: Option<std::time::Duration>,

    /// With --yes, also delete the paths that only mxv.toml declares disposable
    ///
    /// --yes alone keeps each path that only a repository's own mxv.toml declares disposable, because no person confirmed it.
    #[arg(long)]
    pub(crate) disposable: bool,

    /// Print what the command would delete, and delete nothing.
    #[command(flatten)]
    pub(crate) dry_run: DryRun,

    /// Delete without asking.
    #[command(flatten)]
    pub(crate) yes: Yes,
}

/// The arguments of `mxv show`.
#[derive(Debug, Args)]
pub(crate) struct ShowArgs {
    /// The names of the workspaces to show, separated by spaces
    #[arg(required = true, value_name = "NAME", num_args = 1..=100)]
    pub(crate) names: Vec<String>,

    /// Measure each workspace's size on disk and its disposable size, which reads every file of each workspace and populates disposable_paths, kept_paths and disk-usage warnings
    #[arg(long)]
    pub(crate) sizes: bool,
}

/// The arguments of `mxv up` and `mxv restart`.
#[derive(Debug, Args)]
pub(crate) struct StartArgs {
    /// Start at once, without waiting for deadband
    #[arg(long)]
    pub(crate) now: bool,

    /// The workspace and the units.
    #[command(flatten)]
    pub(crate) on: ProcessesArgs,
}

/// The arguments of `mxv down`, which `mxv up` and `mxv restart` take too.
#[derive(Debug, Args)]
pub(crate) struct ProcessesArgs {
    /// The workspace, which defaults to the one that holds the current directory
    #[arg(short, long, value_name = "WORKSPACE")]
    pub(crate) workspace: Option<String>,

    /// The units, which default to every unit. `mxv up` also takes a service unit that `mxv status` lists, such as mxv-postgres, or a [service.<name>] key, and either starts every service of the manifest alone. `mxv down` takes a service unit and refuses a [service.<name>] key, and `mxv restart` refuses both
    #[arg(value_name = "UNIT")]
    pub(crate) processes: Vec<String>,
}

/// The arguments of `mxv preflight`.
#[derive(Debug, Args)]
pub(crate) struct PreflightArgs {
    /// The workspace, which defaults to the one that holds the current directory
    #[arg(short, long, value_name = "WORKSPACE")]
    pub(crate) workspace: Option<String>,
}

/// The arguments of `mxv status`.
#[derive(Debug, Args)]
pub(crate) struct StatusArgs {
    /// The workspace, which defaults to the one that holds the current directory
    #[arg(value_name = "NAME", conflicts_with = "workspace")]
    pub(crate) name: Option<String>,

    /// The workspace, as NAME gives it
    #[arg(short, long, value_name = "WORKSPACE")]
    pub(crate) workspace: Option<String>,
}

impl StatusArgs {
    /// Returns the workspace that the caller named, as a word or with
    /// `--workspace`. clap never gives both.
    pub(crate) fn named(&self) -> Option<&String> {
        self.name.as_ref().or(self.workspace.as_ref())
    }
}

/// The arguments of `mxv exec`.
#[derive(Debug, Args)]
pub(crate) struct ExecArgs {
    /// The workspace, which defaults to the one that holds the current directory
    #[arg(short, long, value_name = "WORKSPACE")]
    pub(crate) workspace: Option<String>,

    /// The folder of the checkout to run the command at the top of, when the command line names no UNIT
    #[arg(long, value_name = "CHECKOUT", conflicts_with = "process")]
    pub(crate) repo: Option<String>,

    /// Start at once, without waiting for deadband, when the command line names no UNIT
    // `--no-gate` is the flag's earlier name, which scripts may still give.
    #[arg(long, alias = "no-gate", conflicts_with = "process")]
    pub(crate) now: bool,

    /// The running unit in whose context the command runs, which defaults to running it on the host in the workspace
    #[arg(value_name = "UNIT")]
    pub(crate) process: Option<String>,

    /// The command's program and its arguments, after `--`
    #[arg(value_name = "COMMAND", last = true, required = true, num_args = 1..)]
    pub(crate) command: Vec<String>,
}

/// The arguments of `mxv run`.
#[derive(Debug, Args)]
pub(crate) struct RunArgs {
    /// The workspace, which defaults to the one that holds the current directory
    #[arg(short, long, value_name = "WORKSPACE")]
    pub(crate) workspace: Option<String>,

    /// The folder of the checkout whose task to run, which a name found in several checkouts needs
    #[arg(long, value_name = "CHECKOUT")]
    pub(crate) repo: Option<String>,

    /// Start no service, and name each stopped one that the task receives
    #[arg(long, requires = "words")]
    pub(crate) no_services: bool,

    /// Start the task at once, without waiting for deadband
    #[arg(long, requires = "words")]
    pub(crate) now: bool,

    /// The task, which defaults to listing the tasks, then the words to add to its command. Every word after the task belongs to the task, flags too.
    #[arg(
        value_name = "TASK",
        trailing_var_arg = true,
        allow_hyphen_values = true
    )]
    pub(crate) words: Vec<String>,
}

impl RunArgs {
    /// Returns the task's name, or `None` when the command line names none.
    pub(crate) fn task(&self) -> Option<&String> {
        self.words.first()
    }

    /// Returns the words to add to the task's command.
    pub(crate) fn task_words(&self) -> &[String] {
        self.words.get(1..).unwrap_or_default()
    }
}

/// The arguments of `mxv logs`.
#[derive(Debug, Args)]
pub(crate) struct LogsArgs {
    /// The workspace, which defaults to the one that holds the current directory
    #[arg(short, long, value_name = "WORKSPACE")]
    pub(crate) workspace: Option<String>,

    /// The unit whose log to print
    #[arg(value_name = "UNIT")]
    pub(crate) process: String,

    /// Keep printing each line that the unit writes, until interrupted
    #[arg(short, long)]
    pub(crate) follow: bool,

    /// How many of the log's last lines to print first, up to 1 MiB of them, or 512 KiB with --follow
    #[arg(long, value_name = "N", default_value_t = 50)]
    pub(crate) lines: usize,
}
