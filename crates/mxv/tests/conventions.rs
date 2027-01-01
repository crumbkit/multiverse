//! The convention tests of the `mxv` command, which hold its command tree,
//! tool record, help pages, examples and failures to crumbkit's conventions with
//! crumbkit-test (KIT-6).
//!
//! They live in an integration test so that the example check can run the
//! built binary, whose path cargo sets only for integration tests.
//! `SNAPSHOTS=overwrite cargo test` writes, rewrites and deletes the golden
//! files.
//!
//! Each example runs in a fresh copy of a directory that the test builds
//! with git: a bare `origin.git`, its clone `app`, a repository `plain`
//! without an origin, a clone `fresh` of an origin without commits, a
//! clone `queried` whose origin is a URL with a query, and a clone `hosted`
//! whose origin is a hosted URL. Its
//! XDG state starts as a copy of `tests/fixtures/xdg`, which holds the
//! records of the workspaces `reading-list` and `wish-list`. Those records
//! name directories under `/home/agent`, which do not exist, so the examples
//! of `show`, `cd` and `remove` read a record whose checkout is already
//! gone. `mxv list` still shows each workspace without a problem, because
//! `/home/agent/mxv` is gone too, and mxv does not name a workspace for
//! removal when the directory that holds it is missing. The screen check
//! needs both records: it runs `mxv list --limit 1` and reads the line that
//! counts the workspace left out. `MXV_ROOT` is
//! unset, and the fixture's config file sets `root = "/home/agent/mxv"`, so
//! the examples of `new` and `show` print a root whose length is the same on
//! every machine. The default root under the temporary `XDG_DATA_HOME`
//! would change the width of the table's columns, because crumbkit-test
//! measures them before it replaces that path with its placeholder. `new`
//! runs as a dry run, which makes no workspace. It fetches the origins that its
//! examples name, which git reads from `app` and `web`.
//!
//! The process verbs `up`, `restart` and `logs` need a live checkout with
//! an `mxv.toml` and start real processes, so their examples do not run
//! here, and `tests/processes.rs` runs them instead. `down` and `status`
//! of the fixture's workspace run, because they read the run files, which
//! the fixture does not hold, and need no checkout.
//!
//! The refusals of `remove` need live checkouts, which a record under
//! `/home/agent` cannot name. The recovery and twin checks therefore also
//! start from [`live_workspaces`], which creates real workspaces with the
//! built binary in a temporary directory and an XDG fixture that holds
//! their records. Each chain of those checks reads the records from a copy
//! of that fixture, and acts on the real checkouts, so each refusal has a
//! workspace of its own.

#![cfg(test)]

use clap::CommandFactory as _;
use crumbkit_test::{
    Allow, Budget, Budgets, Examples, Failing, PathBudgets, Recoveries, Rule, RuntimeFailing,
    Suite, Twin, Twins, Unprovoked,
};
#[path = "support/fixture.rs"]
mod fixture;
#[path = "support/git.rs"]
mod support;

use crumbkit::Code;
use crumbkit::codes::CONFIRM_NEEDS_YES;
use mxv::{
    ARCHIVE_CHANGED, ARCHIVE_CHECKOUT_UNUSABLE, ARCHIVE_CODES, ARCHIVE_IN_USE,
    ARCHIVE_MIRROR_MISSING, ARCHIVE_NAME_TAKEN, ARCHIVE_NOT_FOUND, ARCHIVE_ORIGIN_REFUSED,
    ARCHIVE_PINS_GONE, ARCHIVE_RECORD_TOO_LARGE, ARCHIVE_RENAME_UNFINISHED, ARCHIVE_SOURCE_CHANGED,
    ARCHIVE_UNFINISHED, ARCHIVE_UNKEEPABLE, ARCHIVE_VOLUMES_IN_USE, ARCHIVE_WORKSPACE_REMOVED,
    BRANCH_EXISTS, BRANCH_INVALID, BRANCH_IS_DEFAULT, BRANCH_NOT_FOUND, BRANCH_SHARED_NAME,
    BUILD_FAILED, BUILD_TIMED_OUT, BUILD_UNSTARTABLE, CHECKOUT_INCOMPLETE, CHECKOUT_INVALID_NAME,
    CHECKOUT_LOCKED, CHECKOUT_NAME_TAKEN, CHECKOUT_NOT_FOUND, CHECKOUT_RESUME_BLOCKED,
    CHECKOUT_STASHES, CHECKOUT_UNOWNED, CHECKOUT_UNPUSHED_COMMITS, CHECKOUT_UNREACHABLE_COMMITS,
    CODES, CONFIG_INVALID, CONFIG_NO_LIMIT, CONFIG_UNREADABLE, Cli, DEFINITION_CODES,
    DEFINITION_INCOMPLETE, DEFINITION_NO_ORIGIN, DEFINITION_NOT_A_CHECKOUT,
    DEFINITION_UNKNOWN_UNIT, DIRECTORY_TAKEN, DOCKER_ADDRESS_POOLS_EXHAUSTED,
    DOCKER_COMPOSE_MISSING, DOCKER_FAILED, DOCKER_FOREIGN_OBJECT, DOCKER_NOT_FOUND,
    DOCKER_UNAVAILABLE, ENVIRONMENT_NO_DIRECTORY, ENVIRONMENT_RELATIVE_ROOT, EXEC_CODES,
    EXEC_SANDBOXED_TERMINAL, EXEC_UNSTARTABLE, FILE_UNWRITABLE, GIT_FAILED, GIT_NOT_FOUND,
    GIT_TIMED_OUT, GRANTS_BUSY, KEYCHAIN_REFUSED, MANIFEST_INVALID, MANIFEST_NAME_CLASH,
    MANIFEST_NEEDED, MANIFEST_NEWER, MANIFEST_NO_CHECKOUT, MANIFEST_NOT_FOUND,
    MANIFEST_PROVIDED_UNKNOWN, MANIFEST_RESERVED, MANIFEST_STARMAP_FILE, MANIFEST_STARMAP_INVALID,
    MANIFEST_UNIT_NAME, MANIFEST_UNKNOWN_KEY, MANIFEST_UNREADABLE, MANIFEST_UNRUNNABLE,
    MANIFEST_UNTRUSTED, MIRROR_FETCH_FAILED, MIRROR_LOCKED, MYSQL_DATA_UNREADABLE,
    MYSQL_SOCKET_PATH, NEEDED_CODES, NEEDS_CODES, NEEDS_NO_ORIGIN, NEEDS_NOT_A_CHECKOUT,
    NEEDS_UNREACHABLE, NEW_NO_WORKSPACE_TABLE, ORIGIN_NO_DEFAULT_BRANCH, ORIGIN_REFUSED,
    PATH_INACCESSIBLE, PERMISSIONS_NOT_GRANTED, PHASE_FAILED, PLAN_CHECK, PORT_EXHAUSTED,
    PORT_NOT_FOUND, PORT_TAKEN, POSTGRES_CLUSTER_UNREADABLE, POSTGRES_CLUSTER_VERSION,
    PROCESS_DETACHED_LISTENER, PROCESS_EXITED, PROCESS_FOREIGN_LISTENER, PROCESS_NOT_FOUND,
    PROCESS_NOT_READY, PROCESS_NOT_RUNNING, PROCESS_STILL_NEEDED, PROCESS_TABLE_UNREADABLE,
    PROCESS_UNSTARTABLE, PROCESS_UNSTOPPABLE, PROCESS_UNSUPPORTED_OS, PROXY_CADDY_MISSING,
    PROXY_CADDY_TOO_OLD, PROXY_CHECK_FAILED, PROXY_CODES, PROXY_FORWARD_FAILED,
    PROXY_FORWARD_HELPER_MISSING, PROXY_FORWARD_NEEDS_PERSON, PROXY_FORWARD_UNSUPPORTED,
    PROXY_LOAD_FAILED, PROXY_PORT_DENIED, PROXY_PORT_HELD, PROXY_SOCKET_PATH_TOO_LONG,
    PROXY_START_FAILED, PROXY_TRUST_FAILED, PROXY_TRUST_NEEDS_PERSON, PULL_REQUEST_NO_BRANCH,
    PULL_REQUEST_NOT_FOUND, PULL_REQUEST_SEVERAL_BRANCHES, RECORD_CORRUPT, RECORD_MISMATCHED,
    RECORD_NEWER, RECORD_UNREADABLE, REMOVE_IN_USE, REPAIR_CHANGED, REPAIR_NAMES_TAKEN,
    REPOSITORY_EMPTY_ORIGIN, REPOSITORY_INSIDE_CHECKOUT, REPOSITORY_INSIDE_STATE,
    REPOSITORY_NO_DEFAULT_BRANCH, REPOSITORY_NO_ORIGIN, REPOSITORY_NOT_FOUND,
    REPOSITORY_ORIGIN_REFUSED, REPOSITORY_OUTER_UNKNOWN, REPOSITORY_REPLACED, RESTORE_BRANCH_MOVED,
    RESTORE_CHANGED, RESTORE_COMMIT_MISSING, RESTORE_HOST_HOOK_MISSING, RESTORE_IGNORED_DAMAGED,
    RESTORE_IGNORED_TAKEN, RESTORE_MIRROR_MISSING, RESTORE_NAME_TAKEN, RESTORE_NOT_FOUND,
    RESTORE_ROOT_FILE_CHANGED, RESTORE_STOPPED_HOLDS_OTHER_FILES, RESTORE_UNFINISHED, RUN_CODES,
    SECRET_NOT_GRANTED, SECRET_SET_IN_MANIFEST, SECRET_UNAVAILABLE, SERVICE_BINARY_MISSING,
    SERVICE_BINARY_TOO_OLD, SERVICE_BINARY_WRONG_SERVER, SERVICE_EXTENSION_MISSING,
    SERVICE_SANDBOX_UNAVAILABLE, SOURCE_CODES, SSH_AUTHENTICATION_FAILED, SSH_HOST_KEY_CHANGED,
    SSH_HOST_KEY_UNVERIFIED, TASK_AMBIGUOUS, TASK_UNKNOWN, TEMPLATE_AMBIGUOUS, TEMPLATE_INVALID,
    TOOL, VOLUME_RENAMED, WORKSPACE_ARCHIVE_UNFINISHED, WORKSPACE_BAD_NAME, WORKSPACE_BUSY,
    WORKSPACE_CHANGED, WORKSPACE_CREATING, WORKSPACE_DIRTY, WORKSPACE_EXISTS,
    WORKSPACE_HOST_MISMATCH, WORKSPACE_IGNORED_FILES, WORKSPACE_MISMATCHED_CHECKOUT,
    WORKSPACE_NOT_CURRENT, WORKSPACE_NOT_FOUND, WORKSPACE_OTHER_HOST, WORKSPACE_RUNNING,
    WORKSPACE_STATE_CHANGED, WORKSPACE_TRANSITION_REFUSED, WORKSPACE_VOLUMES,
    WORKSPACE_WORKTREE_KIND, WORKSPACE_WRONG_LOCK,
};
use tempfile::TempDir;

use crate::fixture::{Repositories, repositories};
use crate::support::{git, repository};

/// The reason that a code of the container verbs is unprovoked here.
const DOCKER: &str = "Only a live checkout whose mxv.toml declares containers, with a docker daemon that answers, provokes it; tests/containers.rs provokes it when docker runs.";

/// The reason that a process verb's examples do not run.
const NO_LIVE_CHECKOUT: &str = "The example starts or reads the processes of a live checkout with an mxv.toml, and the fixture's workspace names a checkout under /home/agent, which a test cannot create; tests/processes.rs runs the verb.";

/// The reason that `down` and `restart` ask no question.
const NO_QUESTION: &str = "The command stops only units that mxv up started for the named workspace, and it deletes no file that the person wrote, so it asks no question first.";

/// The reason that a code of `archive` and `restore` is unprovoked here.
const ARCHIVE_STATE: &str = "Only a real workspace or archive in that state provokes it, and the fixture's records name checkouts under /home/agent, which a test cannot create; tests/archive.rs provokes the code, or, for a refusal that needs a change partway through a run, the tests of multiverse's archive module provoke the refusal.";

/// Why the start probes cannot provoke `mxv::archive::changed`.
const ARCHIVE_RACE: &str = "Only a second command that replaces the archive of the name, or starts a unit or a docker volume, between the question of `mxv remove --archived` or `mxv archive` and its deletion provokes it, and the start probes run no second command; tests/archive.rs holds the command at a docker listing while it makes the change.";

/// Why the start probes cannot provoke `mxv::repair::changed`.
const REPAIR_RACE: &str = "Only a second command that changes the records of the name between the question of `mxv repair` and its repair provokes it, and no test runs two commands at that moment.";

/// Why the start probes cannot provoke `mxv::restore::changed`.
const RESTORE_RACE: &str = "Only a second command that changes the records of the name between the question of `mxv restore` and the restore, or between its question about the archive that an earlier restore left and the deletion, provokes it, and no test runs two commands at that moment; the unit tests of mxv's failures check its message and its recovery.";

/// Why the start probes cannot provoke
/// `mxv::restore::stopped_holds_other_files`.
const STOPPED_RESTORE: &str = "Only a restore that a kill stopped after it made the workspace's directory, beside a file that the person put there afterwards, provokes it, and the start probes kill no restore; the killed-restore tests of multiverse's archive module provoke it, and the unit tests of mxv's failures check its message and its hint.";

/// Why the start probes cannot provoke `mxv::repair::names_taken`.
const REPAIR_NAMES: &str = "Only an older archive beside a newer workspace whose 99 dated names are all taken provokes it, and the fixture holds no such archive; multiverse's health tests check the names that the repair tries.";

/// The `mxv` command's opt-outs from crumbkit's conventions, which every
/// check below reads.
const ALLOW: &[Allow] = &[
    Allow::new(Rule::Examples, "up", NO_LIVE_CHECKOUT),
    Allow::new(Rule::Examples, "restart", NO_LIVE_CHECKOUT),
    Allow::new(Rule::Examples, "logs", NO_LIVE_CHECKOUT),
    Allow::new(Rule::Examples, "exec", NO_LIVE_CHECKOUT),
    Allow::new(
        Rule::Yes,
        "exec",
        "The person writes the command after `--`, and mxv cannot tell what it changes, so a question from mxv would ask about every command, harmless or not.",
    ),
    Allow::new(
        Rule::Yes,
        "run",
        "The person chose the task by name, and mxv cannot tell what it changes, so a question from mxv would ask about every task, harmless or not.",
    ),
    Allow::new(
        Rule::Examples,
        "add",
        "The example adds a checkout to a workspace of clones, and the fixture's two workspaces hold git worktrees under /home/agent, which a test cannot create; tests/workspaces.rs runs the verb.",
    ),
    Allow::option(
        Rule::RepeatsAndCommas,
        "needs",
        "--repo",
        "A directory's name can hold a comma, so each --repo names one directory and the option is repeated for each checkout.",
    ),
    Allow::new(
        Rule::Examples,
        "needs",
        "The example reads checkouts whose origins are hosted URLs, and the fixture's repositories have origins that are paths on this machine, which have no origin key; tests/needs.rs runs the verb.",
    ),
    Allow::new(
        Rule::Examples,
        "definition",
        "The example reads a checkout whose origin is a hosted URL and whose mxv.toml declares the unit server, and the fixture's repositories have origins that are paths on this machine, which have no origin key; tests/definition.rs runs the verb.",
    ),
    Allow::new(
        Rule::Examples,
        "archive",
        "The example archives a live workspace, and the fixture's workspace names a checkout under /home/agent, which a test cannot create; tests/archive.rs runs the verb.",
    ),
    Allow::new(
        Rule::Examples,
        "self usage",
        "The output names the day the report starts, which changes every day, and tests/usage.rs checks the usage log instead.",
    ),
    Allow::new(
        Rule::Examples,
        "self figures list",
        "The figures come from the usage log of the machine that runs the test, and tests/usage.rs checks the usage log instead.",
    ),
    Allow::new(
        Rule::Examples,
        "self runs list",
        "The runs come from the usage log of the machine that runs the test, and tests/usage.rs checks the runs of a usage log that it writes.",
    ),
    Allow::new(
        Rule::Examples,
        "self runs export",
        "The lines come from the usage log of the machine that runs the test, and tests/usage.rs checks the lines of a usage log that it writes.",
    ),
    Allow::new(Rule::Yes, "down", NO_QUESTION),
    Allow::new(Rule::Yes, "restart", NO_QUESTION),
    Allow::new(
        Rule::Yes,
        "reclaim",
        "A load manager runs the command when the machine runs short, and no person is there to answer. It stops only the units that mxv up started for idle workspaces, which mxv up starts again, deletes only the disposable directories and the derived state that mxv clean --yes deletes, and archives only idle workspaces, keeping their volumes, which mxv restore brings back, so it asks no question first.",
    ),
    Allow::new(
        Rule::Yes,
        "ports reset",
        "The command replaces only host ports that mxv allocated, refuses while the workspace's units run, and deletes no file that the person wrote, so it asks no question first.",
    ),
    Allow::new(Rule::Examples, "ports reset", NO_LIVE_CHECKOUT),
    Allow::new(
        Rule::Yes,
        "proxy stop",
        "The command stops only the Caddy that mxv started, which the next mxv up of a workspace with a route starts again, and it deletes no file, so it asks no question first.",
    ),
    Allow::new(
        Rule::Examples,
        "proxy trust",
        "The command asks a person at a terminal and raises the system's password prompt, which a test cannot answer; tests/proxy.rs checks its refusal without a terminal.",
    ),
    Allow::new(
        Rule::Examples,
        "proxy install",
        "The command needs a Caddy program and asks a person at a terminal, which a test cannot answer; tests/proxy.rs checks its refusals without Caddy and without a terminal.",
    ),
    Allow::new(Rule::Examples, "proxy forward install", FORWARD_PERSON),
    Allow::new(Rule::Examples, "proxy forward remove", FORWARD_PERSON),
    Allow::new(
        Rule::Yes,
        "proxy forward remove",
        "The command runs sudo at a terminal, so a person types the password before anything changes, and it deletes only the forwarder that mxv proxy forward install wrote.",
    ),
    Allow::new(
        Rule::Examples,
        "proxy check",
        "The command exits with 1 while anything is missing, and the fixture's machine has no Caddy; tests/proxy.rs checks its rows and its exit code.",
    ),
    Allow::option(
        Rule::RepeatsAndCommas,
        "new",
        "--branch",
        "Each --branch belongs to the --repo right before it, which takes one, so a list of them has no meaning; repeats work, one after each --repo.",
    ),
    Allow::option(
        Rule::RepeatsAndCommas,
        "new",
        "--pr",
        "Each --pr belongs to the --repo right before it, which takes one, so a list of them has no meaning; repeats work, one after each --repo.",
    ),
    Allow::new(
        Rule::OneScreen,
        "status",
        "The rows are the units of the one workspace that the caller names, so its manifest bounds them, and a unit that is left out could be the one that failed.",
    ),
    Allow::new(
        Rule::OneScreen,
        "run",
        "Without a task it lists the tasks of the one workspace that the caller names, so its manifests and its mise tasks bound the rows.",
    ),
    Allow::new(
        Rule::OneScreen,
        "ports reset",
        "The rows are the ports of the one workspace that the caller names, so its manifest bounds them.",
    ),
    Allow::new(
        Rule::OneScreen,
        "proxy check",
        "It prints one row for each thing that the proxy needs.",
    ),
    Allow::new(
        Rule::OneScreen,
        "proxy status",
        "The rows are the routes that live workspaces declare, and flightdeck reads every one from its JSON, which default paging would cut to 25.",
    ),
    Allow::new(
        Rule::OneScreen,
        "proxy start",
        "It reports the state of the proxy once it runs, in the rows of `proxy status`.",
    ),
    Allow::new(
        Rule::OneScreen,
        "proxy stop",
        "It reports the state of the proxy once it has stopped, in the rows of `proxy status`.",
    ),
    Allow::new(
        Rule::OneScreen,
        "sweep",
        "It reports each workspace that it archives or keeps, and a person reads every row of the dry run before they say yes.",
    ),
    Allow::untwinned(
        NEWER_RECORD,
        "The record that a newer mxv wrote causes the failure, and every word of the command line that names it reads the same record.",
    ),
    Allow::untwinned(
        CORRUPT_RECORD,
        "The corrupt record causes the failure, and every word of the command line that names it reads the same record.",
    ),
    Allow::untwinned(
        MISMATCHED_RECORD,
        "The record that holds another name causes the failure, and every word of the command line that names it reads the same record.",
    ),
    Allow::untwinned(
        ADD_TO_WORKTREES,
        "The kind of the workspace's record causes the failure, and the fixture holds no workspace of clones to name instead.",
    ),
    Allow::untwinned(
        BAD_CONFIG,
        "The config file causes the failure, and no word of the command line names the config file.",
    ),
    Allow::untwinned(
        UNREADABLE_CONFIG,
        "The directory at the config file's path causes the failure, and no word of the command line names the config file.",
    ),
];

/// `restore` of a name that no archive has.
const RESTORE_MISSING: Failing<'static> = Failing::new(
    RESTORE_NOT_FOUND,
    &["restore", "missing", "--from-origin", "--dry-run"],
);

/// `show` of a record that holds another name than its file.
const MISMATCHED_RECORD: Failing<'static> =
    Failing::new(RECORD_MISMATCHED, &["show", "reading-list"]).xdg("tests/fixtures/xdg-mismatched");

/// `new` with a config file that sets an unknown key.
const BAD_CONFIG: Failing<'static> = Failing::new(
    CONFIG_INVALID,
    &["new", "triage", "--repo", "app", "--dry-run"],
)
.xdg("tests/fixtures/xdg-bad-config");

/// `new` with a directory where the config file belongs.
const UNREADABLE_CONFIG: Failing<'static> = Failing::new(
    CONFIG_UNREADABLE,
    &["new", "triage", "--repo", "app", "--dry-run"],
)
.xdg("tests/fixtures/xdg-config-directory");

/// `show` of a record that a newer mxv wrote.
const NEWER_RECORD: Failing<'static> =
    Failing::new(RECORD_NEWER, &["show", "reading-list"]).xdg("tests/fixtures/xdg-newer");

/// `show` of a record that is not JSON.
const CORRUPT_RECORD: Failing<'static> =
    Failing::new(RECORD_CORRUPT, &["show", "reading-list"]).xdg("tests/fixtures/xdg-corrupt");

/// The budgets of the paths through the help: crumbkit's defaults, and a
/// larger one for `skills print`, which prints the whole mxv skill.
const PATH_BUDGETS: PathBudgets<'_> =
    PathBudgets::new("tests/golden/examples").nodes(&[Budget::new(
        "skills print",
        9_000,
        "An agent loads the whole mxv skill once. Its lines on reaching a workspace's services, which the owner approved word for word, and the paragraph on the lists of commands and schemas, which cargo-crumbkit writes, take it past 8,000 bytes.",
    )]);

/// The budgets of the `-h` pages: crumbkit's defaults, and larger ones for
/// `new`, whose page says where its notes print, for `add`, whose page
/// also names `--needed`, both with `--branch` and `--pr`, and for `proxy`, which lists seven commands.
const PAGE_BUDGETS: Budgets = Budgets::new().nodes(&[
    Budget::new(
        "new",
        1_500,
        "The page says that each note prints on standard error, beside nine options and two examples.",
    ),
    Budget::new(
        "add",
        1_650,
        "The page names --needed in the sentence that the owner approved, beside --branch, --pr, --repo and --manifest, which take long sentences of their own.",
    ),
    Budget::new(
        "proxy",
        860,
        "The page lists seven commands, and forward, the seventh, takes the page past 800 bytes.",
    ),
]);
/// Returns the settings that run the built binary in a fresh copy of the
/// `repositories`, with the XDG state of `tests/fixtures/xdg`.
fn examples(repositories: &Repositories) -> Examples<'_> {
    Examples::new(env!("CARGO_BIN_EXE_mxv"), "tests/golden/examples")
        .env(repositories.env)
        .xdg("tests/fixtures/xdg")
        .fresh_dir(&repositories.path)
        .allow(ALLOW)
}

/// `cd` of a name that no workspace has.
const CD_MISSING: Failing<'static> = Failing::new(WORKSPACE_NOT_FOUND, &["cd", "missing"]);

/// `new` of the name of the workspace in the fixture.
const NEW_TAKEN_NAME: Failing<'static> = Failing::new(
    WORKSPACE_EXISTS,
    &["new", "reading-list", "--repo", "app", "--dry-run"],
);

/// `new` of a name with a slash.
const NEW_BAD_NAME: Failing<'static> = Failing::new(
    WORKSPACE_BAD_NAME,
    &["new", "a/b", "--repo", "app", "--dry-run"],
);

/// `new` of the name of a branch that the repository already has.
const NEW_TAKEN_BRANCH: Failing<'static> = Failing::new(
    BRANCH_EXISTS,
    &["new", "taken", "--repo", "app", "--dry-run"],
);

/// `new` on a branch whose name mxv does not take.
const NEW_INVALID_BRANCH: Failing<'static> = Failing::new(
    BRANCH_INVALID,
    &[
        "new",
        "triage",
        "--repo",
        "app",
        "--branch=a:b",
        "--dry-run",
    ],
)
.values(&[("BRANCH", "login")]);

/// `new` on the default branch of the origin.
const NEW_DEFAULT_BRANCH: Failing<'static> = Failing::new(
    BRANCH_IS_DEFAULT,
    &[
        "new",
        "triage",
        "--repo",
        "app",
        "--branch=main",
        "--dry-run",
    ],
);

/// `new` of a path that does not exist.
const NEW_MISSING_REPOSITORY: Failing<'static> = Failing::new(
    REPOSITORY_NOT_FOUND,
    &["new", "triage", "--repo", "missing", "--dry-run"],
);

/// `new` of a repository without an origin.
const NEW_NO_ORIGIN: Failing<'static> = Failing::new(
    REPOSITORY_NO_ORIGIN,
    &["new", "triage", "--repo", "plain", "--dry-run"],
);

/// `new` of a `--repo` URL that holds a user name and a password.
const NEW_CREDENTIAL_URL: Failing<'static> = Failing::new(
    ORIGIN_REFUSED,
    &[
        "new",
        "triage",
        "--repo",
        "https://someone:hunter2@example.invalid/acme/app",
        "--dry-run",
    ],
);

/// `new` of a repository whose origin is a URL with a query.
const NEW_QUERIED_ORIGIN: Failing<'static> = Failing::new(
    REPOSITORY_ORIGIN_REFUSED,
    &["new", "triage", "--repo", "queried", "--dry-run"],
);

/// `new` of a repository whose origin has no commits.
const NEW_EMPTY_ORIGIN: Failing<'static> = Failing::new(
    REPOSITORY_EMPTY_ORIGIN,
    &["new", "triage", "--repo", "fresh", "--dry-run"],
);

/// `new` with a relative `MXV_ROOT`.
const NEW_RELATIVE_ROOT: Failing<'static> = Failing::new(
    ENVIRONMENT_RELATIVE_ROOT,
    &["new", "triage", "--repo", "app", "--dry-run"],
)
.env(&[("MXV_ROOT", Some("work"))]);

/// `new` of a name whose directory already exists under the default root.
const NEW_TAKEN_DIRECTORY: Failing<'static> = Failing::new(
    DIRECTORY_TAKEN,
    &["new", "triage", "--repo", "app", "--dry-run"],
)
.xdg("tests/fixtures/xdg-taken");

/// `new` with a `PATH` that finds no git.
const NEW_NO_GIT: Failing<'static> = Failing::new(
    GIT_NOT_FOUND,
    &["new", "triage", "--repo", "app", "--dry-run"],
)
.env(&[("PATH", Some("/nonexistent"))]);

/// `clean --over-limit` with a config file that sets no `max_disposable`.
const CLEAN_NO_LIMIT: Failing<'static> =
    Failing::new(CONFIG_NO_LIMIT, &["clean", "--over-limit", "--dry-run"]);

/// `mxv run` of a task that the fixture's workspace does not have. The
/// checkout's directory does not exist, so mise cannot start there. `--json`
/// comes before the task, because each word after the task is the task's.
const RUN_UNKNOWN: Failing<'static> = Failing::new(
    TASK_UNKNOWN,
    &["run", "--json", "-w", "reading-list", "missing"],
);

/// `status` outside every workspace, without a name.
const STATUS_OUTSIDE: Failing<'static> = Failing::new(WORKSPACE_NOT_CURRENT, &["status"]);

/// `status` of a name that no workspace has.
const STATUS_MISSING: Failing<'static> =
    Failing::new(WORKSPACE_NOT_FOUND, &["status", "-w", "missing"]);

/// `new` of two checkouts in the folder `app`.
const NEW_TAKEN_FOLDER: Failing<'static> = Failing::new(
    CHECKOUT_NAME_TAKEN,
    &[
        "new",
        "triage",
        "--repo",
        "app",
        "--repo",
        "app",
        "--as",
        "app",
        "--dry-run",
    ],
);

/// `new` of a checkout in the folder that holds the workspace's
/// `AGENTS.md`.
const NEW_RESERVED_FOLDER: Failing<'static> = Failing::new(
    CHECKOUT_INVALID_NAME,
    &[
        "new",
        "triage",
        "--repo",
        "app",
        "--as",
        "AGENTS.md",
        "--dry-run",
    ],
);

/// `cd` of a checkout that the fixture's workspace does not have.
const CD_MISSING_CHECKOUT: Failing<'static> =
    Failing::new(CHECKOUT_NOT_FOUND, &["cd", "reading-list", "missing"]);

/// `add` to the fixture's workspace, whose record of version 1 holds a git
/// worktree. The name that its recovery asks for is one that no workspace
/// has, because the failure's own `name` is taken.
const ADD_TO_WORKTREES: Failing<'static> = Failing::new(
    WORKSPACE_WORKTREE_KIND,
    &["add", "-w", "reading-list", "--repo", "app", "--dry-run"],
)
.values(&[("NAME", "triage")]);

/// `needs` of a path that does not exist.
const NEEDS_MISSING: Failing<'static> =
    Failing::new(NEEDS_NOT_A_CHECKOUT, &["needs", "--repo", "nowhere"]);

/// `needs` of a repository without an origin.
const NEEDS_PLAIN: Failing<'static> = Failing::new(NEEDS_NO_ORIGIN, &["needs", "--repo", "plain"]);

/// `definition` of a path that does not exist.
const DEFINITION_MISSING: Failing<'static> = Failing::new(
    DEFINITION_NOT_A_CHECKOUT,
    &["definition", "--repo", "nowhere"],
);

/// `definition` of a repository without an origin.
const DEFINITION_PLAIN: Failing<'static> =
    Failing::new(DEFINITION_NO_ORIGIN, &["definition", "--repo", "plain"]);

/// `definition` of a unit that the checkout's `mxv.toml` does not declare.
const DEFINITION_MISSING_UNIT: Failing<'static> = Failing::new(
    DEFINITION_UNKNOWN_UNIT,
    &["definition", "--repo", "hosted", "--unit", "missing"],
);

/// The words of `new` that the fixture accepts, which each `new` line above
/// differs from in one word.
const NEW_TRIAGE: &[&str] = &["new", "triage", "--repo", "app", "--dry-run"];

/// The command lines that start the recovery chains, one for each code that
/// a command line provokes.
const STARTS: &[Failing<'static>] = &[
    CD_MISSING,
    NEW_TAKEN_NAME,
    NEW_BAD_NAME,
    NEW_TAKEN_BRANCH,
    NEW_INVALID_BRANCH,
    NEW_DEFAULT_BRANCH,
    NEW_MISSING_REPOSITORY,
    NEW_NO_ORIGIN,
    NEW_CREDENTIAL_URL,
    NEW_QUERIED_ORIGIN,
    NEW_EMPTY_ORIGIN,
    NEW_RELATIVE_ROOT,
    NEW_TAKEN_DIRECTORY,
    NEW_NO_GIT,
    NEWER_RECORD,
    CORRUPT_RECORD,
    MISMATCHED_RECORD,
    BAD_CONFIG,
    UNREADABLE_CONFIG,
    Failing::new(CONFIRM_NEEDS_YES, &["remove", "reading-list"]),
    RESTORE_MISSING,
    STATUS_OUTSIDE,
    RUN_UNKNOWN,
    STATUS_MISSING,
    CLEAN_NO_LIMIT,
    NEW_TAKEN_FOLDER,
    NEW_RESERVED_FOLDER,
    NEEDS_MISSING,
    NEEDS_PLAIN,
    DEFINITION_MISSING,
    DEFINITION_PLAIN,
    DEFINITION_MISSING_UNIT,
    CD_MISSING_CHECKOUT,
    ADD_TO_WORKTREES,
];

/// The declared codes that no command line in this test provokes, because
/// each needs a state that a fixed fixture cannot hold.
/// Why the failure of a build that outlives its deadline has no line to
/// provoke it.
const BUILD_DEADLINE: &str = "Only a build that runs for an hour provokes it from the command line; the library's build tests shorten the deadline and provoke it.";

/// Why the refusals of a native service's server have no line to provoke
/// them.
const NATIVE: &str = "Only `mxv up` of a live checkout whose mxv.toml declares a postgres service provokes it, with a PATH that lacks postgres, holds an old one, or a cluster of another major version; the tests of multiverse's phase plan provoke each refusal with fake postgres programs.";

/// Why the failures of the proxy have no line to provoke them.
const PROXY_STATE: &str = "Each needs a Caddy program, a held address or a terminal that a fixed fixture cannot hold; tests/proxy.rs provokes them with a missing program, a held address and a refused terminal.";

/// Why the forwarder's commands have no example run and no line to provoke
/// their failures.
const FORWARD_PERSON: &str = "The command runs on a Mac only, asks a person at a terminal and runs sudo, which a test cannot answer; the unit tests of mxv's forward module provoke each failure with stand-in steps, and tests/forward.rs runs the helper.";

/// The code of a removal that deleted the workspace's record and then
/// failed.
const REMOVE_UNFINISHED: Code<'static> = Code::from_spelling("mxv::remove::unfinished");

/// Why the start probes cannot provoke `mxv::origin::no_default_branch`.
const ORIGIN_STATE: &str = "Only an origin without a default branch provokes it, and an example can name a local origin only by a file:// URL with the absolute path of its fresh directory, which changes on every run; tests/workspaces.rs provokes it with such a URL.";

/// Why the start probes cannot provoke the other refusals of a `--branch`
/// or `--pr`.
const START_STATE: &str = "The refusal names the origin by the absolute path of the fixture's fresh directory, which changes on every run, or needs an origin with a pull request; tests/starts.rs provokes the code and checks its steps.";

/// Why the start probes cannot provoke `mxv::new::no_workspace_table`.
const TABLE_STATE: &str = "The refusal names the commit that mxv read, which differs on every run of the fixture; tests/from.rs provokes the code and checks its steps.";

const UNPROVOKED: &[Unprovoked<'static>] = &[
    Unprovoked::new(NEW_NO_WORKSPACE_TABLE, TABLE_STATE),
    Unprovoked::new(BRANCH_NOT_FOUND, START_STATE),
    Unprovoked::new(BRANCH_SHARED_NAME, START_STATE),
    Unprovoked::new(PULL_REQUEST_NOT_FOUND, START_STATE),
    Unprovoked::new(PULL_REQUEST_NO_BRANCH, START_STATE),
    Unprovoked::new(PULL_REQUEST_SEVERAL_BRANCHES, START_STATE),
    Unprovoked::new(ORIGIN_NO_DEFAULT_BRANCH, ORIGIN_STATE),
    Unprovoked::new(PROXY_PORT_HELD, PROXY_STATE),
    Unprovoked::new(PROXY_PORT_DENIED, PROXY_STATE),
    Unprovoked::new(PROXY_CADDY_MISSING, PROXY_STATE),
    Unprovoked::new(PROXY_CADDY_TOO_OLD, PROXY_STATE),
    Unprovoked::new(PROXY_START_FAILED, PROXY_STATE),
    Unprovoked::new(PROXY_LOAD_FAILED, PROXY_STATE),
    Unprovoked::new(PROXY_SOCKET_PATH_TOO_LONG, PROXY_STATE),
    Unprovoked::new(PROXY_TRUST_NEEDS_PERSON, PROXY_STATE),
    Unprovoked::new(PROXY_TRUST_FAILED, PROXY_STATE),
    Unprovoked::new(PROXY_CHECK_FAILED, PROXY_STATE),
    Unprovoked::new(PROXY_FORWARD_NEEDS_PERSON, FORWARD_PERSON),
    Unprovoked::new(PROXY_FORWARD_UNSUPPORTED, FORWARD_PERSON),
    Unprovoked::new(PROXY_FORWARD_HELPER_MISSING, FORWARD_PERSON),
    Unprovoked::new(PROXY_FORWARD_FAILED, FORWARD_PERSON),
    Unprovoked::new(ARCHIVE_NOT_FOUND, ARCHIVE_STATE),
    Unprovoked::new(ARCHIVE_NAME_TAKEN, ARCHIVE_STATE),
    Unprovoked::new(ARCHIVE_SOURCE_CHANGED, ARCHIVE_STATE),
    Unprovoked::new(ARCHIVE_MIRROR_MISSING, ARCHIVE_STATE),
    Unprovoked::new(ARCHIVE_ORIGIN_REFUSED, ARCHIVE_STATE),
    Unprovoked::new(ARCHIVE_UNKEEPABLE, ARCHIVE_STATE),
    Unprovoked::new(ARCHIVE_IN_USE, ARCHIVE_STATE),
    Unprovoked::new(ARCHIVE_CHECKOUT_UNUSABLE, ARCHIVE_STATE),
    Unprovoked::new(ARCHIVE_UNFINISHED, ARCHIVE_STATE),
    Unprovoked::new(ARCHIVE_PINS_GONE, ARCHIVE_STATE),
    Unprovoked::new(ARCHIVE_WORKSPACE_REMOVED, ARCHIVE_STATE),
    Unprovoked::new(ARCHIVE_RENAME_UNFINISHED, ARCHIVE_STATE),
    Unprovoked::new(ARCHIVE_CHANGED, ARCHIVE_RACE),
    Unprovoked::new(REPAIR_CHANGED, REPAIR_RACE),
    Unprovoked::new(RESTORE_CHANGED, RESTORE_RACE),
    Unprovoked::new(REPAIR_NAMES_TAKEN, REPAIR_NAMES),
    Unprovoked::new(RESTORE_STOPPED_HOLDS_OTHER_FILES, STOPPED_RESTORE),
    Unprovoked::new(ARCHIVE_RECORD_TOO_LARGE, ARCHIVE_STATE),
    Unprovoked::new(ARCHIVE_VOLUMES_IN_USE, ARCHIVE_STATE),
    Unprovoked::new(RESTORE_NAME_TAKEN, ARCHIVE_STATE),
    Unprovoked::new(RESTORE_BRANCH_MOVED, ARCHIVE_STATE),
    Unprovoked::new(RESTORE_COMMIT_MISSING, ARCHIVE_STATE),
    Unprovoked::new(RESTORE_MIRROR_MISSING, ARCHIVE_STATE),
    Unprovoked::new(RESTORE_UNFINISHED, ARCHIVE_STATE),
    Unprovoked::new(RESTORE_ROOT_FILE_CHANGED, ARCHIVE_STATE),
    Unprovoked::new(RESTORE_IGNORED_DAMAGED, ARCHIVE_STATE),
    Unprovoked::new(RESTORE_IGNORED_TAKEN, ARCHIVE_STATE),
    Unprovoked::new(
        RESTORE_HOST_HOOK_MISSING,
        "Only an archive that another program's archive hook wrote under mxv's host profile provokes it, which mxv never writes; the tests of multiverse's archive module provoke the refusal.",
    ),
    Unprovoked::new(
        MIRROR_LOCKED,
        "Only a mirror whose lock another mxv command holds for longer than mxv waits provokes it, which is longer than the check waits for a run; the library's workspace tests provoke it with a short wait.",
    ),
    Unprovoked::new(
        MIRROR_FETCH_FAILED,
        "Only an origin that cannot be fetched provokes it, and the check's fixture keeps its origin; tests/workspaces.rs provokes it with an origin that is gone.",
    ),
    Unprovoked::new(
        SSH_AUTHENTICATION_FAILED,
        "Only an SSH origin whose host refuses every key provokes it, and the check's fixture has a local origin; tests/workspaces.rs provokes it with a fake ssh that refuses.",
    ),
    Unprovoked::new(
        SSH_HOST_KEY_UNVERIFIED,
        "Only an SSH origin whose host key the known hosts file lacks provokes it, and the check's fixture has a local origin; the library's git tests provoke it with a fake ssh.",
    ),
    Unprovoked::new(
        SSH_HOST_KEY_CHANGED,
        "Only an SSH origin whose host key changed provokes it, and the check's fixture has a local origin; the library's ssh tests read ssh's warning about a changed key.",
    ),
    Unprovoked::new(
        TEMPLATE_INVALID,
        "Only a malformed template in the config directory's templates provokes it, and the check's fixture has no templates; tests/workspaces.rs provokes it with a template that lists the repository's origin and holds a key after its [template] header.",
    ),
    Unprovoked::new(
        MANIFEST_UNTRUSTED,
        "Only a `--manifest` file inside a git work tree or under the workspaces' root provokes it, and the check's command lines name no manifest file; tests/workspaces.rs provokes it with the repository's own mxv.toml.",
    ),
    Unprovoked::new(
        TEMPLATE_AMBIGUOUS,
        "Only two templates that list the repository's origin provoke it, and the check's fixture has no templates; tests/workspaces.rs provokes it with two such templates.",
    ),
    Unprovoked::new(
        WORKSPACE_CHANGED,
        "Only a workspace that changes while mxv remove waits for the person's answer provokes it, and the check's runs have no terminal to wait at; the library's workspace tests provoke the change.",
    ),
    Unprovoked::new(
        REMOVE_IN_USE,
        "Only a process outside phase whose working directory is in the workspace provokes it, and the check's fixture has none; tests/workspaces.rs starts such a process and provokes it.",
    ),
    Unprovoked::new(
        REMOVE_UNFINISHED,
        "Only a live workspace whose run files, docker volumes or service data mxv cannot delete provokes it, and the check's fixture copies keep the permissions writable; tests/workspaces.rs provokes it with a run directory that mxv cannot write and runs the recovery.",
    ),
    Unprovoked::new(
        NEEDS_UNREACHABLE,
        "Only `mxv add --needed` in a live workspace of clones, one of which needs a repository that git cannot fetch, provokes it; tests/needed.rs provokes it and runs its steps.",
    ),
    Unprovoked::new(
        DEFINITION_INCOMPLETE,
        "Only a checkout whose mxv.toml holds a table that mxv refuses provokes it, and the fixture's mxv.toml has none; tests/definition.rs provokes it.",
    ),
    Unprovoked::new(
        REPOSITORY_INSIDE_CHECKOUT,
        "Only a repository inside a checkout of a workspace provokes it, and the fixture's checkouts hold none; tests/definition/inside.rs provokes it.",
    ),
    Unprovoked::new(
        REPOSITORY_INSIDE_STATE,
        "Only a repository in the folder where mxv keeps the files of running processes provokes it, and the fixture has none; tests/definition/changed.rs provokes it.",
    ),
    Unprovoked::new(
        REPOSITORY_REPLACED,
        "Only a folder that another one replaces while mxv reads it provokes it; tests/definition/changed.rs provokes it.",
    ),
    Unprovoked::new(
        REPOSITORY_OUTER_UNKNOWN,
        "Only a repository inside another one provokes it, beside a record that mxv cannot read, and the fixture has neither; tests/definition/inside.rs provokes it.",
    ),
    Unprovoked::new(
        PATH_INACCESSIBLE,
        "Only a workspace path below a directory without search permission provokes it, and the check's fixture copies keep the permissions searchable; the library's workspace tests provoke it.",
    ),
    Unprovoked::new(
        ENVIRONMENT_NO_DIRECTORY,
        "Only a run in which mxv finds no home directory provokes it, and etcetera reads the home directory from the user database when HOME is unset, so every test run has one.",
    ),
    Unprovoked::new(
        CHECKOUT_UNOWNED,
        "Only a checkout directory that git does not list provokes it, and the fixture's workspace has no checkout directory.",
    ),
    Unprovoked::new(
        REPOSITORY_NO_DEFAULT_BRANCH,
        "Only a clone whose origin has branches but no default branch provokes it; the library's git tests provoke it.",
    ),
    Unprovoked::new(
        GIT_FAILED,
        "Only a git command that fails in a working repository provokes it, such as a fetch from an origin that is gone; the library's git tests provoke it.",
    ),
    Unprovoked::new(
        GIT_TIMED_OUT,
        "Only a git command that runs past its deadline of 30, 120 or 600 seconds provokes it, which is longer than the check waits for a run.",
    ),
    Unprovoked::new(
        RECORD_UNREADABLE,
        "Only a record directory without read permission provokes it, and the check's fixture copies keep the permissions readable.",
    ),
    Unprovoked::new(
        FILE_UNWRITABLE,
        "Only a directory without write permission or a full disk provokes it, and the examples write nothing outside their fresh directories.",
    ),
    Unprovoked::new(WORKSPACE_RUNNING, LIVE),
    Unprovoked::new(WORKSPACE_VOLUMES, DOCKER),
    Unprovoked::new(
        DOCKER_NOT_FOUND,
        "Only a live checkout whose mxv.toml declares containers, on a PATH without docker, provokes it; tests/containers.rs provokes it.",
    ),
    Unprovoked::new(
        DOCKER_UNAVAILABLE,
        "Only a docker daemon that does not answer provokes it, which the fixture cannot hold; tests/containers.rs provokes it with a docker that cannot reach its daemon.",
    ),
    Unprovoked::new(
        DOCKER_ADDRESS_POOLS_EXHAUSTED,
        "Only a docker daemon whose address pools are used up provokes it, which a test cannot make without changing the daemon; the library's docker tests read docker's message for it.",
    ),
    Unprovoked::new(
        DOCKER_COMPOSE_MISSING,
        "Only a docker without its compose plugin provokes it; tests/containers.rs provokes it with a docker whose compose command fails.",
    ),
    Unprovoked::new(DOCKER_FAILED, DOCKER),
    Unprovoked::new(DOCKER_FOREIGN_OBJECT, DOCKER),
    Unprovoked::new(MANIFEST_NOT_FOUND, LIVE),
    Unprovoked::new(MANIFEST_UNIT_NAME, LIVE),
    Unprovoked::new(MANIFEST_UNRUNNABLE, LIVE),
    Unprovoked::new(
        VOLUME_RENAMED,
        "Only `mxv add` to a workspace of one clone whose container has run and left a docker volume provokes it, with a docker daemon that answers.",
    ),
    Unprovoked::new(
        PHASE_FAILED,
        "Only a failure of phase that mxv has no code of its own for provokes it, such as a run record that phase cannot read, or a container that docker may still be creating for an interrupted `mxv up`.",
    ),
    Unprovoked::new(MANIFEST_UNKNOWN_KEY, LIVE),
    Unprovoked::new(MANIFEST_NEWER, LIVE),
    Unprovoked::new(PORT_NOT_FOUND, LIVE),
    Unprovoked::new(MANIFEST_RESERVED, LIVE),
    Unprovoked::new(MANIFEST_INVALID, LIVE),
    Unprovoked::new(MANIFEST_STARMAP_FILE, LIVE),
    Unprovoked::new(
        MANIFEST_PROVIDED_UNKNOWN,
        "Only `mxv up` of a live checkout whose process's starmap file binds a unit or port that the manifest lacks provokes it; tests/provided.rs provokes it.",
    ),
    Unprovoked::new(
        MANIFEST_STARMAP_INVALID,
        "Only `mxv up` of a live checkout whose process's starmap file does not parse provokes it; tests/provided.rs provokes it.",
    ),
    Unprovoked::new(
        PLAN_CHECK,
        "Only `mxv up` of a live checkout whose dependency plan fails a check provokes it, and no plan that mxv builds today fails one; the library's tests of the checks provoke them with plans built to break each.",
    ),
    Unprovoked::new(
        MANIFEST_NO_CHECKOUT,
        "Only a checkout whose mxv.toml names `<checkout>/<unit>` of a checkout that the workspace lacks provokes it, and the fixture's workspace has no such file; tests/provided.rs provokes it.",
    ),
    Unprovoked::new(
        MANIFEST_NAME_CLASH,
        "Only two checkouts whose mxv.toml files declare names that clash once prefixed provoke it, and the fixture's workspace has one checkout; tests/workspaces.rs provokes it.",
    ),
    Unprovoked::new(
        MANIFEST_NEEDED,
        "Only `mxv add` to a live workspace of one clone with a workspace manifest provokes it, and the fixture's workspace holds a git worktree; tests/multirepo.rs provokes it.",
    ),
    Unprovoked::new(
        CHECKOUT_INCOMPLETE,
        "Only `mxv add` to a live workspace of clones whose record names an unfinished checkout provokes it, and the fixture's workspace holds a git worktree; tests/multirepo.rs provokes it.",
    ),
    Unprovoked::new(
        CHECKOUT_RESUME_BLOCKED,
        "Only `mxv add` that resumes an unfinished clone whose directory holds work provokes it, and the fixture's workspace holds a git worktree; the library's tests provoke it.",
    ),
    Unprovoked::new(
        MANIFEST_UNREADABLE,
        "Only an mxv.toml without read permission provokes it, in a live checkout that the fixture cannot hold.",
    ),
    Unprovoked::new(PROCESS_NOT_FOUND, LIVE),
    Unprovoked::new(
        PROCESS_NOT_RUNNING,
        "Only `mxv exec` for a unit of a live checkout that does not run provokes it; tests/run_steps.rs provokes it and follows its step.",
    ),
    Unprovoked::new(
        crumbkit::codes::CLI_USAGE,
        "Only `mxv exec --json` and `mxv run --json` with a task provoke mxv's own use of crumbkit's code, and without `--json` each prints what its command prints and no document, so it has no twin; src/exec/tests.rs and src/run/tests.rs check its step.",
    ),
    Unprovoked::new(
        EXEC_UNSTARTABLE,
        "Only `mxv exec` or `mxv run` of a live workspace with a program that is not there provokes it; tests/run_steps.rs provokes it and follows its step.",
    ),
    Unprovoked::new(
        EXEC_SANDBOXED_TERMINAL,
        "Only `mxv exec` for a sandboxed unit that runs, with a terminal on its streams, provokes it, and the check's runs have no terminal; src/exec/tests.rs checks its step.",
    ),
    Unprovoked::new(PROCESS_EXITED, LIVE),
    Unprovoked::new(BUILD_FAILED, LIVE),
    Unprovoked::new(BUILD_UNSTARTABLE, LIVE),
    Unprovoked::new(BUILD_TIMED_OUT, BUILD_DEADLINE),
    Unprovoked::new(SERVICE_BINARY_MISSING, NATIVE),
    Unprovoked::new(SERVICE_BINARY_TOO_OLD, NATIVE),
    Unprovoked::new(
        SERVICE_BINARY_WRONG_SERVER,
        "Only `mxv up` of a live checkout whose mxv.toml declares a mysql service provokes it, with a MariaDB mysqld on PATH; the tests of multiverse's host binaries and phase plan provoke it with a fake mysqld.",
    ),
    Unprovoked::new(
        SERVICE_SANDBOX_UNAVAILABLE,
        "Only `mxv up` of a live checkout whose mxv.toml declares a dynamodb, s3, sqs, kms, ses or sts service provokes it, with a floci-aws on PATH and a machine that offers no sandbox; the tests of multiverse's phase plan provoke it.",
    ),
    Unprovoked::new(
        SERVICE_EXTENSION_MISSING,
        "Only `mxv up` of a live checkout whose mxv.toml names an extension of a postgres service provokes it, with a PostgreSQL that lacks the extension; tests/run_steps.rs provokes it with a fake initdb and follows its step.",
    ),
    Unprovoked::new(
        MYSQL_SOCKET_PATH,
        "Only `mxv up` of a live checkout whose mxv.toml declares a mysql service provokes it, with service data whose path leaves the socket more than 103 bytes; tests/mysql.rs and multiverse's phase plan provoke it.",
    ),
    Unprovoked::new(
        MYSQL_DATA_UNREADABLE,
        "Only `mxv up` of a live checkout whose mxv.toml declares a mysql service provokes it, with a data directory that cannot be listed; the tests of multiverse's mysql server provoke it with a directory of mode 0000.",
    ),
    Unprovoked::new(POSTGRES_CLUSTER_VERSION, NATIVE),
    Unprovoked::new(
        POSTGRES_CLUSTER_UNREADABLE,
        "Only `mxv up` of a live checkout whose mxv.toml declares a postgres service provokes it, with a cluster whose PG_VERSION cannot be read; the tests of multiverse's phase plan and of its postgres service provoke it with a directory in place of the file.",
    ),
    Unprovoked::new(PROCESS_NOT_READY, LIVE),
    Unprovoked::new(PROCESS_FOREIGN_LISTENER, LIVE),
    Unprovoked::new(PROCESS_DETACHED_LISTENER, LIVE),
    Unprovoked::new(
        PROCESS_UNSUPPORTED_OS,
        "Only an operating system whose libproc structs have another size than the ones mxv reads provokes it.",
    ),
    Unprovoked::new(
        PROCESS_UNSTOPPABLE,
        "Only a process group that outlives SIGKILL provokes it, such as a process stuck in the kernel, which a test cannot make on demand.",
    ),
    Unprovoked::new(PORT_TAKEN, LIVE),
    Unprovoked::new(PERMISSIONS_NOT_GRANTED, LIVE),
    Unprovoked::new(PROCESS_STILL_NEEDED, LIVE),
    Unprovoked::new(
        SECRET_NOT_GRANTED,
        "Only `mxv up` of a live checkout whose process's starmap file names a secret reference that no person granted provokes it; tests/secrets.rs provokes it.",
    ),
    Unprovoked::new(
        SECRET_UNAVAILABLE,
        "Only `mxv up` of a live checkout whose granted secret reference its store cannot read provokes it; tests/secrets.rs provokes it with an `op` that fails.",
    ),
    Unprovoked::new(
        SECRET_SET_IN_MANIFEST,
        "Only `mxv up` of a live checkout whose manifest env writes a value for a secret of a process's starmap file provokes it; tests/needs.rs provokes it.",
    ),
    Unprovoked::new(
        KEYCHAIN_REFUSED,
        "Only a Keychain that refuses to delete a workspace's items, such as a locked one, provokes it, which a test cannot make on demand; the library's lifecycle tests provoke it with a removal whose deletion fails.",
    ),
    Unprovoked::new(
        PROCESS_UNSTARTABLE,
        "Only a manifest process whose cwd is missing from a live checkout provokes it; the library's process tests provoke it.",
    ),
    Unprovoked::new(
        PROCESS_TABLE_UNREADABLE,
        "Only a PATH without ps, during a run that has started processes, provokes it, which the fixture cannot hold.",
    ),
    Unprovoked::new(
        PORT_EXHAUSTED,
        "Only a port range whose every port is held or taken provokes it.",
    ),
    Unprovoked::new(
        WORKSPACE_BUSY,
        "Only a second mxv command that runs while the first holds the workspace's lock, or a yes at `mxv preflight` while another yes holds the lock of the approvals file, provokes it; tests/processes.rs provokes the first, and src/preflight/tests.rs checks the recovery of the second.",
    ),
    Unprovoked::new(
        GRANTS_BUSY,
        "Only a second mxv command that grants the same repository's permissions while the first holds the grant file's lock provokes it, and the check's runs have no terminal to answer the question; the library's build tests provoke it with a short wait.",
    ),
    Unprovoked::new(
        WORKSPACE_CREATING,
        "Only a workspace whose `mxv new` stopped before its last write provokes it, and the fixture's workspace is live; tests/processes.rs, tests/multirepo.rs and tests/archive.rs provoke it with a record that says `creating`.",
    ),
    Unprovoked::new(
        WORKSPACE_STATE_CHANGED,
        "Only a command whose record changes state between its read and its write provokes it, and no test runs two commands at that moment; the library's store tests provoke it.",
    ),
    Unprovoked::new(
        WORKSPACE_TRANSITION_REFUSED,
        "No command asks the store for a move that no workspace makes; the library's store tests provoke it.",
    ),
    Unprovoked::new(
        WORKSPACE_MISMATCHED_CHECKOUT,
        "No command builds a record whose checkout does not match its kind; the library's store tests provoke it.",
    ),
    Unprovoked::new(
        WORKSPACE_WRONG_LOCK,
        "No command passes the lock of one workspace to an operation on another; the library's runs and lifecycle tests provoke it.",
    ),
    Unprovoked::new(
        WORKSPACE_HOST_MISMATCH,
        "mxv gives its workspaces and archives one host profile; the library's host tests provoke it.",
    ),
    Unprovoked::new(
        WORKSPACE_OTHER_HOST,
        "Only a record or archive that another program wrote under its own host profile provokes it, and the fixture's records have no owner; tests/archive.rs provokes it with an archive that names another host.",
    ),
    Unprovoked::new(
        WORKSPACE_ARCHIVE_UNFINISHED,
        "Only a live checkout whose record has no stable id, beside an archive record of its name that an older mxv left retiring without one or that cannot be read, provokes it; tests/processes.rs provokes it.",
    ),
];

/// The reason that a code of the process verbs is unprovoked here.
const LIVE: &str = "Only a live checkout with an mxv.toml provokes it, and the fixture's workspace names a checkout under /home/agent, which a test cannot create; tests/processes.rs provokes it.";

/// Real workspaces of the clone `app` in a temporary directory, which
/// [`live_workspaces`] creates, and the XDG fixture that holds their
/// records.
struct Live {
    /// The temporary directory, which the test deletes when it drops.
    _dir: TempDir,
    /// The XDG fixture, whose `state` directory holds the records.
    xdg: std::path::PathBuf,
}

/// Returns real workspaces, each in the state that one refusal of
/// `remove` needs. The clones are `changed`, with an untracked file,
/// `secret`, with an ignored `.env`, `unpushed`, with a commit that origin
/// does not hold, `stashed`, with a stash entry, and `clean`, with nothing
/// that stops a removal. The workspaces of git worktrees, which mxv made
/// before clones, are `detached`, with a commit on a detached `HEAD`, and
/// `locked`, with a checkout that git lists as locked.
fn live_workspaces() -> Live {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let app = repository(&root);
    write_text(&app.join(".git/info/exclude"), ".env\n");
    let xdg = root.join("xdg");
    for name in ["changed", "secret", "unpushed", "stashed", "clean"] {
        #[expect(
            clippy::disallowed_methods,
            reason = "the fixture runs the built binary to create real workspaces"
        )]
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_mxv"))
            .args(["new", name, "--repo"])
            .arg(&app)
            .env_clear()
            .env("PATH", support::PATH)
            .envs(support::GIT_ENV.iter().copied())
            .env("HOME", root.join("home"))
            .env("MXV_ROOT", root.join("workspaces"))
            .env("XDG_CONFIG_HOME", xdg.join("config"))
            .env("XDG_DATA_HOME", xdg.join("data"))
            .env("XDG_STATE_HOME", xdg.join("state"))
            .env("XDG_CACHE_HOME", xdg.join("cache"))
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "mxv new {name} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    let checkout = |name: &str| root.join("workspaces").join(name).join("app");
    for name in ["detached", "locked"] {
        worktree_workspace(&app, &root.join("workspaces"), &xdg, name);
    }
    two_checkouts_with_one_task(&root, &app, &xdg);
    write_text(&checkout("changed").join("notes.md"), "notes");
    write_text(&checkout("secret").join(".env"), "TOKEN=1");
    git(
        &checkout("unpushed"),
        &["commit", "--quiet", "--allow-empty", "-m", "Unpushed"],
    );
    write_text(&checkout("stashed").join("notes.md"), "notes");
    git(
        &checkout("stashed"),
        &["stash", "push", "--quiet", "--include-untracked"],
    );
    git(&checkout("detached"), &["switch", "--quiet", "--detach"]);
    git(
        &checkout("detached"),
        &["commit", "--quiet", "--allow-empty", "-m", "Lost"],
    );
    git(
        &app,
        &[
            "worktree",
            "lock",
            "--reason",
            "in use",
            checkout("locked").to_str().unwrap(),
        ],
    );
    Live { _dir: dir, xdg }
}

/// Creates the workspace `both`, with the checkouts `app` and `second` of
/// `app`, whose manifests declare the same task, so a run of that task is
/// refused.
fn two_checkouts_with_one_task(
    root: &std::path::Path,
    app: &std::path::Path,
    xdg: &std::path::Path,
) {
    #[expect(
        clippy::disallowed_methods,
        reason = "the fixture runs the built binary to create a real workspace"
    )]
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_mxv"))
        .args(["new", "both", "--repo"])
        .arg(app)
        .arg("--repo")
        .arg(app)
        .args(["--as", "second"])
        .env_clear()
        .env("PATH", support::PATH)
        .envs(support::GIT_ENV.iter().copied())
        .env("HOME", root.join("home"))
        .env("MXV_ROOT", root.join("workspaces"))
        .env("XDG_CONFIG_HOME", xdg.join("config"))
        .env("XDG_DATA_HOME", xdg.join("data"))
        .env("XDG_STATE_HOME", xdg.join("state"))
        .env("XDG_CACHE_HOME", xdg.join("cache"))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "mxv new both failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let task = "[tasks.check]\nargv = [\"true\"]\n";
    for folder in ["app", "second"] {
        write_text(
            &root.join("workspaces/both").join(folder).join("mxv.toml"),
            task,
        );
    }
}

/// Makes the workspace `name` below `workspaces` as mxv made workspaces
/// before clones: a git worktree of `app` on a new branch `name`, and a
/// record of version 1 without a `kind` in the state directory of `xdg`.
fn worktree_workspace(
    app: &std::path::Path,
    workspaces: &std::path::Path,
    xdg: &std::path::Path,
    name: &str,
) {
    let workspace = workspaces.join(name);
    let checkout = workspace.join("app");
    std::fs::create_dir_all(&workspace).unwrap();
    git(app, &["branch", "--no-track", name, "origin/main"]);
    git(
        app,
        &[
            "worktree",
            "add",
            "--quiet",
            checkout.to_str().unwrap(),
            name,
        ],
    );
    let commit = git(&checkout, &["rev-parse", "HEAD"]);
    let record = serde_json::json!({
        "version": 1,
        "name": name,
        "path": workspace,
        "checkouts": [{
            "name": "app",
            "backend": "git",
            "source": app,
            "path": checkout,
            "branch": name,
            "base": "refs/remotes/origin/main",
            "commit": commit.trim(),
        }],
    });
    let records = xdg.join("state").join("mxv").join("workspaces");
    std::fs::create_dir_all(&records).unwrap();
    write_text(&records.join(format!("{name}.json")), &record.to_string());
}

/// Writes `text` to the file at `path`, as a person editing a file by hand
/// would.
fn write_text(path: &std::path::Path, text: &str) {
    #[expect(
        clippy::disallowed_methods,
        reason = "the fixture writes a file that a person would write by hand"
    )]
    std::fs::write(path, text).unwrap();
}

impl Live {
    /// Returns the dry run of `remove` that fails with `code` on the
    /// workspace `name`, with the records of the live workspaces.
    fn line(&self, code: crumbkit::Code, name: &str) -> RuntimeFailing {
        RuntimeFailing::new(code, ["remove", name, "--dry-run"]).xdg(&self.xdg)
    }

    /// Returns the refusals of `remove` that the live workspaces provoke.
    fn refusals(&self) -> Vec<RuntimeFailing> {
        vec![
            self.line(WORKSPACE_DIRTY, "changed"),
            self.line(WORKSPACE_IGNORED_FILES, "secret"),
            self.line(CHECKOUT_UNREACHABLE_COMMITS, "detached"),
            self.line(CHECKOUT_LOCKED, "locked"),
            self.line(CHECKOUT_UNPUSHED_COMMITS, "unpushed"),
            self.line(CHECKOUT_STASHES, "stashed"),
        ]
    }

    /// Returns `mxv run` of a task that two checkouts hold. `--json` comes
    /// before the task, because each word after the task is the task's.
    fn ambiguous(&self) -> RuntimeFailing {
        RuntimeFailing::new(TASK_AMBIGUOUS, ["run", "--json", "-w", "both", "check"]).xdg(&self.xdg)
    }
}

/// One twin for each declared code that a command line provokes. Each twin
/// differs from its refused line in one word or one variable (TEST-1).
const PAIRS: &[Twin<'static>] = &[
    Twin::new(CD_MISSING, &["cd", "reading-list"]),
    Twin::new(RUN_UNKNOWN, &["run", "--json", "-w", "reading-list"]),
    Twin::new(
        RESTORE_MISSING,
        &["restore", "sample", "--from-origin", "--dry-run"],
    ),
    Twin::new(NEW_TAKEN_NAME, NEW_TRIAGE),
    Twin::new(NEW_BAD_NAME, NEW_TRIAGE),
    Twin::new(NEW_TAKEN_BRANCH, NEW_TRIAGE),
    Twin::new(NEW_INVALID_BRANCH, NEW_TRIAGE),
    Twin::new(NEW_DEFAULT_BRANCH, NEW_TRIAGE),
    Twin::new(NEW_MISSING_REPOSITORY, NEW_TRIAGE),
    Twin::new(NEW_NO_ORIGIN, NEW_TRIAGE),
    Twin::new(NEW_CREDENTIAL_URL, NEW_TRIAGE),
    Twin::new(NEW_QUERIED_ORIGIN, NEW_TRIAGE),
    Twin::new(NEW_EMPTY_ORIGIN, NEW_TRIAGE),
    Twin::variable(NEW_RELATIVE_ROOT, "MXV_ROOT"),
    Twin::new(
        NEW_TAKEN_DIRECTORY,
        &["new", "sorting", "--repo", "app", "--dry-run"],
    ),
    Twin::variable(NEW_NO_GIT, "PATH"),
    Twin::new(STATUS_OUTSIDE, &["status", "--workspace=reading-list"]),
    Twin::new(CLEAN_NO_LIMIT, &["clean", "--all", "--dry-run"]),
    Twin::new(
        NEW_TAKEN_FOLDER,
        &[
            "new",
            "triage",
            "--repo",
            "app",
            "--repo",
            "app",
            "--as",
            "copy",
            "--dry-run",
        ],
    ),
    Twin::new(
        NEW_RESERVED_FOLDER,
        &["new", "triage", "--repo", "app", "--as", "api", "--dry-run"],
    ),
    Twin::new(CD_MISSING_CHECKOUT, &["cd", "reading-list", "app"]),
    Twin::new(NEEDS_MISSING, &["needs", "--repo", "hosted"]),
    Twin::new(NEEDS_PLAIN, &["needs", "--repo", "hosted"]),
    Twin::new(DEFINITION_MISSING, &["definition", "--repo", "hosted"]),
    Twin::new(DEFINITION_PLAIN, &["definition", "--repo", "hosted"]),
    Twin::new(
        DEFINITION_MISSING_UNIT,
        &["definition", "--repo", "hosted", "--unit", "server"],
    ),
];

/// The fixtures of every check, built fresh for each test that `conventions!`
/// expands, and deleted when the test ends.
///
/// The recovery chains act on the live checkouts, so a test never shares
/// them with another test.
struct Fixtures {
    /// The temporary directory of the repositories that each example starts
    /// in a copy of.
    repositories: Repositories,
    /// The live workspaces that the recovery and twin checks act on, which
    /// the test deletes when it drops.
    _live: Live,
    /// The failures that the recovery check starts from.
    starts: Vec<Failing<'static>>,
    /// The pairs that the twin check compares.
    pairs: Vec<Twin<'static>>,
}

/// Every failure code that a command of `mxv` can print.
const ALL_CODES: &[&[crumbkit::Code<'static>]] = &[
    CODES,
    RUN_CODES,
    ARCHIVE_CODES,
    PROXY_CODES,
    NEEDS_CODES,
    NEEDED_CODES,
    DEFINITION_CODES,
    SOURCE_CODES,
    EXEC_CODES,
];

/// Returns the fixtures that the suite of the `mxv` command reads.
fn fixtures() -> Fixtures {
    let repositories = repositories();
    let live = live_workspaces();
    let mut starts = STARTS.to_vec();
    starts.extend(
        live.refusals()
            .into_iter()
            .chain([live.ambiguous()])
            .map(RuntimeFailing::into_failing),
    );
    let mut pairs = PAIRS.to_vec();
    pairs.extend(
        live.refusals()
            .into_iter()
            .map(|refused| refused.twin(["remove", "clean", "--dry-run"])),
    );
    pairs.push(live.ambiguous().twin(["run", "--json", "-w", "both"]));
    Fixtures {
        repositories,
        _live: live,
        starts,
        pairs,
    }
}

impl Fixtures {
    /// Returns the suite of the `mxv` command.
    fn suite(&self) -> Suite<'_> {
        let examples = examples(&self.repositories);
        let recoveries = Recoveries::lists(examples, ALL_CODES)
            .starts(&self.starts)
            .unprovoked(UNPROVOKED);
        let twins = Twins::lists(examples, ALL_CODES)
            .pairs(&self.pairs)
            .unprovoked(UNPROVOKED);
        Suite::new(|| (Cli::command(), TOOL))
            .allow(ALLOW)
            .verbs(&[
                "usage", "reset", "install", "check", "print", "status", "start", "stop", "trust",
                "remove", "export",
            ])
            .budgets(PAGE_BUDGETS)
            .path_budgets(PATH_BUDGETS)
            .examples(examples)
            .recoveries(recoveries)
            .twins(twins)
    }
}

crumbkit_test::conventions!(fixtures().suite());

/// The words by which a test file names the shared variables of each run
/// of mxv: `GIT_ENV` of `support/git.rs`, or `ENV` of `support/fixture.rs`,
/// which a file names by mounting that file.
const SHARED_ENV_WORDS: &[&str] = &["GIT_ENV", "#[path = \"support/fixture.rs\"]"];

/// What each run of mxv in a test must carry, as the support files spell it:
/// the variable that keeps saved secrets off the login Keychain, and a
/// deadband socket that no daemon listens on.
const SHARED_ENV_PAIRS: &[&str] = &[
    "(\"MXV_TEST_KEYCHAIN\", \"1\")",
    "(\"DEADBAND_SOCKET\", \"/nonexistent/deadband.sock\")",
];

#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test reads the source files of mxv's tests, which no store module holds"
)]
fn every_test_file_that_runs_mxv_takes_the_shared_variables_that_keep_it_off_the_login_keychain_and_the_real_deadband()
 {
    let tests = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
    for support in ["support/git.rs", "support/fixture.rs"] {
        let text = std::fs::read_to_string(tests.join(support)).unwrap();
        for pair in SHARED_ENV_PAIRS {
            assert!(text.contains(pair), "{support} no longer sets {pair}");
        }
    }
    let mut missing = Vec::new();
    for entry in std::fs::read_dir(&tests).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_none_or(|extension| extension != "rs") {
            continue;
        }
        let text = std::fs::read_to_string(&path).unwrap();
        if !text.contains("CARGO_BIN_EXE_mxv") {
            continue;
        }
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if !text.contains("#[path = \"support/git.rs\"]") {
            missing.push(format!("{name} does not mount support/git.rs"));
        }
        if !SHARED_ENV_WORDS.iter().any(|word| text.contains(word)) {
            missing.push(format!("{name} does not use GIT_ENV or support/fixture.rs"));
        }
        // A command that set the Keychain variable by hand would lack the
        // other shared variables.
        if text.contains(".env(\"MXV_TEST_KEYCHAIN\"") || text.contains(SHARED_ENV_PAIRS[0]) {
            missing.push(format!(
                "{name} sets MXV_TEST_KEYCHAIN itself in place of GIT_ENV"
            ));
        }
    }
    missing.sort();
    assert!(
        missing.is_empty(),
        "each test file that runs mxv mounts support/git.rs, whose compile_error! \
         refuses a build without debug assertions, and gives each run GIT_ENV or \
         the ENV of support/fixture.rs, so that no run reads or deletes an item of \
         the login Keychain or waits for the machine's own deadband daemon:\n{}",
        missing.join("\n")
    );
}
