//! The `mxv` command, which creates, archives and restores task workspaces
//! that span several git repositories.
//!
//! The library holds the whole command, and the `mxv` binary calls [`run`].
//! It exports the parser, the tool record and the failure codes, so the
//! integration tests can pass them to crumbkit-test's checks beside the
//! built binary. It is not an API for other crates, so each public item is
//! hidden from the documentation and outside the semver promise.

mod admission;
mod archive;
mod caller;
mod calls;
mod clean;
mod cli;
mod clock;
mod codes;
mod command;
mod config;
mod definition;
mod endpoints;
mod environment;
mod exec;
mod failures;
mod formats;
mod grants;
mod misplaced;
mod mysql;
mod needed;
mod needs;
mod next;
mod own_apps;
mod postgres;
mod preflight;
mod processes;
mod proxy;
mod question;
mod reclaim;
mod repair;
mod rows;
mod run;
mod run_failures;
mod signals;
mod skills;
mod source;
mod sweep;
mod terminal;
#[cfg(test)]
mod testing;
#[cfg(test)]
mod tests;
mod together;
mod units;
mod verbs;

// mxv keeps saved secrets in the scratch directory that `MXV_TEST_KEYCHAIN`
// names only when it is built with debug assertions, as
// `Environment::read` checks. A unit test built without them would reach
// the person's login Keychain, so such a build does not compile.
#[cfg(all(test, not(debug_assertions)))]
compile_error!(
    "mxv's tests need debug assertions: without them mxv ignores MXV_TEST_KEYCHAIN \
     and its tests would read and delete items of the login Keychain. \
     Run the tests in a debug build, without --release."
);

use std::ffi::OsString;
use std::process::ExitCode;

use clap::CommandFactory as _;

#[doc(hidden)]
pub use crate::archive::{
    ARCHIVE_CHANGED, ARCHIVE_CHECKOUT_UNUSABLE, ARCHIVE_IN_USE, ARCHIVE_MIRROR_MISSING,
    ARCHIVE_NAME_TAKEN, ARCHIVE_NOT_FOUND, ARCHIVE_ORIGIN_REFUSED, ARCHIVE_PINS_GONE,
    ARCHIVE_RECORD_TOO_LARGE, ARCHIVE_RENAME_UNFINISHED, ARCHIVE_SOURCE_CHANGED,
    ARCHIVE_UNFINISHED, ARCHIVE_UNKEEPABLE, ARCHIVE_VOLUMES_IN_USE, ARCHIVE_WORKSPACE_REMOVED,
    RESTORE_BRANCH_MOVED, RESTORE_COMMIT_MISSING, RESTORE_HOST_HOOK_MISSING,
    RESTORE_IGNORED_DAMAGED, RESTORE_IGNORED_TAKEN, RESTORE_MIRROR_MISSING, RESTORE_NAME_TAKEN,
    RESTORE_NOT_FOUND, RESTORE_ROOT_FILE_CHANGED, RESTORE_UNFINISHED,
};
#[doc(hidden)]
pub use crate::cli::{Cli, TOOL};
use crate::cli::{
    CommandsCommand, CompletionCommand, FiguresCommand, PortsCommand, RunsCommand, SchemasCommand,
    SelfCommand, Verb,
};
#[doc(hidden)]
pub use crate::codes::{
    ARCHIVE_CODES, CODES, DEFINITION_CODES, EXEC_CODES, NEEDED_CODES, NEEDS_CODES, PROXY_CODES,
    RUN_CODES, SOURCE_CODES,
};
#[doc(hidden)]
pub use crate::definition::{
    DEFINITION_INCOMPLETE, DEFINITION_NO_ORIGIN, DEFINITION_NOT_A_CHECKOUT, DEFINITION_UNKNOWN_UNIT,
};
#[doc(hidden)]
pub use crate::environment::{Bases, Environment, VARIABLES, Variable};
#[doc(hidden)]
pub use crate::exec::{EXEC_SANDBOXED_TERMINAL, EXEC_UNSTARTABLE, PROCESS_NOT_RUNNING};
#[doc(hidden)]
pub use crate::failures::committed::NEW_NO_WORKSPACE_TABLE;
#[doc(hidden)]
pub use crate::failures::{
    BRANCH_EXISTS, BRANCH_INVALID, BRANCH_IS_DEFAULT, BRANCH_NOT_FOUND, BRANCH_SHARED_NAME,
    CHECKOUT_INCOMPLETE, CHECKOUT_INVALID_NAME, CHECKOUT_LOCKED, CHECKOUT_NAME_TAKEN,
    CHECKOUT_NOT_FOUND, CHECKOUT_RESUME_BLOCKED, CHECKOUT_STASHES, CHECKOUT_UNOWNED,
    CHECKOUT_UNPUSHED_COMMITS, CHECKOUT_UNREACHABLE_COMMITS, CONFIG_INVALID, CONFIG_NO_LIMIT,
    CONFIG_UNREADABLE, DIRECTORY_TAKEN, DOCKER_ADDRESS_POOLS_EXHAUSTED, DOCKER_COMPOSE_MISSING,
    DOCKER_FAILED, DOCKER_FOREIGN_OBJECT, DOCKER_NOT_FOUND, DOCKER_UNAVAILABLE,
    ENVIRONMENT_NO_DIRECTORY, ENVIRONMENT_RELATIVE_ROOT, FILE_UNWRITABLE, GIT_FAILED,
    GIT_NOT_FOUND, GIT_TIMED_OUT, GRANTS_BUSY, KEYCHAIN_REFUSED, MANIFEST_NEEDED,
    MANIFEST_UNTRUSTED, MIRROR_FETCH_FAILED, MIRROR_LOCKED, ORIGIN_NO_DEFAULT_BRANCH,
    ORIGIN_REFUSED, PATH_INACCESSIBLE, PHASE_FAILED, PORT_EXHAUSTED, PROCESS_TABLE_UNREADABLE,
    PROCESS_UNSTARTABLE, PROCESS_UNSUPPORTED_OS, PULL_REQUEST_NO_BRANCH, PULL_REQUEST_NOT_FOUND,
    PULL_REQUEST_SEVERAL_BRANCHES, RECORD_CORRUPT, RECORD_MISMATCHED, RECORD_NEWER,
    RECORD_UNREADABLE, REMOVE_IN_USE, REPAIR_CHANGED, REPAIR_NAMES_TAKEN, REPOSITORY_EMPTY_ORIGIN,
    REPOSITORY_NO_DEFAULT_BRANCH, REPOSITORY_NO_ORIGIN, REPOSITORY_NOT_FOUND,
    REPOSITORY_ORIGIN_REFUSED, RESTORE_CHANGED, RESTORE_STOPPED_HOLDS_OTHER_FILES,
    SSH_AUTHENTICATION_FAILED, SSH_HOST_KEY_CHANGED, SSH_HOST_KEY_UNVERIFIED, TEMPLATE_AMBIGUOUS,
    TEMPLATE_INVALID, WORKSPACE_ARCHIVE_UNFINISHED, WORKSPACE_BAD_NAME, WORKSPACE_BUSY,
    WORKSPACE_CHANGED, WORKSPACE_CREATING, WORKSPACE_DIRTY, WORKSPACE_EXISTS,
    WORKSPACE_HOST_MISMATCH, WORKSPACE_IGNORED_FILES, WORKSPACE_MISMATCHED_CHECKOUT,
    WORKSPACE_NOT_FOUND, WORKSPACE_OTHER_HOST, WORKSPACE_STATE_CHANGED,
    WORKSPACE_TRANSITION_REFUSED, WORKSPACE_WORKTREE_KIND, WORKSPACE_WRONG_LOCK,
};
#[doc(hidden)]
pub use crate::needed::NEEDS_UNREACHABLE;
pub use crate::needs::{NEEDS_NO_ORIGIN, NEEDS_NOT_A_CHECKOUT};
#[doc(hidden)]
pub use crate::own_apps::{
    KEEPER_WORDS, MYSQL_WORDS, OWN_APP_WORDS, POSTGRES_WORDS, PROVISION_WORDS, SERVICES_WORDS,
    is_keeper, is_mysql, is_postgres, is_provisioner, is_services, keep, mysql, postgres,
    provision, services,
};
#[doc(hidden)]
pub use crate::proxy::{
    PROXY_CADDY_MISSING, PROXY_CADDY_TOO_OLD, PROXY_CHECK_FAILED, PROXY_FORWARD_FAILED,
    PROXY_FORWARD_HELPER_MISSING, PROXY_FORWARD_NEEDS_PERSON, PROXY_FORWARD_UNSUPPORTED,
    PROXY_LOAD_FAILED, PROXY_PORT_DENIED, PROXY_PORT_HELD, PROXY_SOCKET_PATH_TOO_LONG,
    PROXY_START_FAILED, PROXY_TRUST_FAILED, PROXY_TRUST_NEEDS_PERSON,
};
#[doc(hidden)]
pub use crate::run_failures::{
    BUILD_FAILED, BUILD_TIMED_OUT, BUILD_UNSTARTABLE, MANIFEST_INVALID, MANIFEST_NAME_CLASH,
    MANIFEST_NEWER, MANIFEST_NO_CHECKOUT, MANIFEST_NOT_FOUND, MANIFEST_PROVIDED_UNKNOWN,
    MANIFEST_RESERVED, MANIFEST_STARMAP_FILE, MANIFEST_STARMAP_INVALID, MANIFEST_UNIT_NAME,
    MANIFEST_UNKNOWN_KEY, MANIFEST_UNREADABLE, MANIFEST_UNRUNNABLE, MYSQL_DATA_UNREADABLE,
    MYSQL_SOCKET_PATH, PERMISSIONS_NOT_GRANTED, PLAN_CHECK, PORT_NOT_FOUND, PORT_TAKEN,
    POSTGRES_CLUSTER_UNREADABLE, POSTGRES_CLUSTER_VERSION, PROCESS_DETACHED_LISTENER,
    PROCESS_EXITED, PROCESS_FOREIGN_LISTENER, PROCESS_NOT_FOUND, PROCESS_NOT_READY,
    PROCESS_STILL_NEEDED, PROCESS_UNSTOPPABLE, SECRET_NOT_GRANTED, SECRET_SET_IN_MANIFEST,
    SECRET_UNAVAILABLE, SERVICE_BINARY_MISSING, SERVICE_BINARY_TOO_OLD,
    SERVICE_BINARY_WRONG_SERVER, SERVICE_EXTENSION_MISSING, SERVICE_SANDBOX_UNAVAILABLE,
    TASK_AMBIGUOUS, TASK_UNKNOWN, VOLUME_RENAMED, WORKSPACE_NOT_CURRENT, WORKSPACE_RUNNING,
    WORKSPACE_VOLUMES,
};
#[doc(hidden)]
pub use crate::signals::start_usage_log;
#[doc(hidden)]
pub use crate::source::{
    REPOSITORY_INSIDE_CHECKOUT, REPOSITORY_INSIDE_STATE, REPOSITORY_OUTER_UNKNOWN,
    REPOSITORY_REPLACED,
};
#[cfg(test)]
pub(crate) use crate::terminal::answered;
pub(crate) use crate::terminal::{
    ask, mirror_wait_notice, notice, person_can_answer, progress, say, screen, stderr_writer,
    stdin_is_terminal, stdout_is_terminal, warn,
};
#[doc(hidden)]
pub use crate::verbs::password_note;

/// The hidden alias of `mxv list`, which mxv runs as `list` with a note that
/// names `list`.
const LIST_ALIAS: &str = "ls";

/// Returns the command word of `args`, the whole command line: the first
/// argument after the program's name that is neither a flag nor the value
/// of `--fields`, the one global flag that takes a value.
fn command_word(args: &[OsString]) -> Option<&str> {
    let mut words = args.iter().skip(1).filter_map(|arg| arg.to_str());
    while let Some(word) = words.next() {
        if word == "--fields" {
            words.next();
        } else if word == "--" || !word.starts_with('-') {
            return (word != "--").then_some(word);
        }
    }
    None
}

/// Parses `args`, runs the command with the variables of `environment` and
/// returns the process's exit code. The first argument is the program's
/// name.
///
/// `crumbkit::parse_from` prints help or a refused command line and returns
/// the exit code. `crumbkit::finish` prints the result or the failure in
/// the format that the output flags choose, and returns the exit code.
#[doc(hidden)]
#[must_use = "the exit code is the result of the command"]
pub fn run<I, T>(args: I, environment: &Environment) -> ExitCode
where
    I: IntoIterator<Item = T>,
    T: Into<OsString> + Clone,
{
    let args: Vec<OsString> = args.into_iter().map(Into::into).collect();
    let word = command_word(&args).map(ToOwned::to_owned);
    let default_rows = verbs::default_rows(&args);
    misplaced::remember(environment);
    let (cli, mut output) = match crumbkit::parse_from::<Cli>(&TOOL, args) {
        Ok(parsed) => parsed,
        Err(stop) => return stop.exit_code(),
    };
    // The default text is what no flag and no `--json` replaces.
    let default_rows = default_rows.filter(|_| !output.is_json());
    let text = default_rows.is_some();
    if matches!(cli.verb, Verb::List(_)) && word.as_deref() == Some(LIST_ALIAS) {
        say(&[format!("note: mxv {LIST_ALIAS} runs mxv list")]);
    }
    // The steps of a failure repeat the command only as its caller can.
    let caller = caller::Caller::new(&cli.verb, output.is_dry_run(), environment);
    match cli.verb {
        Verb::New(args) => sweep::new(output, environment, &args, &caller),
        Verb::Sweep(args) => sweep::run(output, environment, &args, &caller),
        Verb::Add(args) if args.needed => needed::finish(output, environment, &args),
        Verb::Add(args) => {
            let result = verbs::add(&output, environment, &args);
            crumbkit::finish(output, verbs::ADD, result)
        }
        Verb::List(args) => verbs::finish_list(output, environment, &args, default_rows),
        Verb::Show(args) => crumbkit::finish(output, verbs::SHOW, verbs::show(environment, &args)),
        Verb::Cd(args) => crumbkit::finish(output, verbs::CD, verbs::cd(environment, &args)),
        Verb::Needs(args) => needs::finish(output, environment, &args),
        Verb::Definition(args) => definition::finish(output, environment, &args),
        Verb::Preflight(args) => {
            let mut output = output;
            let result = preflight::preflight(&mut output, environment, &args);
            crumbkit::finish(output, preflight::PREFLIGHT, result)
        }
        // `remove` reads `--dry-run` and asks for confirmation through
        // `&mut output`, so it runs before `finish`.
        Verb::Remove(args) => proxy::serving(
            output,
            |output, served| caller.told(verbs::remove(output, environment, &args, served)),
            |output, result| crumbkit::finish(output, verbs::REMOVE, result),
        ),
        // `clean` reads `--dry-run` and asks for confirmation through
        // `&mut output`, so it runs before `finish`.
        // `clean` and `reclaim` archive workspaces, so the proxy loses
        // their routes, and they read `--dry-run` through `&mut output`, so
        // they run before `finish`.
        Verb::Clean(args) => proxy::serving(
            output,
            |output, served| caller.told(clean::clean(output, environment, &args, &caller, served)),
            |output, result| crumbkit::finish(output, clean::CLEAN, result),
        ),
        Verb::Reclaim(args) => proxy::serving(
            output,
            |output, served| {
                caller.told(reclaim::reclaim(
                    output,
                    environment,
                    &args,
                    &caller,
                    served,
                ))
            },
            |output, result| crumbkit::finish(output, reclaim::RECLAIM, result),
        ),
        Verb::Grant(args) => grants::finish_grant(output, environment, &args, &caller),
        Verb::Revoke(args) => grants::finish_revoke(output, environment, &args),
        Verb::Pin(args) => {
            let result = reclaim::pin(environment, &args, true);
            crumbkit::finish(output, reclaim::PIN, result)
        }
        Verb::Unpin(args) => {
            let result = reclaim::pin(environment, &args, false);
            crumbkit::finish(output, reclaim::UNPIN, result)
        }
        // `up` and `restart` ask for wider permissions through `&mut output`,
        // so each runs before `finish`.
        Verb::Up(args) => proxy::serving(
            output,
            |output, served| caller.told(processes::up(output, environment, &args, served, text)),
            |output, result| processes::finish_interruptible(output, processes::UP, result),
        ),
        Verb::Down(args) => proxy::serving(
            output,
            |_, served| caller.told(processes::down(environment, &args, served)),
            |output, result| crumbkit::finish(output, processes::DOWN, result),
        ),
        Verb::Restart(args) => proxy::serving(
            output,
            |output, served| {
                caller.told(processes::restart(output, environment, &args, served, text))
            },
            |output, result| processes::finish_interruptible(output, processes::RESTART, result),
        ),
        Verb::Status(args) => processes::finish_status(output, environment, &args, text),
        // `logs` prints a stream, so it opens the stream from `output`
        // itself.
        Verb::Logs(args) => processes::logs(output, environment, &args),
        // `exec` hands the terminal to the command and exits with its exit
        // code, so it prints no document.
        Verb::Exec(args) => exec::exec(output, environment, &args),
        // `run` hands the terminal to a task and exits with its exit code,
        // or prints the list of tasks, so it finishes the output itself.
        Verb::Run(args) => run::run(output, environment, &args),
        Verb::Ports {
            command: PortsCommand::Reset(args),
        } => proxy::serving(
            output,
            |_, served| processes::ports_reset(environment, &args, served),
            |output, result| crumbkit::finish(output, processes::PORTS_RESET, result),
        ),
        Verb::Proxy { command } => proxy::run(output, environment, command, &caller),
        // `archive` and `restore` read `--dry-run` and ask for confirmation
        // through `&mut output`, so each runs before `finish`.
        Verb::Archive(args) => proxy::serving(
            output,
            |output, served| caller.told(archive::archive(output, environment, &args, served)),
            |output, result| crumbkit::finish(output, archive::ARCHIVE, result),
        ),
        Verb::Restore(args) => proxy::serving(
            output,
            |output, served| caller.told(archive::restore(output, environment, &args, served)),
            |output, result| crumbkit::finish(output, archive::RESTORE, result),
        ),
        // `repair` reads `--dry-run` and asks for confirmation through
        // `&mut output`, so it runs before `finish`.
        Verb::Repair(args) => {
            let result = caller.told(repair::repair(&mut output, environment, &args));
            crumbkit::finish(output, repair::REPAIR, result)
        }
        // crumbkit's own commands read the command tree through
        // `&mut output`, so each runs before `finish` takes `output`.
        Verb::Commands {
            command: CommandsCommand::List(args),
        } => {
            let result = crumbkit::commands::list(&mut output, &TOOL, &args);
            crumbkit::finish(output, crumbkit::commands::COMMANDS_LIST, result)
        }
        Verb::Schemas { command } => match command {
            SchemasCommand::List(args) => {
                let result = crumbkit::schemas::list(&mut output, &TOOL, &args);
                crumbkit::finish(output, crumbkit::schemas::SCHEMAS_LIST, result)
            }
            SchemasCommand::Show(args) => {
                let result = crumbkit::schemas::show(&mut output, &TOOL, &args);
                crumbkit::finish(output, crumbkit::schemas::SCHEMAS_SHOW, result)
            }
        },
        Verb::SelfCommand { command } => self_command(output, command),
        Verb::Skills { command } => crumbkit_skills::run(output, &skills::SKILLS, command),
        Verb::Completion { command } => match command {
            CompletionCommand::Install(args) => {
                let result = crumbkit::completion::install(Cli::command, &args);
                crumbkit::finish(output, crumbkit::completion::COMPLETION_INSTALL, result)
            }
            CompletionCommand::Check(args) => {
                let result = crumbkit::completion::check(Cli::command, &args);
                crumbkit::finish(output, crumbkit::completion::COMPLETION_CHECK, result)
            }
            CompletionCommand::Print(args) => {
                let result = crumbkit::completion::print(Cli::command, &args);
                crumbkit::finish(output, crumbkit::completion::COMPLETION_PRINT, result)
            }
        },
    }
}

/// Runs one of mxv's `self` commands, which read mxv's usage log through
/// crumbkit-usage, and returns the process's exit code.
fn self_command(mut output: crumbkit::Run, command: SelfCommand) -> ExitCode {
    match command {
        SelfCommand::Usage(args) => {
            let result =
                Ok::<_, crumbkit::Error>(crumbkit_usage::findings(&mut output, &TOOL, &args));
            crumbkit::finish(output, crumbkit_usage::SELF_USAGE, result)
        }
        SelfCommand::Figures {
            command: FiguresCommand::List(args),
        } => {
            let result =
                Ok::<_, crumbkit::Error>(crumbkit_usage::figures(&mut output, &TOOL, &args));
            crumbkit::finish(output, crumbkit_usage::SELF_FIGURES_LIST, result)
        }
        SelfCommand::Runs {
            command: RunsCommand::List(args),
        } => {
            let result = Ok::<_, crumbkit::Error>(crumbkit_usage::runs(&mut output, &TOOL, &args));
            crumbkit::finish(output, crumbkit_usage::SELF_RUNS_LIST, result)
        }
        SelfCommand::Runs {
            command: RunsCommand::Export(args),
        } => crumbkit_usage::export(output, &args),
    }
}
