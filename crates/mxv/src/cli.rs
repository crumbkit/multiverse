//! The `mxv` command's command-line grammar and tool record.

use std::path::PathBuf;

use clap::{ArgGroup, Args, Parser, Subcommand};
use crumbkit::commands::{COMMANDS_LIST, CommandsList};
use crumbkit::completion::{
    COMPLETION_CHECK, COMPLETION_INSTALL, COMPLETION_PRINT, CompletionCheck, CompletionInstall,
    CompletionPrint,
};
use crumbkit::help::{Effects, Example, Goal, Group, Help, Leaf};
use crumbkit::schemas::{SCHEMAS_LIST, SCHEMAS_SHOW, SchemasList, SchemasShow};
use crumbkit::{DryRun, NoInput, Page, Tool, ViewFlags, Yes};
use crumbkit_usage::{SELF_FIGURES_LIST, SELF_RUNS_EXPORT, SELF_RUNS_LIST};

use crate::archive::{ARCHIVE, ArchiveArgs, RESTORE, RestoreArgs};
use crate::clean::CLEAN;
use crate::definition::{DEFINITION, DefinitionArgs};
use crate::grants::{GRANT, GrantArgs, REVOKE, RevokeArgs};
use crate::needs::{NEEDS, NeedsArgs};
use crate::preflight::PREFLIGHT;
use crate::processes::{DOWN, LOGS, PORTS_RESET, RESTART, STATUS, UP};
use crate::proxy::{
    CHECK as PROXY_CHECK, FORWARD_INSTALL, FORWARD_REMOVE, INSTALL as PROXY_INSTALL, ProxyCommand,
    START as PROXY_START, STATUS as PROXY_STATUS, STOP as PROXY_STOP, TRUST as PROXY_TRUST,
};
use crate::reclaim::{PIN, PinArgs, RECLAIM, ReclaimArgs, UNPIN};
use crate::repair::{REPAIR, RepairArgs};
use crate::run::RUN;
use crate::sweep::SWEEP;
use crate::units::parse_age;
use crate::verbs::{ADD, CD, LIST, NEW, REMOVE, SHOW};
use multiverse::in_quotes;

mod usage;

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

/// The help record of the `mxv` command.
const HELP: Help = Help::new()
    .root_verbs(
        &[
            "new", "add", "list", "show", "cd", "preflight", "up", "down", "restart", "status", "logs",
            "exec", "run", "grant", "revoke", "archive", "restore", "repair", "remove", "clean", "sweep",
            "reclaim", "pin", "unpin", "needs", "definition",
        ],
        "Workspaces are mxv's everyday resource, and people type these verbs many times a day.",
    )
    .groups(&[Group::new(
        &[],
        &[
            Goal::new(
                "Work in a workspace",
                &["new", "add", "list", "show", "cd", "preflight", "needs", "definition"],
            ),
            Goal::new(
                "Run a workspace's app",
                &["up", "down", "restart", "status", "logs", "exec", "run", "ports", "grant", "revoke"],
            ),
            Goal::new("Serve a workspace at a stable name", &["proxy"]),
            Goal::new(
                "Put a workspace away",
                &["archive", "restore", "repair", "remove"],
            ),
            Goal::new("Free disk space", &["clean", "sweep"]),
            Goal::new("Free memory", &["reclaim", "pin", "unpin"]),
            Goal::new("Explore the commands", &["commands", "schemas"]),
            Goal::new("Review how mxv is used", &["self"]),
            Goal::new("Install mxv's skills", &["skills"]),
            Goal::new("Set up shell completion", &["completion"]),
        ],
    )
    .compact()])
    .file_formats(crate::formats::FILE_FORMATS)
    .leaves(&[
        Leaf::new(&["new"])
            .examples(&[
                Example::new(
                    &["triage", "--repo", "app", "--dry-run"],
                    "Print the workspace that a checkout of the repository app would get",
                ),
                Example::new(
                    &["triage", "--repo", "app", "--repo", "web", "--dry-run"],
                    "Print the workspace that checkouts of the repositories app and web would get",
                ),
            ])
            .effects(Effects::additive().open_world())
            .document(NEW),
        Leaf::new(&["add"])
            .examples(&[Example::new(
                &["-w", "triage", "--repo", "web", "--dry-run"],
                "Print the checkout that adding the repository web to the workspace triage would make",
            )])
            .effects(Effects::additive().open_world())
            .document(ADD),
        Leaf::new(&["list"])
            .examples(&[Example::new(&[], "List the first page of workspaces")])
            .effects(Effects::read_only())
            .document(LIST),
        Leaf::new(&["show"])
            .examples(&[Example::new(&["reading-list"], "Show the workspace reading-list")])
            .effects(Effects::read_only())
            .document(SHOW),
        Leaf::new(&["cd"])
            .examples(&[Example::new(&["reading-list"], "Print the directory of the workspace reading-list")])
            .effects(Effects::read_only())
            .document(CD),
        Leaf::new(&["needs"])
            .examples(&[Example::new(
                &["--repo", "harness", "--repo", "dispatcher"],
                "Print what the checkouts harness and dispatcher need from other repositories and what each provides",
            )])
            .effects(Effects::read_only())
            .document(NEEDS),
        Leaf::new(&["definition"])
            .examples(&[Example::new(&["--unit", "server"], "Print the service definition of the unit server of the current checkout")])
            .effects(Effects::read_only())
            .document(DEFINITION),
        Leaf::new(&["preflight"])
            .examples(&[Example::new(
                &["-w", "reading-list"],
                "Run the check of each secret that the manifest of the workspace reading-list declares, and list every sign-in that is needed",
            )])
            .effects(Effects::additive().idempotent().open_world())
            .document(PREFLIGHT),
        Leaf::new(&["up"])
            .examples(&[Example::new(
                &["-w", "reading-list", "web"],
                "Start the unit web of the workspace reading-list and the units it depends on",
            )])
            .effects(Effects::additive().idempotent().open_world().all_or_none())
            .document(UP),
        Leaf::new(&["down"])
            .examples(&[Example::new(
                &["-w", "reading-list"],
                "Stop every unit of the workspace reading-list",
            )])
            .effects(Effects::destructive().idempotent().per_item())
            .document(DOWN),
        Leaf::new(&["restart"])
            .examples(&[Example::new(
                &["-w", "reading-list", "web"],
                "Stop the unit web of the workspace reading-list and start it again",
            )])
            .effects(Effects::destructive().open_world().all_or_none())
            .document(RESTART),
        Leaf::new(&["status"])
            .examples(&[Example::new(
                &["-w", "reading-list"],
                "Report the state of each unit of the workspace reading-list",
            )])
            .effects(Effects::read_only())
            .document(STATUS),
        Leaf::new(&["logs"])
            .examples(&[Example::new(
                &["-w", "reading-list", "web", "--follow"],
                "Print the last lines of the log of web, then each new line",
            )])
            .effects(Effects::read_only())
            .stream(LOGS),
        Leaf::new(&["exec"])
            .examples(&[
            Example::new(
                &["-w", "reading-list", "web", "--", "env"],
                "Print the variables that a command receives in the context of web",
            ),
            Example::new(
                &["-w", "reading-list", "--", "env"],
                "Print the variables that a command receives in the workspace, with no unit running",
            )])
            .effects(Effects::destructive().open_world().all_or_none())
            .passes_on_exit("the command"),
        Leaf::new(&["run"])
            .examples(&[Example::new(
                &["-w", "reading-list"],
                "List the tasks of the workspace reading-list",
            )])
            .effects(Effects::destructive().open_world().all_or_none())
            .passes_on_exit("the task")
            .document(RUN),
        Leaf::new(&["grant"])
            .examples(&[Example::new(&["--list"], "List the repositories whose units wait for a person's grant")])
            .effects(Effects::additive().idempotent().per_item())
            .document(GRANT),
        Leaf::new(&["revoke"])
            .examples(&[Example::new(&["reading-list", "--yes"], "Remove what a person granted the repository of reading-list")])
            .effects(Effects::destructive().idempotent().per_item())
            .document(REVOKE),
        Leaf::new(&["ports", "reset"])
            .examples(&[Example::new(
                &["-w", "reading-list", "api"],
                "Give the workspace reading-list a new host port for api",
            )])
            .effects(Effects::destructive().all_or_none())
            .document(PORTS_RESET),
        Leaf::new(&["proxy", "status"])
            .examples(&[Example::new(&[], "List the routes and say whether the proxy runs")])
            .effects(Effects::read_only())
            .document(PROXY_STATUS),
        Leaf::new(&["proxy", "start"])
            .examples(&[Example::new(&[], "Start the proxy, or load the current routes into it")])
            .effects(Effects::additive().idempotent().open_world())
            .document(PROXY_START),
        Leaf::new(&["proxy", "stop"])
            .examples(&[Example::new(&[], "Stop the proxy")])
            .effects(Effects::destructive().idempotent())
            .document(PROXY_STOP),
        Leaf::new(&["proxy", "trust"])
            .examples(&[Example::new(
                &[],
                "Install the proxy's local certificate authority in the system trust store",
            )])
            .effects(Effects::additive().idempotent().open_world())
            .document(PROXY_TRUST),
        Leaf::new(&["proxy", "install"])
            .examples(&[Example::new(
                &[],
                "Start the proxy and trust its certificate authority, which a person at a terminal confirms",
            )])
            .effects(Effects::additive().idempotent().open_world())
            .document(PROXY_INSTALL),
        Leaf::new(&["proxy", "check"])
            .examples(&[Example::new(
                &[],
                "Say whether Caddy, its addresses, the authority and each extra host name are set up",
            )])
            .effects(Effects::read_only())
            .document(PROXY_CHECK),
        Leaf::new(&["proxy", "forward", "install"])
            .examples(&[Example::new(
                &[],
                "Serve each route's name at ports 80 and 443 on a Mac, so its URL has no port",
            )])
            .effects(Effects::additive().idempotent().open_world())
            .document(FORWARD_INSTALL),
        Leaf::new(&["proxy", "forward", "remove"])
            .examples(&[Example::new(&[], "Remove the forwarder, so each URL carries the HTTPS port again")])
            .effects(Effects::destructive().idempotent().open_world())
            .document(FORWARD_REMOVE),
        Leaf::new(&["archive"])
            .examples(&[Example::new(
                &["-w", "reading-list", "--dry-run"],
                "Print what archiving the workspace reading-list would do",
            )])
            .effects(Effects::destructive().idempotent())
            .document(ARCHIVE),
        Leaf::new(&["restore"])
            .examples(&[Example::new(
                &["sample", "--from-origin", "--dry-run"],
                "Print what restoring the archived workspace sample would do, with its mirrors fetched from origin",
            )])
            .effects(Effects::additive().idempotent().open_world())
            .document(RESTORE),
        Leaf::new(&["repair"])
            .examples(&[
                Example::new(
                    &["sample", "--dry-run"],
                    "Print what repairing the records of sample would do",
                ),
                Example::new(
                    &["--orphans", "--delete-aside", "--dry-run"],
                    "Print what deleting the archive leftovers that no record names would delete",
                ),
            ])
            .effects(Effects::destructive().idempotent())
            .document(REPAIR),
        Leaf::new(&["remove"])
            .examples(&[Example::new(
                &["reading-list", "--dry-run"],
                "Print what removing the workspace reading-list would delete",
            )])
            .effects(Effects::destructive().idempotent())
            .document(REMOVE),
        Leaf::new(&["clean"])
            .examples(&[Example::new(
                &["--all", "--dry-run"],
                "Print what cleaning every idle workspace would delete",
            )])
            .effects(Effects::destructive().idempotent().per_item())
            .document(CLEAN),
        Leaf::new(&["sweep"])
            .examples(&[Example::new(
                &["--dry-run"],
                "Print which merged workspaces sweeping would archive and the space that this frees",
            )])
            .effects(Effects::destructive().idempotent())
            .document(SWEEP),
        Leaf::new(&["reclaim"])
            .examples(&[Example::new(
                &["--need", "memory=2GiB", "--dry-run"],
                "Print which idle workspaces stopping would free 2 GiB of memory",
            )])
            .effects(Effects::destructive().idempotent().per_item())
            .document(RECLAIM),
        Leaf::new(&["pin"])
            .examples(&[Example::new(
                &["-w", "reading-list"],
                "Keep mxv reclaim from stopping the workspace reading-list",
            )])
            .effects(Effects::additive().idempotent())
            .document(PIN),
        Leaf::new(&["unpin"])
            .examples(&[Example::new(
                &["-w", "reading-list"],
                "Let mxv reclaim stop the workspace reading-list while it is idle",
            )])
            .effects(Effects::additive().idempotent())
            .document(UNPIN),
        Leaf::new(&["commands", "list"])
            .examples(&[Example::new(&[], "List every command")])
            .effects(Effects::read_only())
            .document(COMMANDS_LIST),
        Leaf::new(&["schemas", "list"])
            .examples(&[Example::new(&[], "List every document that mxv prints")])
            .effects(Effects::read_only())
            .document(SCHEMAS_LIST),
        Leaf::new(&["schemas", "show"])
            .examples(&[Example::new(
                &["mxv/schemas-list/v1"],
                "Print the JSON Schema of the document that schemas list prints",
            )])
            .effects(Effects::read_only())
            .document(SCHEMAS_SHOW),
        crumbkit_usage::self_usage_leaf!(&["self", "usage"], "mxv", "MXV_USAGE_LOG")
            .examples(&[Example::new(&[], "Report the findings of the last 7 days")]),
        Leaf::new(&["self", "figures", "list"])
            .examples(&[Example::new(
                &[],
                "Print the figures of each command over the last 7 days",
            )])
            .effects(Effects::read_only())
            .document(SELF_FIGURES_LIST),
        Leaf::new(&["self", "runs", "list"])
            .examples(&[Example::new(
                &[],
                "Print each run of the last 7 days, grouped by session",
            )])
            .effects(Effects::read_only())
            .document(SELF_RUNS_LIST),
        Leaf::new(&["self", "runs", "export"])
            .examples(&[Example::new(
                &["--json"],
                "Print every line of the usage log as JSON",
            )])
            .effects(Effects::read_only())
            .stream(SELF_RUNS_EXPORT),
        SkillsCommand::install_leaf(&["skills", "install"]),
        SkillsCommand::check_leaf(&["skills", "check"]),
        SkillsCommand::print_leaf(&["skills", "print"]),
        Leaf::new(&["completion", "install"])
            .examples(&[
                Example::new(&["--shell", "fish"], "Install mxv's completion for fish"),
                Example::new(
                    &["--shell", "zsh", "--force"],
                    "Install it for zsh, replacing a file or a link that install did not write",
                ),
            ])
            .effects(Effects::additive().idempotent())
            .document(COMPLETION_INSTALL),
        Leaf::new(&["completion", "check"])
            .examples(&[Example::new(
                &["--shell", "zsh"],
                "Report zsh's completion file when it is missing or differs",
            )])
            .effects(Effects::read_only())
            .document(COMPLETION_CHECK),
        Leaf::new(&["completion", "print"])
            .examples(&[Example::new(
                &["--shell", "fish"],
                "Print the registration script for fish",
            )])
            .effects(Effects::read_only())
            .document(COMPLETION_PRINT),
    ]);

/// The commands of `mxv`.
#[derive(Debug, Subcommand)]
pub(crate) enum Verb {
    /// Create a workspace with its own clone of each repository, on a new branch from the freshly fetched origin.
    ///
    /// Each --repo adds one clone, in the folder <ROOT>/<NAME>/<FOLDER>, where the folder is the repository's name or the one that an --as right after that --repo gives. Two folders with the same name, compared without case, are refused. Every clone is on the branch NAME. The clone has a .git of its own, with no hooks, and its origin is the repository's origin, so nothing in it can change the repository or another workspace. It borrows the objects of a bare mirror of the origin in $XDG_DATA_HOME/mxv/mirrors, which mxv fetches first and never deletes. The clone's config sets maintenance.auto to false, so git starts no background maintenance in it that would make `mxv remove` see the workspace in use. The repository itself is only read, and its .git/info/exclude is copied into the clone.
    ///
    /// A --repo that names no directory may name an origin instead: a git URL, such as https://github.com/acme/dispatcher or git@github.com:acme/dispatcher.git, or the short form github.com/acme/dispatcher, which mxv fetches from the URL that its mirror last fetched from, or else from ssh://git@github.com/acme/dispatcher. mxv fetches the origin into its mirror, starts the clone from the origin's default branch, names the folder after the last part of the origin's path, and copies no ignored directories and no .git/info/exclude, because no repository on this machine holds them.
    ///
    /// The workspace's directory is <ROOT>/<NAME>. The root is $MXV_ROOT when it is set, or else the `root` that the config file $XDG_CONFIG_HOME/mxv/config.toml sets, such as `root = "~/work"`, or else $XDG_DATA_HOME/mxv/workspaces, which is ~/.local/share/mxv/workspaces when XDG_DATA_HOME is unset. The result names the root and where it came from. Each record keeps its workspace's own directory, so changing the root later moves no workspace.
    ///
    /// New holds the workspace's lock from before it writes the record until it has copied the ignored directories, so `mxv remove` of the same name fails with mxv::workspace::busy meanwhile. A name that a workspace already holds fails with mxv::workspace::exists at once, without waiting for the lock, or with mxv::workspace::creating when an earlier mxv new left that workspace unfinished. A dry run takes no lock.
    New(NewArgs),
    /// Add a clone of a repository to a workspace, on the workspace's branch.
    ///
    /// The clone lives in <ROOT>/<NAME>/<FOLDER>, where the folder is the repository's name or the one that --as gives, and is made as `mxv new` makes each clone, so --repo may also name an origin, such as github.com/acme/dispatcher or a git URL. The workspace's AGENTS.md and record name it afterwards. A workspace with two or more checkouts merges each checkout's mxv.toml with the workspace manifest and puts the checkout's folder in front of each name that the checkout's mxv.toml declares, so adding a second repository renames the first repository's units and ports, such as `server` to `app-server`. The command therefore refuses while the workspace's units run, and moves the host ports that the workspace holds to the new names.
    Add(AddArgs),
    /// List the workspaces.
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
    /// For each --repo, mxv finds the git checkout that holds the directory and reads the origin key of its `origin` remote, such as github.com/acme/harness, which is the remote URL's host and path without a scheme, user name, password or `.git`. A checkout whose origin is a path on this machine has no origin key and fails with mxv::needs::no_origin. mxv then reads the `[needs.<name>]` and `[provides.<name>]` tables of the checkout's mxv.toml and the starmap file of each of its processes. Each need comes with each provided variable whose bind names it, such as `bind = { provided = "multiverse/url", need = "dispatcher-http" }`, with the process, the file and whether local mode requires it. The provides list each port, route and unit of the manifest and each socket of a `[provides.*]` table, which is everything that another checkout's need can name with `from`. Each table that the parser refused is a warning with its code, file and line. A checkout without an mxv.toml has a row with empty lists. A directory that mxv cannot read fails alone, and the others still print. The command reads no workspace record, starts nothing, writes nothing and reads no value of any variable, so no variable value, secret reference or password of an origin reaches its output. A contract, a socket path and the name of a unit, port or route are the facts it prints, so a token typed in their place, made only of the characters that such a name takes, is printed.
    Needs(NeedsArgs),
    /// Print the service definition of one checkout: what its repository needs, provides and runs.
    ///
    /// mxv finds the git checkout that holds --repo and names the service by the origin key of its `origin` remote, as `mxv needs` does. It reads the checkout's mxv.toml and the starmap file of each process, and prints the services and needs of other repositories, the sockets, each process and container with its variables and what feeds each one, the tasks, and a digest of the definition that stays the same across commits that change none of it. --unit prints only the named units and the needs they use. --mode picks the starmap mode whose unset rule decides whether each variable is required; it defaults to production, the mode a deployed service runs in. A refused `[needs.*]` or `[provides.*]` table fails the command, as does a starmap bind to a need that mxv.toml does not declare, and a `[deployed.*]` table or a table whose name is close to one of mxv's own is a warning. The command starts nothing, writes nothing and prints no variable's value and no secret reference. It prints each command, image and log pattern as mxv.toml writes it, so a token or a path of this machine that is typed into one of them is printed.
    Definition(DefinitionArgs),
    /// Build a workspace's units through deadband, then start them from its mxv.toml, in dependency order, and wait until each is ready.
    ///
    /// Before anything builds, stops or starts, mxv compares the permissions of the selected host units and the units they depend on with what a person has granted to the repository. A unit asks for more when it is new, when its permissions hold an entry that the grant lacks, or when it would run outside the sandbox and its grant is sandboxed. When a person runs it at a terminal, mxv lists what each unit asks for and asks before it goes on, and a yes adds it to the grant that every workspace of the repository shares. Without a terminal, with --no-input, or when a coding agent runs it, it fails with mxv::permissions::not_granted and builds, stops and starts nothing. No flag or variable approves a grant. A UNIT that names a service unit, such as mxv-postgres or mxv-provision, or a [service.<name>] key starts every backend of the manifest and then mxv-provision, and no process or container, so it asks nothing; a process or container of the same name wins.
    Up(ProcessesArgs),
    /// Stop a workspace's units with SIGTERM, then SIGKILL after 10 seconds.
    ///
    /// A named unit that a running unit outside the stopped set depends on keeps running, and so does what it depends on. Each kept unit fails the command with mxv::process::still_needed, which names the units that need it, and the other named units stop. Name the dependants too to stop them all.
    Down(ProcessesArgs),
    /// Build a workspace's units through deadband, then stop them and start them again.
    ///
    /// Before anything builds, stops or starts, mxv checks the selected host units' permissions against the repository's grant and asks a person at a terminal, as `mxv up` does. Without a terminal, with --no-input, or when a coding agent runs it, it fails with mxv::permissions::not_granted and builds, stops and starts nothing. A unit that a running unit depends on still restarts.
    Restart(ProcessesArgs),
    /// Report whether each unit of a workspace is running, exited or stopped.
    Status(StatusArgs),
    /// Grant, at one yes, the permissions that the units of many workspaces' repositories wait for, or list them with --list.
    ///
    /// mxv lists each repository that the named workspaces, or with --all every live workspace, wait on once, with its workspaces and what each unit asks for, as the question of `mxv up` words it, and asks a person at a terminal one question. A yes writes each repository's grant with exactly what the question printed, so a repository created later, or a unit that asks for more later, asks again at `mxv up`. A workspace whose manifest cannot be read or run is left out with its reason. At a terminal, mxv saves a stable id into each workspace record that lacks one before it asks, so an answer other than yes writes no grant but may save those ids. Without a terminal, with --no-input, or when a coding agent runs it, it fails with mxv::permissions::not_granted, names the repositories that wait and writes nothing. No flag or variable approves a grant. --list prints the same repositories, writes nothing and needs no terminal.
    Grant(GrantArgs),
    /// Remove the permission grant and the secret grant of the named workspaces' current sets of checkouts.
    ///
    /// A grant belongs to a workspace's current set of checkouts, and every workspace with the same set shares it, so a revoke covers them all. A grant of another set, such as one checkout of the same repository without the others, stays. Units that run keep running, and the next `mxv up` or `mxv restart` asks again. mxv asks before it removes anything, and --yes revokes without asking. When no named workspace's checkouts hold a grant, mxv asks nothing and removes nothing. When another grant holds a lock, mxv stops with mxv::grants::busy and names the repositories it revoked and those left.
    Revoke(RevokeArgs),
    /// Print the last lines of a unit's log, and follow it with --follow.
    Logs(LogsArgs),
    /// Run a one-off command in a workspace or in the context of a running unit, and exit with its exit code.
    ///
    /// With no UNIT, the command runs on the host in the workspace, and it needs no running unit and no mxv.toml. It runs at the top of the checkout that --repo names; or else in the current directory when that is inside a checkout; or else at the top of a workspace's only checkout; or else in the workspace's directory. It receives what a mise task of `mxv run` receives: the workspace's ports as MXV_PORT_<NAME>, with those of the checkout it runs in short and the others as MXV_PORT_<CHECKOUT>_<NAME>, the variables of every service that the manifest declares, and the variables that a host process receives from your environment. It also receives AI_AGENT when mxv detects a coding agent. A variable outside that list does not reach the command, so write `mxv exec -- env NAME=value COMMAND` to set one. mxv starts no services and no units, so run `mxv up` first when the command talks to them. The command has no sandbox and no time limit. It takes one place from deadband, and --no-gate asks deadband nothing. Inside `deadband run`, deadband gives the command no thread limits, so let `mxv exec` take the place itself. A Ctrl-C at a terminal reaches the command itself, and mxv waits for it to end. When none of mxv's standard input, output and error is a terminal and mxv has no controlling terminal, as under an agent or a CI job, the command runs in a process group of its own: SIGINT, SIGHUP, SIGQUIT and SIGTERM to mxv, sent to mxv alone or to its process group, stop it, and when it ends mxv sends SIGKILL to what is left of its group, with no SIGTERM first, so its background processes do not outlive it. mxv then says on standard error that it stopped them; a process that must keep running belongs in mxv.toml. A signal that mxv was started ignoring stays ignored, as SIGINT and SIGQUIT are when a shell without job control starts mxv with `&`, and SIGTERM stops the command. A second signal ends mxv at once, and a command that outlasts SIGTERM can then run on. mxv holds the workspace's lock only until the command starts, so `mxv up` and `mxv down` still work, and `mxv down` does not stop the command. `mxv remove` and `mxv archive` do not wait for the command, so end it before you run them.
    ///
    /// With a UNIT, a host process's command runs in the process's directory, with the variables that the process receives and under its sandbox, as `mxv up` starts the process. A container's command runs inside the container through `docker exec`, with a terminal of its own when mxv's standard input and output are both terminals. The command is the words after `--`, which no shell reads. mxv exits with the command's exit code, or with 128 plus the number of the signal that ended it. A sandboxed command exits with 78 when its sandbox cannot be applied. A sandboxed command runs in a session of its own and cannot have the terminal, so mxv refuses it while its standard input, output or error is a terminal, and on Ctrl-C mxv stops the command's process group. When a sandboxed command ends, its background processes end with it, as those of a command without a terminal do. An unsandboxed host command, and a container's `docker exec`, without a terminal run in a process group of its own as a command with no UNIT does; a process that a container's command starts inside the container is not in that group and keeps running. When something sends SIGTERM to mxv alone, mxv stops the command and then ends as SIGTERM ends it. A host command is not one of the workspace's processes, so `mxv down` does not stop it.
    Exec(ExecArgs),
    /// Run a task of a workspace through deadband, or list its tasks.
    ///
    /// A task is declared under `[tasks.<name>]` in mxv.toml, or is a mise task of a checkout, which `mise tasks ls --json` lists and `mise run` runs. A repository with mise tasks needs no mxv.toml. mxv never trusts a mise config for the person, so a config that mise refuses leaves its tasks unknown and mise's message is shown. A declared task wins over a mise task of the same name, with a note. A name found in several checkouts is refused, and --repo chooses.
    ///
    /// Each task takes one place from deadband, and `gate = false` opts a declared task out. A task has no sandbox and no time limit, and receives its own checkout's ports as MXV_PORT_<NAME> and other checkouts' ports as MXV_PORT_<CHECKOUT>_<NAME>. A task of the workspace manifest receives that manifest's ports as MXV_PORT_<NAME> and every checkout's in the longer form. A declared task receives the variables of the services that it needs, and a mise task those of every service. mxv adds MISE_JOBS=1 beside deadband's job variables, so a mise task runs one step at a time under its place. mxv exits with the task's exit code, or with 128 plus the number of the signal that ended it. A Ctrl-C at a terminal reaches the task itself, and mxv waits for it to end. When something sends SIGTERM to mxv alone, mxv sends the task SIGTERM, sends it SIGKILL when it still runs 5 seconds later, ends its deadband place once the task has ended, and then ends as SIGTERM ends it, which a shell reports as 143. A process that a task with a terminal, as a standard stream or as mxv's controlling terminal, started can outlive it, because mxv signals that task alone. When none of mxv's standard input, output and error is a terminal and mxv has no controlling terminal, as under an agent or a CI job, the task runs in a process group of its own: SIGINT, SIGHUP and SIGQUIT to mxv, sent to mxv alone or to its process group, stop it as SIGTERM does, and when the task ends mxv sends SIGKILL to what is left of its group, with no SIGTERM first, and says on standard error that it stopped them. A process that must keep running belongs in mxv.toml. A signal that mxv was started ignoring stays ignored, as SIGINT and SIGQUIT are when a shell without job control starts mxv with `&`, and SIGTERM stops the task. A second signal ends mxv at once, and a task that outlasts SIGTERM can then run on. A task runs on, no longer counted by deadband, when something sends SIGKILL to mxv.
    Run(RunArgs),
    /// Archive a workspace, so restore can rebuild it at the same commits.
    ///
    /// When no workspace has the name and its archive has finished, the workspace is already archived, so mxv changes nothing and the result's state is unchanged.
    ///
    /// Archive holds the workspace's lock while it plans, and holds no lock while its question is open, so `mxv up` and the other commands of the workspace run meanwhile. After the question, it takes the lock, plans again, and goes on only with what the question named. When a unit runs that the question did not name, or docker holds a volume that it did not name, mxv stops and deletes nothing and fails with mxv::archive::changed. An archive that an earlier run retired and did not finish is finished by running `mxv archive -w NAME` again, and an archive that finished has nothing to do, so a second archive of a name reports unchanged. With --delete-volumes, every question names the docker volumes that the archive deletes, and the finish of a retired archive asks too.
    Archive(ArchiveArgs),
    /// Rebuild an archived workspace at its archived commits.
    ///
    /// `mxv restore NAME` rebuilds the workspace from the archive and its mirrors, and fetches nothing. A clone's archived commits live in its mirror, so when a mirror is gone or has lost its pins, mxv refuses with mxv::restore::mirror_missing, lists per checkout what only the mirror held, such as uncommitted work, stashes, local branches and commits that origin did not hold, and changes nothing. `--from-origin` is the one option that contacts origin: it fetches origin into each clone's mirror, making the mirror again when it is gone or has lost its pins, and rebuilds each checkout at the archived commit when origin holds it, else at the tip of the archived branch on origin, else at the tip of origin's default branch. It restores the workspace's root files and the ignored files, lists each pin that it could not restore as lost, and then deletes the archive. A fetch that fails leaves the new mirror deleted and the archive whole.
    ///
    /// When a workspace already has the name and no archive of it needs restoring, mxv changes nothing and the result's state is unchanged. When an earlier restore stopped after it rebuilt the workspace and before it deleted the archive, so the archive has the workspace's stable id, and the workspace's directory and every checkout's directory are there, mxv asks and then deletes the archive with its pins, because the workspace holds every commit again, and the state is still unchanged. When an earlier restore stopped before it finished the workspace, the archive holds a mark of what the restore made, and mxv deletes that after the question, as `mxv repair NAME` does, and restores again; the question, the dry run and the result name the directory that mxv deletes, with everything in it, and mxv deletes a directory at the workspace's path only when the mark says the restore made it or the directory is empty, and refuses with mxv::restore::name_taken for any other directory. When the mark says the restore made the directory and the directory holds an entry that the mark does not account for, such as a file that you put there afterwards, mxv deletes nothing, keeps the mark and fails with mxv::restore::stopped_holds_other_files, which names each such entry; move or delete them and run the command again. When one of those directories is gone, the archive may hold the only copies of the workspace's files, so mxv keeps it and refuses with mxv::restore::name_taken; `mxv remove NAME` removes what is left of the workspace, and a restore then brings it back. When the workspace's containers ran, `mxv remove` needs --delete-volumes, which deletes the workspace's docker volumes, so the restore then brings back the files but not the volumes. When the records change after the question, so the archive is no longer the one that mxv offered to delete, mxv deletes nothing and fails with mxv::restore::changed. After the question, a restore takes the workspace's lock and plans again, and holds the lock until the archive is deleted. When another restore brought the workspace back meanwhile, the state is unchanged, and when the archive of the name is another one than the question was about, or a restore that stopped meanwhile left a directory that the question did not name, mxv deletes and builds nothing and fails with mxv::restore::changed. When a restore deletes the directory that a stopped restore left and then fails, the error says that mxv deleted it, and names it in the field directory_deleted.
    Restore(RestoreArgs),
    /// Repair the broken records of one name that `mxv list` names `mxv repair NAME` for, or with --orphans list what no record names.
    ///
    /// An archive that stopped before it finished, and whose pins are gone, moves aside to the hidden directory .NAME.<ID> beside the other archives, which `mxv list --archived` does not list, and its private tar of ignored files stays at $XDG_DATA_HOME/mxv/archives/<ID>/ignored.tar. They stay until `mxv repair --orphans --delete-aside` deletes them; the result names both paths. An older archive that stopped before it finished, beside a newer workspace of the same name, takes the name NAME-YYYY-MM-DD, from the day the archive started, or that name with -2 and on when it is taken, and mxv finishes it, so `mxv restore` of the dated name brings it back. When its pins are gone, it moves aside instead. When an earlier repair stopped while it moved the archive, `mxv list` names `mxv repair` of the older name on both records, a repair of either name finishes the move, and `mxv archive -w` of either name refuses with mxv::archive::rename_unfinished. An archive beside the workspace that a restore of it rebuilt, because the restore stopped before it deleted the archive, is deleted with its pins. An archive whose restore stopped before it finished the workspace, which `mxv list` shows as a restore that stopped, keeps its mark of what the restore made: mxv deletes the workspace's directory when the mark says the restore made it, and the worktrees, branches and kept references that the mark lists, and the archive stays whole, and the result's state is undone and names the directory. When that directory holds an entry that the mark does not account for, such as a file that you put there afterwards, mxv deletes nothing, keeps the mark and fails with mxv::restore::stopped_holds_other_files, which names each such entry; move or delete them and run the command again. A symbolic link at the directory's path fails with the same code, and mxv deletes nothing through it. An archive that stopped before it deleted any checkout, beside the workspace it archives, is abandoned: mxv deletes its record, its pins and its private tar of ignored files, moves the workspace back to live and leaves every checkout as it is, and the result's state is abandoned; `mxv archive -w NAME` carries such an archive on instead. A refused `mxv archive` abandons its archive in the same way. mxv asks before each repair that changes something, and --yes repairs without asking. When the records change between the question and the repair, so that the repair would differ from the one confirmed, mxv repairs nothing and fails with mxv::repair::changed. A name with nothing broken, or with a problem that another command repairs, changes nothing, and the result names that command. Each repair can run again after it stops partway.
    ///
    /// With --orphans and no NAME, mxv lists, with its size, each item that no record names. The run files of a name that no workspace has, and phase's run record and logs of a workspace id that no workspace or archive record holds, are mxv's derived state, so mxv deletes them after you confirm. The service data of such an id, at $XDG_DATA_HOME/mxv/services/<ID>, which holds a removed workspace's PostgreSQL cluster, its MySQL data and its secret, is deleted after you confirm too, but only once phase keeps no run record of the id, which mxv sweeps first. Before it deletes a run record, phase's sweep stops the processes and removes the containers, networks and run volumes that it names; a process that phase cannot stop keeps the record and the logs, and its row names the process. The docker volumes that hold the data of such an id stay unless you pass --delete-volumes, which deletes them before the logs and also lists, by docker's workspace-id label, the volumes of this state directory whose id phase keeps nothing of. With --delete-volumes and a docker that does not answer, mxv refuses the whole sweep and deletes nothing, run files included. Each archive that a repair moved aside, and each directory of ignored files at $XDG_DATA_HOME/mxv/archives/<ID> whose archive no record names, such as the one of a moved-aside archive whose directory you deleted by hand, holds the only copies of its files, so mxv deletes them only with --delete-aside, and --yes only skips the question. A directory of the archives without its own record, such as a hidden one without the record of the archive that its name names, is listed as kept and never deleted. The listing and --dry-run take no lock and write nothing. When a workspace or archive record cannot be read, a moved-aside one included, mxv lists nothing, deletes nothing and fails with that record's error, because the record may name what looks orphaned; move the record aside and run the command again. The question names every path and every docker data volume that a yes deletes, with the lines that --dry-run prints, and ends with their counts. Before each deletion, mxv lists again, and it keeps the whole item when the listing no longer holds it, or holds a path or a docker volume of it that the question did not name. An item whose deletion fails has the state partly_deleted, its row names the paths that are gone and gives the error, mxv goes on with the next item, prints every row, and then exits with the code of the first error.
    Repair(RepairArgs),
    /// Remove a workspace's clones with their branches, its directory and its record.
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
    /// The disposable pass deletes the disposable directories, such as target/ and node_modules/, of idle workspaces. A workspace is idle when none of its units run, no other process, such as a cargo build, a shell or an editor, has its working directory inside the workspace, and no file or directory of its checkout outside the disposable directories, and no commit or staged change, changed within the idle age. The disposable directories are the ignored directories named target, node_modules, dist, build and .cache, and the paths that the `disposable` globs of the checkout's mxv.toml and of the config file match while git reports them as ignored. A directory that holds a .git entry at any depth is kept. The command deletes nothing else: no tracked file, no git data and no other ignored file. It takes each workspace's lock and checks again that the workspace is idle just before it deletes anything. A workspace that mxv cannot find, measure or clean fails alone, the others are still cleaned, and the command exits with 1. Nothing runs in the background, so a cron job or a hook runs `mxv clean --over-limit --yes` to keep the disk under the config file's `max_disposable`; --over-limit runs only the disposable pass. `mxv clean --all` runs three passes, in this order. The repair pass finishes each archive that stopped partway, as `mxv archive -w NAME` finishes it, and deletes the run files of a name that no workspace has and phase's run record and logs of a workspace id that no record holds, as `mxv repair --orphans` deletes them. It leaves the service data of removed workspaces, archives moved aside and the broken records that `mxv list` names `mxv repair NAME` for, and the summary names the space that `mxv repair --orphans` lists and the commands that free it. The disposable pass comes next. The archive pass archives each merged workspace as `mxv sweep` archives it, deleting its docker volumes and updating its board mounts, and then each workspace that has been idle for longer than the config file's `archive_idle`, which is 14d by default and which `archive_idle = "0"` turns off, as `mxv archive` archives it by default, keeping its docker volumes. The archive pass never archives a pinned workspace, checks an idle workspace again just before it archives it, and leaves the disposable pass to the workspaces that it does not archive. A workspace whose archive refuses stays, gets the disposable pass, and its row names the refusal and `mxv archive -w NAME`, which names what saves it. `mxv restore NAME` brings an archived workspace back, so --yes allows the archive pass. `mxv clean NAME...` runs the disposable and archive passes for the named workspaces. The run plans every pass and asks one question before it changes anything, and --dry-run lists every pass's rows and changes nothing.
    Clean(CleanArgs),
    /// Archive the workspaces whose change has merged, delete their build output and docker volumes, and report the disk space that this freed.
    ///
    /// A workspace counts as merged when it is live, no checkout has uncommitted changes, a stash or a detached `HEAD`, at least one checkout holds a commit of its own, and each such checkout's branch is merged. A branch is merged when, after `git fetch` of origin, its commits are all in the branch that the checkout started from and origin's branch of the same name holds the checkout's `HEAD`, or when `gh pr list` shows a pull request of that branch, merged into the branch that the checkout started from, whose head is the checkout's `HEAD`, which is how a squash merge appears. A branch that nobody pushed to origin and that only moved along its base, such as after `git pull`, is not merged. When the fetch fails, or `gh` is missing, fails or is not signed in, mxv keeps the workspace, and its row says that mxv could not check the merge and why. The archive is the archive of `mxv archive --delete-volumes`: it keeps each checkout's commit for `mxv restore`, stops the workspace's units, deletes its directory, build output and docker volumes, and refuses what `mxv archive` refuses, such as a workspace that a shell or editor works in, which stays and has a row that says why. After each archive, mxv runs `board -C <board> mount update <path>` for each board mount that `mxv new --board-mount` recorded for the workspace, and a failed update prints a warning that names the command to run again. `mxv new` runs the same sweep before it makes a workspace, without a question, unless `--no-sweep` is given. Both name each workspace that they archived, the space that it freed, and the `mxv restore` command that brings it back. That sweep keeps the workspace whose name `mxv new` was given, and it starts no new decision 45 seconds after it began, so each workspace that it has not reached by then stays for a later `mxv sweep`. A decision that has started runs to the end of its own fetch and `gh` deadlines.
    Sweep(SweepArgs),
    /// Stop idle workspaces to free memory, or delete their build output and archive them to free disk, until the need is met.
    ///
    /// With --need memory=SIZE, a running workspace is idle when it is not pinned, no process outside phase has its working directory inside the workspace's directory, and neither a file, commit or staged change of its checkouts nor an mxv command that named it changed within the idle age. `mxv exec` and `mxv logs --follow` name the workspace again every few minutes while they run. mxv stops the idle workspaces that were active least recently, one by one, until the resident memory of their processes, measured before the stop, covers the need, or until none is left. On Linux the memory of their containers counts too; on macOS mxv reports it separately and leaves it out, because Docker Desktop's virtual machine keeps the memory that stopped containers free for a while. Each stop is the stop of `mxv down`, which mxv makes while it holds the workspace's lock, after it checks again that the workspace is still idle. mxv marks each stopped workspace, `mxv status` reports the mark, and `mxv up` without names starts the same units again. mxv measures idle time on the wall clock, so time that the machine spends asleep counts as idle, and after the clock moves back a workspace whose recorded times lie ahead of it counts as in use until the clock passes them. With --need disk=SIZE, mxv runs the passes of `mxv clean --all` and stops after the pass that meets the need. It finishes the archives that stopped partway and deletes the derived state that no record names, then deletes the disposable directories of idle workspaces as `mxv clean --over-limit` does, oldest first, and keeps each path that only a repository's own mxv.toml declares disposable, and then archives the workspaces idle for longer than `archive_idle`, those unchanged longest first, keeping their docker volumes. It skips the merged check of `mxv clean`, which fetches origin and asks `gh`, so a load manager gets its answer without waiting on the network. Nothing runs in the background, so a load manager runs the command when the machine runs short.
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

/// The arguments of `mxv new`.
#[derive(Debug, Args)]
pub(crate) struct NewArgs {
    /// The workspace's name, which also names its directory and its branch
    pub(crate) name: String,

    /// The repositories to check out, each with the folder that an --as gives it.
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
        long_help = "Copy FILE into the new workspace as its workspace manifest, <ROOT>/<NAME>/mxv.toml, in place of a template"
    )]
    pub(crate) manifest: Option<PathBuf>,

    /// Update board mount BOARD:PATH when swept
    #[arg(long, value_name = "MOUNT", value_parser = board_mount, action = clap::ArgAction::Append, value_delimiter = ',')]
    pub(crate) board_mount: Vec<multiverse::BoardMount>,

    /// Skip the sweep of merged workspaces
    #[arg(long)]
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

    /// The git repository to check out, any directory inside it, or an origin URL
    #[arg(long, value_name = "PATH|ORIGIN", required_unless_present = "needed")]
    pub(crate) repo: Option<PathBuf>,

    /// The checkout's folder, which defaults to the repository's name
    #[arg(long = "as", value_name = "FOLDER")]
    pub(crate) folder: Option<String>,

    /// Clone none of the repository's ignored directories, such as node_modules/, into the new checkout
    #[arg(long)]
    pub(crate) no_clone: bool,

    /// Copy FILE into the workspace as its workspace manifest once it has the new checkout, with paths relative to the workspace's directory; a workspace of one checkout with a workspace manifest needs it
    #[arg(long, value_name = "FILE")]
    pub(crate) manifest: Option<PathBuf>,

    /// Add each repository that a required need of the workspace's checkouts names and the workspace lacks, and follow the needs of each one added
    #[arg(long, conflicts_with_all = ["repo", "folder"])]
    pub(crate) needed: bool,

    /// Print the workspace that the command would make, and change nothing.
    #[command(flatten)]
    pub(crate) dry_run: DryRun,
}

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

    /// Discard uncommitted changes, untracked files, ignored files such as .env and a clone's stashes, and stop running units; an unmerged branch and the workspace's volumes are still kept
    #[arg(long)]
    pub(crate) force: bool,

    /// Delete the workspace's docker volumes and the data in them
    #[arg(long)]
    pub(crate) delete_volumes: bool,

    /// Delete branches with unmerged commits, commits on a detached HEAD, and a clone's commits that origin does not hold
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
        .args(["names", "all", "over_limit"])
))]
pub(crate) struct CleanArgs {
    /// The names of the workspaces to clean, separated by spaces
    #[arg(value_name = "NAME", num_args = 1..=100)]
    pub(crate) names: Vec<String>,

    /// Run every pass for every workspace
    #[arg(long, conflicts_with_all = ["names", "over_limit"])]
    pub(crate) all: bool,

    /// Clean idle workspaces, oldest first, until the disposable directories of every workspace take no more than the config file's max_disposable
    #[arg(long, conflicts_with = "names")]
    pub(crate) over_limit: bool,

    /// How long a checkout must go unmodified to count as idle, such as 7d, 36h or 0s; it defaults to the config file's clean_idle, or else 7d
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
}

/// The arguments of `mxv up`, `mxv down` and `mxv restart`.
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
    #[arg(short, long, value_name = "WORKSPACE")]
    pub(crate) workspace: Option<String>,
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

    /// Ask deadband for no place, when the command line names no UNIT
    #[arg(long, conflicts_with = "process")]
    pub(crate) no_gate: bool,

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

    /// How many of the log's last lines to print first
    #[arg(long, value_name = "N", default_value_t = 50)]
    pub(crate) lines: usize,
}
