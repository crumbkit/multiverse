//! The top level of the `mxv` command line: its flags, its commands and its
//! tool record.

use clap::{Parser, Subcommand};
use crumbkit::commands::CommandsList;
use crumbkit::completion::{CompletionCheck, CompletionInstall, CompletionPrint};
use crumbkit::schemas::{SchemasList, SchemasShow};
use crumbkit::{NoInput, Tool, ViewFlags};

use crate::archive::{ArchiveArgs, RestoreArgs};
use crate::definition::DefinitionArgs;
use crate::grants::{GrantArgs, RevokeArgs};
use crate::needs::NeedsArgs;
use crate::proxy::ProxyCommand;
use crate::reclaim::{PinArgs, ReclaimArgs};
use crate::repair::RepairArgs;

mod args;
mod help;
mod repos;
mod usage;

pub(crate) use self::args::{
    AddArgs, CdArgs, CleanArgs, ExecArgs, ListArgs, LogsArgs, NewArgs, PortsResetArgs,
    PreflightArgs, ProcessesArgs, RemoveArgs, RunArgs, ShowArgs, StartArgs, StatusArgs, SweepArgs,
};
use self::help::HELP;
pub(crate) use self::repos::{RepoArg, StartArg};
pub(crate) use self::usage::{FiguresCommand, RunsCommand, SelfCommand};

/// Create, archive and restore task workspaces that span several git
/// repositories.
#[derive(Debug, Parser)]
#[command(name = "mxv", version)]
pub struct Cli {
    /// The command to run.
    #[command(subcommand)]
    pub(crate) verb: Verb,

    /// The flags that choose how the result prints.
    #[command(flatten)]
    pub(crate) view: ViewFlags,

    /// The flag that tells mxv that nobody can answer a question.
    #[command(flatten)]
    pub(crate) no_input: NoInput,
}

/// The `mxv` command's tool record. Only the workspace verbs sit directly under the root.
pub const TOOL: Tool = Tool::new().help(HELP);

/// The commands of `mxv`.
#[derive(Debug, Subcommand)]
pub(crate) enum Verb {
    /// Create a workspace with its own clone of each repository, on a new branch or an existing one.
    ///
    /// Each --repo adds one clone, in the folder <ROOT>/<NAME>/<FOLDER>, where the folder is the repository's name or the one that an --as right after that --repo gives. Two folders with the same name, compared without case, are refused. A clone is on the new branch NAME, unless a --branch or --pr right after its --repo names an existing branch. Then the clone is on that branch and tracks it, so `git push` updates it. --pr asks the origin which branch is at the head of the pull request. It refuses a pull request from a fork, because a person's grant covers only the origin, unless its head is the tip of a branch of the origin. Then mxv starts on that branch, and a push updates it. With either flag, a dry run asks the origin for its branches and fetches nothing. The clone has a .git of its own, with no hooks, and its origin is the repository's origin, so nothing in it can change the repository or another workspace. It borrows the objects of a bare mirror of the origin in $XDG_DATA_HOME/mxv/mirrors, which mxv fetches first and never deletes. The clone's config sets maintenance.auto to false, so git starts no background maintenance in it that would make `mxv remove` see the workspace in use. The repository itself is only read, and its .git/info/exclude is copied into the clone.
    ///
    /// Unless it has --no-sweep, the command first archives each merged workspace, which keeps its commits and uncommitted work and deletes its directory, its build output and its docker volumes with the data in them. It asks no question first. A dry run names each of these workspaces and archives none.
    ///
    /// A --repo that names no directory may name an origin instead: a git URL, such as https://github.com/acme/dispatcher or git@github.com:acme/dispatcher.git, or the short form github.com/acme/dispatcher, which mxv fetches from the URL that its mirror records, or else from ssh://git@github.com/acme/dispatcher. mxv fetches the origin into its mirror, starts the clone from the origin's default branch, names the folder after the last part of the origin's path, and copies no ignored directories and no .git/info/exclude, because no repository on this machine holds them.
    ///
    /// The flag --from takes the place of --repo. It checks out one repository, and then each origin that the `[workspace]` table of its committed mxv.toml lists, such as `repos = ["github.com/acme/auth"]`, in the folder that a --repo of the origin gets. mxv reads the table from the origin's default branch, or for a path from the default branch that the repository last recorded, so an edit counts once it is pushed, and `listed_by` names the commit. The table lists at most 32 origins, each in the short form or as an https or ssh URL, and gives them no trust. mxv fetches each from the URL that its mirror records, or else from the URL in the table, which it does not record. mxv does not follow the table of a listed repository. A dry run fetches the first repository into its mirror and asks no listed origin for anything, so `unchecked` names each one. The sweep before it still contacts the origins of existing workspaces, unless --no-sweep is given.
    ///
    /// The workspace's directory is <ROOT>/<NAME>. The root is $MXV_ROOT when it is set, or else the `root` that the config file $XDG_CONFIG_HOME/mxv/config.toml sets, such as `root = "~/work"`, or else $XDG_DATA_HOME/mxv/workspaces, which is ~/.local/share/mxv/workspaces when XDG_DATA_HOME is unset. The result names the root and where it came from. Each record keeps its workspace's own directory, so changing the root later moves no workspace.
    ///
    /// New holds the workspace's lock from before it writes the record until it has copied the ignored directories, so `mxv remove` of the same name fails with mxv::workspace::busy meanwhile. A name that a workspace already holds fails with mxv::workspace::exists at once, without waiting for the lock, or with mxv::workspace::creating when an earlier mxv new left that workspace unfinished. A dry run takes no lock.
    New(NewArgs),
    /// Add a clone of a repository to a workspace, on the workspace's branch or an existing one.
    ///
    /// The clone lives in <ROOT>/<NAME>/<FOLDER>, where the folder is the repository's name or the one that --as gives, and is made as `mxv new` makes each clone, so --repo may also name an origin, such as github.com/acme/dispatcher or a git URL. The workspace's record names it afterwards, and so does its AGENTS.md, in which mxv replaces only the text that it wrote and keeps yours. When mxv does not find its own text there exactly once, it leaves the file as it is and warns. A workspace with two or more checkouts merges each checkout's mxv.toml with the workspace manifest and puts the checkout's folder in front of each name that the checkout's mxv.toml declares, so adding a second repository renames the first repository's units and ports, such as `server` to `app-server`. The command therefore refuses while the workspace's units run, and moves the host ports that the workspace holds to the new names.
    Add(AddArgs),
    /// List the workspaces.
    ///
    /// The text names the folder that holds the workspaces once, above the table. PATH then shows only a workspace that is somewhere else, or `unknown` for a record that mxv cannot read, and BRANCH shows only when a branch differs from its workspace's name. When the text leaves workspaces out, the sentence speaks only of the workspaces below it. With --json, --fields or --long, each row has its own path and branch.
    // `ls` is a hidden alias, so a person can type it, and help, `Next:`
    // lines and `commands list` name only `list`. mxv prints a note that
    // names `list` when `ls` runs.
    #[command(alias = "ls")]
    List(ListArgs),
    /// Show workspaces by name, in the order given.
    Show(ShowArgs),
    /// Print the directory of a workspace or of one of its checkouts.
    ///
    /// Enter a workspace with `mxv cd NAME && cd "$(mxv cd NAME)"`, and join the next command with `&&` too, because a failed `mxv cd` leaves the shell where it was.
    Cd(CdArgs),
    /// Check that each secret the manifest declares works, and list every sign-in that is needed.
    ///
    /// A manifest declares a secret as `[secrets.<name>]` with a `check` command and a `sign_in` command line. Preflight runs each check, which should be the real command that uses the credential, such as `aws sts get-caller-identity --profile work` or an `op item list --vault <vault>` of the vault that holds the item, because a status command such as `op whoami` can succeed while a read fails. Avoid an `op read` check, which prints the value, and an `op item get` check, which prints each field that is not of the concealed type, and every field in JSON output or from an `op` older than 2.30. Preflight discards each check's output, so no value of a credential is printed, stored or passed on, and it stops a check that runs longer than 20 seconds. The result names every secret whose check did not work in one message, which quotes each one's `sign_in` with its `[secrets.<name>]` table. A check is a command that the repository declares and a `sign_in` can print a secret, so mxv runs a check, and prints its `sign_in`, only after a person approved the check's command line and the `sign_in` together: when a person runs `mxv preflight` at a terminal, it lists each unapproved check with its `sign_in` and asks, and an approval covers every workspace of the same repositories that declares the same secret with the same check and `sign_in`. A change to either one, or a renamed table, asks again, and a yes withdraws any other check or `sign_in` approved earlier for the same secret. Without a terminal, with --no-input, or when a coding agent runs it, `mxv preflight` asks nothing, and no check is approved. `mxv new`, `mxv restore` and `mxv up` run only approved checks and print the same message as one warning, and it also names each check that was not run for want of approval.
    Preflight(PreflightArgs),
    /// Print what each checkout needs from other repositories, and what it provides to them.
    ///
    /// For each --repo, mxv finds the git checkout that holds the directory and reads the origin key of its `origin` remote, such as github.com/acme/harness, which is the remote URL's host and path without a scheme, user name, password or `.git`. A checkout whose origin is a path on this machine has no origin key and fails with mxv::needs::no_origin. mxv then reads the `[needs.<name>]` and `[provides.<name>]` tables of the checkout's mxv.toml and the starmap file of each of its processes. Each need comes with each provided variable whose bind names it, such as `bind = { provided = "multiverse/url", need = "dispatcher-http" }`, with the process, the file and whether local mode requires it. The provides list each port, route and unit of the manifest and each socket of a `[provides.*]` table, which is everything that another checkout's need can name with `from`. Each table that the parser refused is a warning with its code, file and line, and so is each mistake that `mxv up` warns about, such as a `[workspace]` table that `new --from` refuses. A checkout without an mxv.toml has a row whose needs and provides are `none`, which are empty lists in JSON. With -w, a need that nothing in the workspace meets has `none` as its met_by, and one that no variable binds has `none` as its variables, which are null and an empty list in JSON. A directory that mxv cannot read fails alone, and the others still print. The command reads no workspace record, starts nothing, writes nothing and reads no value of any variable, so no variable value, secret reference or password of an origin reaches its output. A contract, a socket path and the name of a unit, port or route are the facts it prints, so a token typed in their place, made only of the characters that such a name takes, is printed.
    Needs(NeedsArgs),
    /// Print the service definition of one checkout: what its repository needs, provides and runs.
    ///
    /// mxv finds the git checkout that holds --repo and names the service by the origin key of its `origin` remote, as `mxv needs` does. It reads the checkout's mxv.toml and the starmap file of each process, and prints the services and needs of other repositories, the sockets, each process and container with its variables and what feeds each one, the tasks, and a digest of the definition that stays the same across commits that change none of it. --unit prints only the named units and the needs they use. --mode picks the starmap mode whose unset rule decides whether each variable is required; it defaults to production, the mode a deployed service runs in. A repository inside a checkout of a workspace fails the command with mxv::repository::inside_checkout, unless it is a submodule or a git worktree whose git directory the repository of the checkout keeps, and a repository inside another one fails it with mxv::repository::outer_unknown when mxv cannot read the record of a workspace. A submodule whose changes mxv does not read, such as one that keeps its git directory in its own folder, makes `dirty` true. A refused `[needs.*]` or `[provides.*]` table fails the command, as does a starmap bind to a need that mxv.toml does not declare, and a `[deployed.*]` table, a table whose name is close to one of mxv's own, and each mistake that `mxv up` warns about, such as a route that no unit can serve, is a warning. The command starts nothing, writes nothing and prints no variable's value and no secret reference. It prints each command, image and log pattern as mxv.toml writes it, so a token or a path of this machine that is typed into one of them is printed.
    Definition(DefinitionArgs),
    /// Build a workspace's units through deadband, then start them from its mxv.toml, in dependency order, and wait until each is ready.
    ///
    /// Before anything builds, stops or starts, mxv compares the permissions of the selected host units and the units they depend on with what a person has granted to the repository. A unit needs a person's yes to run outside the sandbox, to receive a secret and to write to anything but a build folder that git ignores: `target`, `node_modules`, `dist`, `build` or `.cache`. Its other permissions are routine and need none. When a person runs it at a terminal, mxv names what no person granted and asks before it goes on, `d` prints every detail, and a yes adds what the question named to the grant of its repository, which every workspace that contains the repository shares, or to the grant of the workspace itself, which covers that workspace only. Without a terminal, with --no-input, or when a coding agent runs it, it fails with mxv::permissions::not_granted and builds, stops and starts nothing. No flag or variable approves a grant. mxv then reads the units' secrets, before the first build, and names each one that no person approved. When every named unit lacks one, it builds and starts nothing. A UNIT that names a service unit, such as mxv-postgres or mxv-provision, or a [service.<name>] key starts every backend of the manifest, but for another one that this machine cannot start, and then mxv-provision, and no process or container, so it asks nothing; a process or container of the same name wins.
    ///
    /// The builds wait for one place from deadband. With --now, mxv asks deadband nothing and starts the builds at once, one after another, with no thread limits. A `deadband run`, `mxv run` or `mxv exec` inside a build then starts at once too.
    ///
    /// The text prints the table of `mxv status`: NAME, STATE and ADDRESS. With --json, --fields or --long, each row has the columns below.
    Up(StartArgs),
    /// Stop a workspace's units with SIGTERM, then SIGKILL after 10 seconds.
    ///
    /// A named unit that a running unit outside the stopped set depends on keeps running, and so does what it depends on. Each kept unit fails the command with mxv::process::still_needed, which names the units that need it, and the other named units stop. Name the dependants too to stop them all.
    Down(ProcessesArgs),
    /// Build a workspace's units through deadband, then stop them and start them again.
    ///
    /// Before anything builds, stops or starts, mxv checks the selected host units' permissions against the repository's grant and asks a person at a terminal, as `mxv up` does. Without a terminal, with --no-input, or when a coding agent runs it, it fails with mxv::permissions::not_granted and builds, stops and starts nothing. A unit that a running unit depends on still restarts. The builds wait for one place from deadband, and --now starts them at once, as in `mxv up`.
    ///
    /// The text prints the table of `mxv status`: NAME, STATE and ADDRESS. With --json, --fields or --long, each row has the columns below.
    Restart(StartArgs),
    /// Report whether each unit of a workspace is running, exited or stopped.
    ///
    /// The text prints NAME, STATE and ADDRESS. STATE holds the exit code or the signal that ended a unit, such as `exited with 1`, and says `running, not ready` for a unit that runs and is not ready. ADDRESS is where a running unit answers: the proxy's URL while the running proxy forwards it to the unit, or else the unit's own port on 127.0.0.1. It is empty for a unit that does not run or waits for its restart, and for a process without `listen` in the manifest, because only `listen` says which port the process itself serves. A line above the table names the branch of each checkout and counts its uncommitted entries. The count leaves out the changes of a submodule that mxv does not read, such as one that keeps its git directory in its own folder, and the line then names the submodule and says why. With --json, --fields or --long, each row has the columns below, and --long also prints the paths of the manifest and the checkouts.
    Status(StatusArgs),
    /// Grant, at one yes, the permissions and the secrets that the units of many workspaces' repositories wait for, or list them with --list.
    ///
    /// mxv lists each repository that the named workspaces, or with --all every live workspace, wait on once, with its workspaces and the access that each unit and task needs a yes for, as the question of `mxv up` words it, and asks a person at a terminal one question. `d` prints every detail and asks again. A yes writes each repository's grants with exactly what the question named, so a repository created later, or a unit that asks for more or reads another reference later, asks again at `mxv up`, and a task at `mxv run`. The command reads no secret. A workspace whose manifest, starmap file or grant file cannot be read or run is left out with its reason, and so is a single task whose secrets mxv cannot work out. At a terminal, mxv saves a stable id into each workspace record that lacks one before it asks, so an answer other than yes writes no grant but may save those ids. Without a terminal, with --no-input, or when a coding agent runs it, it fails with mxv::permissions::not_granted, or with mxv::secret::not_granted when only secrets wait, names the repositories that wait and writes nothing. No flag or variable approves a grant. --list prints the same repositories and the number of the routine permissions, which need no yes, writes nothing and needs no terminal. With --verbose it prints every detail, and the routine permissions of each repository too.
    Grant(GrantArgs),
    /// Remove the permission grant and the secret grant of each repository of the named workspaces.
    ///
    /// A grant belongs to a repository, and every workspace that contains the repository shares it, so a revoke covers them all. To revoke one repository of several, name a workspace that contains only that one. Units that run keep running, and the next `mxv up` or `mxv restart` asks again, except for routine access, which needs no yes. mxv asks before it removes anything, and --yes revokes without asking. When no named workspace's repositories hold a grant, mxv asks nothing and removes nothing. When another grant holds a lock, mxv stops with mxv::grants::busy and names the repositories it revoked and those left.
    Revoke(RevokeArgs),
    /// Print the last lines of a unit's log, and follow it with --follow.
    Logs(LogsArgs),
    /// Run a one-off command in a workspace or in the context of a running unit, and exit with its exit code.
    ///
    /// With no UNIT, the command runs on the host in the workspace, and it needs no running unit and no mxv.toml. It runs at the top of the checkout that --repo names; or else in the current directory when that is inside a checkout; or else at the top of a workspace's only checkout; or else in the workspace's directory. It receives what a mise task of `mxv run` receives: the workspace's ports as MXV_PORT_<NAME>, with those of the checkout it runs in short and the others as MXV_PORT_<CHECKOUT>_<NAME>, the variables of every service that the manifest declares, and the variables that a host process receives from your environment. It also receives AI_AGENT when mxv detects a coding agent. A variable outside that list does not reach the command, so write `mxv exec -- env NAME=value COMMAND` to set one. mxv starts no services and no units. When a service that the manifest declares is stopped, mxv prints one line on standard error that names it and the `mxv up` command that starts it. A service that this machine cannot start, such as one whose program is not on PATH, gets a warning, and the command runs. A process whose starmap file or binds mxv refuses gets one line, and the command runs. The command has no sandbox and no time limit. It takes one place from deadband. With --now, mxv asks deadband nothing, and a `deadband run`, `mxv run` or `mxv exec` inside the command starts at once too. Inside `deadband run`, deadband gives the command no thread limits, so let `mxv exec` take the place itself. A Ctrl-C at a terminal reaches the command itself, and mxv waits for it to end. When none of mxv's standard input, output and error is a terminal and mxv has no controlling terminal, as under an agent or a CI job, the command runs in a process group of its own: SIGINT, SIGHUP, SIGQUIT and SIGTERM to mxv, sent to mxv alone or to its process group, stop it, and when it ends mxv sends SIGKILL to what is left of its group, with no SIGTERM first, so its background processes do not outlive it. mxv then says on standard error that it stopped them; a process that must keep running belongs in mxv.toml. A signal that mxv was started ignoring stays ignored, as SIGINT and SIGQUIT are when a shell without job control starts mxv with `&`, and SIGTERM stops the command. A second signal ends mxv at once, and a command that outlasts SIGTERM can then run on. mxv holds the workspace's lock only until the command starts, so `mxv up` and `mxv down` still work, and `mxv down` does not stop the command. `mxv remove` and `mxv archive` do not wait for the command, so end it before you run them.
    ///
    /// With a UNIT, a host process's command runs in the process's directory, with the variables that the process receives and under its sandbox, as `mxv up` starts the process. The command receives no secret of the unit, and mxv names those on standard error. A container's command runs inside the container through `docker exec`, with a terminal of its own when mxv's standard input and output are both terminals. The command is the words after `--`, which no shell reads. mxv exits with the command's exit code, or with 128 plus the number of the signal that ended it. A sandboxed command exits with 78 when its sandbox cannot be applied. A sandboxed command runs in a session of its own and cannot have the terminal, so mxv refuses it while its standard input, output or error is a terminal, and on Ctrl-C mxv stops the command's process group. When a sandboxed command ends, its background processes end with it, as those of a command without a terminal do. An unsandboxed host command, and a container's `docker exec`, without a terminal run in a process group of its own as a command with no UNIT does; a process that a container's command starts inside the container is not in that group and keeps running. When something sends SIGTERM to mxv alone, mxv stops the command and then ends as SIGTERM ends it. A host command is not one of the workspace's processes, so `mxv down` does not stop it.
    Exec(ExecArgs),
    /// Run a task of a workspace through deadband, or list its tasks.
    ///
    /// A task is declared under `[tasks.<name>]` in mxv.toml, or is a mise task of a checkout, which `mise tasks ls --json` lists and `mise run` runs. A repository with mise tasks needs no mxv.toml. mxv never trusts a mise config for the person, so a config that mise refuses leaves its tasks unknown and mise's message is shown. A declared task wins over a mise task of the same name, with a note. A name found in several checkouts is refused, and --repo chooses.
    ///
    /// Each task takes one place from deadband, and `gate = false` opts a declared task out. --now, before the task, starts any task at once: mxv asks deadband nothing, the task gets no thread limits, and a `deadband run`, `mxv run` or `mxv exec` inside it starts at once too. A task has no sandbox and no time limit, and receives its own checkout's ports as MXV_PORT_<NAME> and other checkouts' ports as MXV_PORT_<CHECKOUT>_<NAME>. A task of the workspace manifest receives that manifest's ports as MXV_PORT_<NAME> and every checkout's in the longer form. A declared task receives the variables of the services that it needs, and a mise task those of every service. mxv starts those services when they are stopped, waits until they are ready, and then asks deadband for the task's place. The backends of a workspace start together, so a task that needs one service starts them all, and a task that receives no service starts none. mxv says so in one line on standard error, and starts no process or container. A declared task that lists `secrets` receives them after a person approved them for that task. Without that approval, and without a person at the terminal to ask, it fails with mxv::secret::not_granted and runs nothing. A task needs only the programs of the services that it receives. mxv leaves out any other service that this machine cannot start, and warns when it starts the rest. It also leaves out each process whose starmap file or binds it refuses, with one line that names it. The services keep running after the task, with their data, until `mxv down`. When a service does not start, or a Ctrl-C arrives first, the task does not run. With --no-services before the task, mxv starts and restarts no service and waits for none. The task still receives their variables, and when one is stopped, mxv prints one line on standard error that names it and the `mxv up` command that starts it. mxv adds MISE_JOBS=1 beside deadband's job variables, so a mise task runs one step at a time under its place. mxv exits with the task's exit code, or with 128 plus the number of the signal that ended it. A Ctrl-C at a terminal reaches the task itself, and mxv waits for it to end. When something sends SIGTERM to mxv alone, mxv sends the task SIGTERM, sends it SIGKILL when it still runs 5 seconds later, ends its deadband place once the task has ended, and then ends as SIGTERM ends it, which a shell reports as 143. A process that a task with a terminal, as a standard stream or as mxv's controlling terminal, started can outlive it, because mxv signals that task alone. When none of mxv's standard input, output and error is a terminal and mxv has no controlling terminal, as under an agent or a CI job, the task runs in a process group of its own: SIGINT, SIGHUP and SIGQUIT to mxv, sent to mxv alone or to its process group, stop it as SIGTERM does, and when the task ends mxv sends SIGKILL to what is left of its group, with no SIGTERM first, and says on standard error that it stopped them. A process that must keep running belongs in mxv.toml. A signal that mxv was started ignoring stays ignored, as SIGINT and SIGQUIT are when a shell without job control starts mxv with `&`, and SIGTERM stops the task. A second signal ends mxv at once, and a task that outlasts SIGTERM can then run on. A task runs on, no longer counted by deadband, when something sends SIGKILL to mxv.
    Run(RunArgs),
    /// Archive a workspace, so restore can rebuild it at the same commits.
    ///
    /// Archive is how to finish with a workspace. It stops the units and services, deletes the build output, and keeps the commits, the uncommitted work and the ignored files. With --yes it also deletes browser-test output, which is each ignored directory named test-results, playwright-report or blob-report, and keeps every other path that only a repository's own mxv.toml declares disposable. Without --yes, it deletes the paths that only mxv.toml declares, and keeps other test output, unless a glob of your config file or of a trusted workspace manifest declares it. It asks first, unless each such path is browser-test output.
    ///
    /// Archive asks only when it deletes a path, other than browser-test output, that only a repository's mxv.toml declares disposable, loses something with --force, deletes a docker volume, stops a unit, or has a warning. Otherwise it archives the workspace without a question, because `mxv restore` brings everything that it keeps back.
    ///
    /// Run it again to finish an archive that stopped partway. An archive that finished reports unchanged. When the workspace changes after mxv planned the archive, as while the question is open, mxv changes nothing and fails with mxv::archive::changed. With --delete-volumes, every question names the docker volumes that the archive deletes.
    ///
    /// When a finished archive of an earlier workspace has the name, that archive takes the name NAME-YYYY-MM-DD, from the day it was archived, or that name with -2 and on when it is taken. The result says the name, and `mxv restore` of it brings the earlier workspace back.
    Archive(ArchiveArgs),
    /// Rebuild an archived workspace at its archived commits.
    ///
    /// `mxv restore NAME` rebuilds the workspace from the archive and its mirrors, and fetches nothing. A clone's archived commits live in its mirror, so when a mirror is gone or has lost its pins, mxv refuses with mxv::restore::mirror_missing, lists per checkout what only the mirror held, such as uncommitted work, stashes, local branches and commits that origin did not hold, and changes nothing. `--from-origin` is the one option that contacts origin: it fetches origin into each clone's mirror, making the mirror again when it is gone or has lost its pins, and rebuilds each checkout at the archived commit when origin holds it, else at the tip of the archived branch on origin, else at the tip of origin's default branch. It restores the workspace's root files and the ignored files, lists each pin that it could not restore as lost, and then deletes the archive. A fetch that fails leaves the new mirror deleted and the archive whole.
    ///
    /// When a workspace already has the name and no archive of it needs restoring, mxv changes nothing and the result's state is unchanged. When an earlier restore stopped after it rebuilt the workspace and before it deleted the archive, so the archive has the workspace's stable id, and the workspace's directory and every checkout's directory are there, mxv asks and then deletes the archive with its pins, because the workspace holds every commit again, and the state is still unchanged. When an earlier restore stopped before it finished the workspace, the archive holds a mark of what the restore made, and mxv deletes that after the question, as `mxv repair NAME` does, and restores again; the question, the dry run and the result name the directory that mxv deletes, with everything in it, and mxv deletes a directory at the workspace's path only when the mark says the restore made it or the directory is empty, and refuses with mxv::restore::name_taken for any other directory. When the mark says the restore made the directory and the directory holds an entry that the mark does not account for, such as a file that you put there afterwards, mxv deletes nothing, keeps the mark and fails with mxv::restore::stopped_holds_other_files, which names each such entry; move or delete them and run the command again. When one of those directories is gone, the archive may hold the only copies of the workspace's files, so mxv keeps it and refuses with mxv::restore::name_taken; `mxv remove NAME` removes what is left of the workspace, and a restore then brings it back. When the workspace's containers ran, `mxv remove` needs --delete-volumes, which deletes the workspace's docker volumes, so the restore then brings back the files but not the volumes. When the records change after the question, so the archive is no longer the one that mxv offered to delete, mxv deletes nothing and fails with mxv::restore::changed. After the question, a restore takes the workspace's lock and plans again, and holds the lock until the archive is deleted. When another restore brought the workspace back meanwhile, the state is unchanged, and when the archive of the name is another one than the question was about, or a restore that stopped meanwhile left a directory that the question did not name, mxv deletes and builds nothing and fails with mxv::restore::changed. When a restore deletes the directory that a stopped restore left and then fails, the error says that mxv deleted it, and names it in the field directory_deleted.
    Restore(RestoreArgs),
    /// Repair the broken records of one name that `mxv list` names `mxv repair NAME` for, or with --orphans list what no record names.
    ///
    /// An archive that stopped before it finished, and whose pins are gone, moves aside to the hidden directory .NAME.<ID> beside the other archives, which `mxv list --archived` does not list, and its private tar of ignored files stays at $XDG_DATA_HOME/mxv/archives/<ID>/ignored.tar. They stay until `mxv repair --orphans --delete-aside` deletes them; the result names both paths. An older archive that stopped before it finished, beside a newer workspace of the same name, takes the name NAME-YYYY-MM-DD, from the day the archive started, or that name with -2 and on when it is taken, and mxv finishes it, so `mxv restore` of the dated name brings it back. When its pins are gone, it moves aside instead. When a repair, or the archive of the newer workspace, stopped while it moved the archive, `mxv list` names `mxv repair` of the older name on both records, a repair of either name finishes the move, and `mxv archive -w` of either name refuses with mxv::archive::rename_unfinished. An archive of the newer workspace does not refuse when the older archive had finished: it finishes the move. An archive beside the workspace that a restore of it rebuilt, because the restore stopped before it deleted the archive, is deleted with its pins. An archive whose restore stopped before it finished the workspace, which `mxv list` shows as a restore that stopped, keeps its mark of what the restore made: mxv deletes the workspace's directory when the mark says the restore made it, and the worktrees, branches and kept references that the mark lists, except a kept reference that another workspace or archive can count on, and the archive stays whole, and the result's state is undone and names the directory. When that directory holds an entry that the mark does not account for, such as a file that you put there afterwards, mxv deletes nothing, keeps the mark and fails with mxv::restore::stopped_holds_other_files, which names each such entry; move or delete them and run the command again. A symbolic link at the directory's path fails with the same code, and mxv deletes nothing through it. An archive that stopped before it deleted any checkout, beside the workspace it archives, is abandoned: mxv deletes its record, its pins and its private tar of ignored files, moves the workspace back to live and leaves every checkout as it is, and the result's state is abandoned; `mxv archive -w NAME` carries such an archive on instead. A refused `mxv archive` abandons its archive in the same way. mxv asks before each repair that changes something, and --yes repairs without asking. When the records change between the question and the repair, so that the repair would differ from the one confirmed, mxv repairs nothing and fails with mxv::repair::changed. A name with nothing broken, or with a problem that another command repairs, changes nothing, and the result names that command. Each repair can run again after it stops partway.
    ///
    /// With --orphans and no NAME, mxv lists, with its size, each item that no record names. The run files of a name that no workspace has, and phase's run record and logs of a workspace id that no workspace or archive record holds, are mxv's derived state, so mxv deletes them after you confirm. The service data of such an id, at $XDG_DATA_HOME/mxv/services/<ID>, which holds a removed workspace's PostgreSQL cluster, its MySQL data and its secret, is deleted after you confirm too, but only once phase keeps no run record of the id, which mxv sweeps first. Before it deletes a run record, phase's sweep stops the processes and removes the containers, networks and run volumes that it names; a process that phase cannot stop keeps the record and the logs, and its row names the process. The docker volumes that hold the data of such an id stay unless you pass --delete-volumes, which deletes them before the logs and also lists, by docker's workspace-id label, the volumes of this state directory whose id phase keeps nothing of. With --delete-volumes and a docker that does not answer, mxv refuses the whole sweep and deletes nothing, run files included. Each archive that a repair moved aside, and each directory of ignored files at $XDG_DATA_HOME/mxv/archives/<ID> whose archive no record names, such as the one of a moved-aside archive whose directory you deleted by hand, holds the only copies of its files, so mxv deletes them only with --delete-aside, and --yes only skips the question. A directory of the archives without its own record, such as a hidden one without the record of the archive that its name names, is listed as kept and never deleted. The listing and --dry-run take no lock and write nothing. When a workspace or archive record cannot be read, a moved-aside one included, mxv lists nothing, deletes nothing and fails with that record's error, because the record may name what looks orphaned; move the record aside and run the command again. The question names every path and every docker data volume that a yes deletes, with the lines that --dry-run prints, and ends with their counts. Before each deletion, mxv lists again, and it keeps the whole item when the listing no longer holds it, or holds a path or a docker volume of it that the question did not name. An item whose deletion fails has the state partly_deleted, its row names the paths that are gone and gives the error, mxv goes on with the next item, prints every row, and then exits with the code of the first error.
    Repair(RepairArgs),
    /// Throw a workspace away: remove its clones with their branches, its directory and its record.
    ///
    /// Remove fetches nothing. It counts a clone's unpushed commits against the clone's own remote branches and the heads and tags that its mirror last fetched from origin, and a refusal names how long ago the mirror fetched.
    ///
    /// When no workspace has the name, or with --archived no archive, there is nothing to remove, so mxv changes nothing and the result's state is unchanged.
    ///
    /// Remove holds the workspace's lock from before it stops the units until after it deletes the workspace's service data, so a removal that meets a command that holds the lock for more than 5 seconds fails with mxv::workspace::busy and deletes nothing. After the question, it reads the workspace again, and when the workspace changed, or a unit runs that --force did not allow it to stop, or docker holds a volume that the question did not name, it deletes nothing and fails with mxv::workspace::changed or mxv::workspace::running. A process outside phase whose working directory is in the workspace refuses the removal with mxv::remove::in_use, and --force overrides the refusal and names the process in its question; the shell that runs mxv remove does not count, and a background job of that shell does. With --delete-volumes, the question names the docker volumes that the removal deletes. Once every unit has stopped, remove deletes the workspace's service data at $XDG_DATA_HOME/mxv/services/<ID>, which holds the PostgreSQL cluster of its postgres services, the MySQL data of its mysql services and the secret that their passwords derive from; the question and the result name the directory, and `mxv archive` keeps it for `mxv restore`. A removal that fails after it deleted the workspace's record fails with mxv::remove::unfinished, which names what remains, and its recovery runs `mxv repair --orphans --dry-run`, with --delete-volumes when docker volumes remain; a person then runs it without --dry-run. That repair lists everything that no record names, including what other removed workspaces left, and deletes it after you confirm; with --dry-run it only lists. It keeps docker data volumes without --delete-volumes, and without --delete-aside each archive that a repair moved aside. When an archive of the name that stopped partway holds what remains, the failure names the commands that delete what remains, in order, and its recovery runs the first. When a finished archive holds it, which a restore that stopped before it deleted the archive leaves, the recovery is `mxv restore` with --dry-run, which checks the archive that you keep, and the next step is `mxv remove --archived`, which also deletes that archive. `mxv remove --archived` and `mxv restore` can also delete the workspace's directory, so beside any such archive the failure gives its path and says to move files out of it first.
    ///
    /// With --archived, mxv holds the lock, reads the archive again after the question, and deletes only the archive that the question was about. When the archive is another one, such as a new archive of the same name after a restore, or is no longer finished, or docker holds a volume of it that the question did not name, mxv deletes nothing and fails with mxv::archive::changed. With --archived and --delete-volumes, the question names the docker volumes that the deletion deletes. With --archived, mxv also deletes the archived workspace's service data, unless a live workspace has the archive's stable id, and the question and the result name its directory. With --archived, when a restore of the archive stopped before it finished the workspace, mxv also deletes the workspace's directory that the restore made, with everything in it, and each branch that the restore created for a worktree and that has not moved since. The question, the dry run and the result name them, and when mxv would delete one that the question did not name, it deletes nothing and fails with mxv::archive::changed. When a symbolic link is at that directory's path, mxv deletes nothing and fails with mxv::restore::stopped_holds_other_files.
    // `rm` is a hidden alias, so a person can type it, and help, `Next:`
    // lines and `commands list` name only `remove`.
    #[command(alias = "rm")]
    Remove(RemoveArgs),
    /// Free disk: finish stopped archives, clean idle workspaces, archive merged and idle ones.
    ///
    /// The disposable pass deletes the disposable directories, such as target/ and node_modules/, of idle workspaces. A workspace is idle when none of its units run, no other process, such as a cargo build, a shell or an editor, has its working directory inside the workspace, and no file or directory of its checkout outside the disposable directories, and no commit or staged change, changed within the idle age. The disposable directories are the ignored directories named target, node_modules, dist, build and .cache, and the paths that the `disposable` globs of the checkout's mxv.toml and of the config file match while git reports them as ignored. A directory that holds a .git entry at any depth is kept. The command deletes nothing else: no tracked file, no git data and no other ignored file. It takes each workspace's lock and checks again that the workspace is idle just before it deletes anything. A workspace that mxv cannot find, measure or clean fails alone, the others are still cleaned, and the command exits with 1. Nothing runs in the background, so a cron job or a hook runs `mxv clean --over-limit --yes` to keep the disk under the config file's `max_disposable`; --over-limit runs only the disposable pass. `mxv clean --all` runs three passes, in this order. The repair pass finishes each archive that stopped partway, as `mxv archive -w NAME` finishes it, and deletes the run files of a name that no workspace has and phase's run record and logs of a workspace id that no record holds, as `mxv repair --orphans` deletes them. It leaves the service data of removed workspaces, archives moved aside and the other broken records to a person. The note after the rows names the space that `mxv repair --orphans --dry-run` lists, and the broken records, whose next steps `mxv list` and `mxv list --archived` give. The disposable pass comes next. The archive pass archives each merged workspace as `mxv sweep` archives it, deleting its docker volumes and updating its board mounts, and then each workspace that has been idle for longer than the config file's `archive_idle`, which is 14d by default and which `archive_idle = "0"` turns off, as `mxv archive` archives it by default, keeping its docker volumes. The archive also deletes browser-test output, as `mxv archive --yes` does; the disposable pass does not. The archive pass never archives a pinned workspace, checks an idle workspace again just before it archives it, and leaves the disposable pass to the workspaces that it does not archive. A workspace whose archive refuses stays, gets the disposable pass, and its row names the refusal and `mxv archive --workspace NAME --dry-run`, which says what an archive of it does or what stops it. `mxv restore NAME` brings an archived workspace back, so --yes allows the archive pass. `mxv clean NAME...` runs the disposable and archive passes for the named workspaces. The run plans every pass and asks one question before it changes anything, and --dry-run lists every pass's rows and deletes and archives nothing. Its merged check still runs `git fetch` of origin, which updates each checkout's remote-tracking branches. --expire runs only the expiry pass, which deletes each finished archive older than the config file's `retain` (30d by default). Set `retain = "0"` to turn off expiry. This deletes archives the same way as `mxv remove --archived NAME --delete-volumes`. It keeps archives that hold commits, uncommitted work, stashes or branches found nowhere else. With names, it considers only those archives, and a name is no way round a check: an archive that stays has a row that says why. `--yes` with --expire allows this deletion, which `mxv restore` cannot undo; --all never deletes an archive, and its note counts those that `mxv clean --expire` would delete and names `mxv clean --expire --dry-run`, which lists them.
    Clean(CleanArgs),
    /// Archive the workspaces whose change has merged, delete their build output and docker volumes, and report the disk space that this freed.
    ///
    /// A workspace counts as merged when it is live, no checkout has uncommitted changes, a stash or a detached `HEAD`, at least one checkout holds a commit of its own, and each such checkout's branch is merged. A branch is merged when, after `git fetch` of origin, its commits are all in the branch that the checkout started from and origin's branch of the same name holds the checkout's `HEAD`, or when `gh pr list` shows a pull request of that branch, merged into the branch that the checkout started from, whose head is the checkout's `HEAD`, which is how a squash merge appears. A branch that nobody pushed to origin and that only moved along its base, such as after `git pull`, is not merged. When the fetch fails, or `gh` is missing, fails or is not signed in, mxv keeps the workspace, and its row says that mxv could not check the merge and why. The archive is the archive of `mxv archive --delete-volumes`: it keeps each checkout's commit for `mxv restore`, stops the workspace's units, deletes its directory, build output, browser-test output and docker volumes, and refuses what `mxv archive` refuses, such as a workspace that a shell or editor works in, which stays and has a row that says why. After each archive, mxv runs `board -C <board> mount update <path>` for each board mount that `mxv new --board-mount` recorded for the workspace, and a failed update prints a warning that names the command to run again. `mxv new` runs the same sweep before it makes a workspace, without a question, unless `--no-sweep` is given. Both name each workspace that they archived, the space that it freed, and the `mxv restore` command that brings it back. That sweep keeps the workspace whose name `mxv new` was given, and it starts no new decision 45 seconds after it began, so each workspace that it has not reached by then stays for a later `mxv sweep`. A decision that has started runs to the end of its own fetch and `gh` deadlines.
    Sweep(SweepArgs),
    /// Stop idle workspaces to free memory, or delete their build output and archive them to free disk, until the need is met.
    ///
    /// With --need memory=SIZE, a running workspace is idle when it is not pinned, no process outside phase has its working directory inside the workspace's directory, and neither a file, commit or staged change of its checkouts nor an mxv command that named it changed within the idle age. `mxv exec` and `mxv logs --follow` name the workspace again every few minutes while they run. mxv stops the idle workspaces that were active least recently, one by one, until the resident memory of their processes, measured before the stop, covers the need, or until none is left. On Linux the memory of their containers counts too; on macOS mxv reports it separately and leaves it out, because Docker Desktop's virtual machine keeps the memory that stopped containers free for a while. Each stop is the stop of `mxv down`, which mxv makes while it holds the workspace's lock, after it checks again that the workspace is still idle. mxv marks each stopped workspace, `mxv status` reports the mark, and `mxv up` without names starts the same units again. mxv measures idle time on the wall clock, so time that the machine spends asleep counts as idle, and after the clock moves back a workspace whose recorded times lie ahead of it counts as in use until the clock passes them. With --need disk=SIZE, mxv runs the passes of `mxv clean --all` and stops after the pass that meets the need. It finishes the archives that stopped partway and deletes the derived state that no record names, then deletes the disposable directories of idle workspaces as `mxv clean --over-limit` does, oldest first, and keeps each path that only a repository's own mxv.toml declares disposable, and then archives the workspaces idle for longer than `archive_idle`, those unchanged longest first, keeping their docker volumes. Its archives keep browser-test output, unless a glob of your config file or of a trusted workspace manifest declares it. It skips the merged check of `mxv clean`, which fetches origin and asks `gh`, so a load manager gets its answer without waiting on the network. Nothing runs in the background, so a load manager runs the command when the machine runs short.
    Reclaim(ReclaimArgs),
    /// Keep mxv reclaim from stopping a workspace.
    Pin(PinArgs),
    /// Let mxv reclaim stop a workspace again while it is idle.
    Unpin(PinArgs),
    /// Manage the host ports that a workspace holds.
    Ports {
        /// What to do with the ports.
        #[command(subcommand)]
        command: PortsCommand,
    },
    /// Serve the routes that workspaces declare at stable names.
    Proxy {
        /// What to do with the proxy.
        #[command(subcommand)]
        command: ProxyCommand,
    },
    /// Explore mxv's commands.
    Commands {
        /// What to do with the commands.
        #[command(subcommand)]
        command: CommandsCommand,
    },
    /// Explore the JSON documents that mxv prints.
    Schemas {
        /// What to do with the documents.
        #[command(subcommand)]
        command: SchemasCommand,
    },
    /// Review mxv's own use.
    #[command(name = "self")]
    SelfCommand {
        /// What to review.
        #[command(subcommand)]
        command: SelfCommand,
    },
    /// Give agents mxv's skills.
    Skills {
        /// What to do with the skills.
        #[command(subcommand)]
        command: SkillsCommand,
    },
    /// Set up mxv's completion in a shell.
    Completion {
        /// What to do with the completion.
        #[command(subcommand)]
        command: CompletionCommand,
    },
}

/// The commands for mxv's own commands.
#[derive(Debug, Subcommand)]
pub(crate) enum CommandsCommand {
    /// List a branch of mxv's commands with their arguments, examples and columns.
    List(CommandsList),
}

/// The commands for a workspace's host ports.
#[derive(Debug, Subcommand)]
pub(crate) enum PortsCommand {
    /// Give a stopped workspace new host ports, each different from the port it held.
    Reset(PortsResetArgs),
}

/// The commands for the JSON documents that mxv prints.
#[derive(Debug, Subcommand)]
pub(crate) enum SchemasCommand {
    /// List the JSON documents that mxv prints, with a description of each.
    List(SchemasList),
    /// Print the JSON Schema of each document.
    Show(SchemasShow),
}

crumbkit_skills::skills_command!(
    /// The commands for mxv's agent skills.
    pub(crate) SkillsCommand,
    "mxv"
);

/// The commands for mxv's shell completion.
#[derive(Debug, Subcommand)]
pub(crate) enum CompletionCommand {
    /// Install mxv's completion where the shell loads it.
    Install(CompletionInstall),
    /// Check that mxv's installed completion file matches this mxv.
    Check(CompletionCheck),
    /// Print mxv's completion registration script for a shell.
    Print(CompletionPrint),
}
