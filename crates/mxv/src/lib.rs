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
mod command;
mod config;
mod definition;
mod endpoints;
mod environment;
mod exec;
mod failures;
mod formats;
mod grants;
mod mysql;
mod needed;
mod needs;
mod next;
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
mod sweep;
#[cfg(test)]
mod testing;
#[cfg(test)]
mod tests;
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
use crumbkit::Code;

#[doc(hidden)]
pub use crate::archive::{
    ARCHIVE_CHANGED, ARCHIVE_CHECKOUT_UNUSABLE, ARCHIVE_IN_USE, ARCHIVE_MANIFEST_DISPOSABLE,
    ARCHIVE_MIRROR_MISSING, ARCHIVE_NAME_TAKEN, ARCHIVE_NOT_FOUND, ARCHIVE_ORIGIN_REFUSED,
    ARCHIVE_PINS_GONE, ARCHIVE_RECORD_TOO_LARGE, ARCHIVE_RENAME_UNFINISHED, ARCHIVE_SOURCE_CHANGED,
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
pub use crate::definition::{
    DEFINITION_INCOMPLETE, DEFINITION_NO_ORIGIN, DEFINITION_NOT_A_CHECKOUT, DEFINITION_UNKNOWN_UNIT,
};
#[doc(hidden)]
pub use crate::environment::{Bases, Environment, VARIABLES, Variable};
#[doc(hidden)]
pub use crate::exec::{EXEC_SANDBOXED_TERMINAL, EXEC_UNSTARTABLE, PROCESS_NOT_RUNNING};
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
    SERVICE_BINARY_WRONG_SERVER, SERVICE_EXTENSION_MISSING, TASK_AMBIGUOUS, TASK_UNKNOWN,
    VOLUME_RENAMED, WORKSPACE_NOT_CURRENT, WORKSPACE_RUNNING, WORKSPACE_VOLUMES,
};
#[doc(hidden)]
pub use crate::signals::start_usage_log;
#[doc(hidden)]
pub use crate::verbs::password_note;

/// Every failure code of `mxv archive`, `mxv restore` and `mxv remove
/// --archived`, which the tests pass to crumbkit-test's codes, recovery and
/// twin checks beside [`CODES`].
#[doc(hidden)]
pub const ARCHIVE_CODES: &[Code<'static>] = archive::ArchiveFailure::CODES;

/// Every failure code of the workspace verbs, which the tests pass to
/// crumbkit-test's codes, recovery and twin checks.
#[doc(hidden)]
pub const CODES: &[Code<'static>] = failures::CODES;

/// Every failure code that only `mxv needs` has, which the tests pass to
/// crumbkit-test's codes, recovery and twin checks beside [`CODES`].
#[doc(hidden)]
pub const NEEDS_CODES: &[Code<'static>] = needs::NeedsFailure::CODES;

/// Every failure code that only `mxv add --needed` has, which the tests
/// pass to crumbkit-test's codes, recovery and twin checks beside [`CODES`].
#[doc(hidden)]
pub const NEEDED_CODES: &[Code<'static>] = &[NEEDS_UNREACHABLE];

/// Every failure code of the `mxv proxy` commands and of the warnings that
/// the lifecycle verbs print, which the tests pass to crumbkit-test's
/// codes, recovery and twin checks beside [`CODES`].
#[doc(hidden)]
pub const PROXY_CODES: &[Code<'static>] = proxy::CODES;

/// Every failure code that only `mxv definition` has, which the tests pass
/// to crumbkit-test's codes, recovery and twin checks beside [`CODES`].
#[doc(hidden)]
pub const DEFINITION_CODES: &[Code<'static>] = definition::DefinitionFailure::CODES;

/// Every failure code of the process verbs, which the tests pass to
/// crumbkit-test's codes, recovery and twin checks beside [`CODES`].
#[doc(hidden)]
pub const RUN_CODES: &[Code<'static>] = run_failures::CODES;

/// Every failure code of the failures that only `mxv exec` has, and the
/// usage code of its refusal of `--json`, which the tests can pass to
/// crumbkit-test's codes, recovery and twin checks beside [`RUN_CODES`].
#[doc(hidden)]
pub const EXEC_CODES: &[Code<'static>] = exec::ExecFailure::CODES;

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
    let (cli, mut output) = match crumbkit::parse_from::<Cli>(&TOOL, args) {
        Ok(parsed) => parsed,
        Err(stop) => return stop.exit_code(),
    };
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
        Verb::List(args) => crumbkit::finish(output, verbs::LIST, verbs::list(environment, &args)),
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
            |output, served| caller.told(processes::up(output, environment, &args, served)),
            |output, result| processes::finish_interruptible(output, processes::UP, result),
        ),
        Verb::Down(args) => proxy::serving(
            output,
            |_, served| caller.told(processes::down(environment, &args, served)),
            |output, result| crumbkit::finish(output, processes::DOWN, result),
        ),
        Verb::Restart(args) => proxy::serving(
            output,
            |output, served| caller.told(processes::restart(output, environment, &args, served)),
            |output, result| processes::finish_interruptible(output, processes::RESTART, result),
        ),
        Verb::Status(args) => {
            let result = processes::status(environment, &args);
            crumbkit::finish(output, processes::STATUS, result)
        }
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

/// The words that follow the program on the command line of phase's
/// keeper, which `run` never sees: `mxv phase keep ...`. The command is
/// hidden from help, because only phase starts it.
#[doc(hidden)]
pub const KEEPER_WORDS: [&str; 2] = ["phase", "keep"];

/// Reports whether `args`, the whole command line, starts phase's keeper.
#[doc(hidden)]
#[must_use]
pub fn is_keeper(args: &[OsString]) -> bool {
    starts_with_words(args, &KEEPER_WORDS)
}

/// Reports whether the items of `args`, the whole command line, that
/// follow the program are `words`, in order. Items after `words` may be
/// anything.
fn starts_with_words(args: &[OsString], words: &[&str]) -> bool {
    args.get(1..=words.len())
        .is_some_and(|given| given.iter().zip(words).all(|(arg, word)| arg == word))
}

/// The word that follows the program on the command line of each of mxv's
/// own apps, `mxv-provision` and `mxv-services`. The plan adds the app's
/// own word, `provision` or `services`, and its arguments.
#[doc(hidden)]
pub const OWN_APP_WORDS: [&str; 1] = ["phase"];

/// The words that follow the program on the command line of the app
/// `mxv-provision`, which creates the resources of a workspace's services:
/// `mxv phase provision <spec>`. The command is hidden from help, because
/// only phase starts it, as a oneshot of the workspace's plan.
#[doc(hidden)]
pub const PROVISION_WORDS: [&str; 2] = ["phase", "provision"];

/// How long the provisioning retries a backend that is still starting.
/// phase stops the oneshot at its own timeout first.
const PROVISION_DEADLINE: std::time::Duration = std::time::Duration::from_secs(110);

/// Reports whether `args`, the whole command line, starts the
/// provisioning of a workspace's services.
#[doc(hidden)]
#[must_use]
pub fn is_provisioner(args: &[OsString]) -> bool {
    starts_with_words(args, &PROVISION_WORDS)
}

/// Creates the resources of the spec that follows `mxv phase provision`,
/// writes one line for each resource to standard output, which phase
/// keeps in the app's log, and returns 0 once every resource exists. It
/// writes the failure to standard error and returns 1 otherwise. It reads
/// only the workspace's secret from `vars`, which the postgres services'
/// passwords derive from.
#[doc(hidden)]
#[must_use = "the exit code is the result of the provisioning"]
pub fn provision(args: &[OsString], vars: &[(OsString, OsString)]) -> ExitCode {
    use std::io::Write as _;
    #[expect(
        clippy::disallowed_methods,
        reason = "crates/mxv/src/lib.rs owns standard output, and the provisioning writes its log there"
    )]
    let mut stdout = std::io::stdout().lock();
    #[expect(
        clippy::disallowed_methods,
        reason = "crates/mxv/src/lib.rs owns standard error, and the provisioning writes its failure there"
    )]
    let mut stderr = std::io::stderr();
    let words = args.get(1 + PROVISION_WORDS.len()..).unwrap_or_default();
    let result = match words {
        [spec] => multiverse::ProvisionSpec::parse(&spec.to_string_lossy()).and_then(|spec| {
            let secret = vars
                .iter()
                .find(|(name, _)| name == multiverse::SERVICES_SECRET_VARIABLE)
                .and_then(|(_, value)| {
                    multiverse::ServiceSecret::from_hex(&value.to_string_lossy())
                });
            let deadline = clock::now() + PROVISION_DEADLINE;
            multiverse::provision(&spec, secret.as_ref(), deadline, &mut |line| {
                drop(writeln!(stdout, "mxv-provision: {line}"))
            })
        }),
        _ => {
            drop(writeln!(
                stderr,
                "mxv-provision: the command takes one argument, the spec of the resources"
            ));
            return ExitCode::FAILURE;
        }
    };
    match result {
        Ok(()) => {
            drop(writeln!(stdout, "mxv-provision: every resource exists"));
            ExitCode::SUCCESS
        }
        Err(error) => {
            drop(writeln!(stderr, "mxv-provision: {error}"));
            ExitCode::FAILURE
        }
    }
}

/// The words that follow the program on the command line of the app
/// `mxv-services`, which serves the local AWS services of a workspace in
/// memory: `mxv phase services <kind>=<port>...`. The command is hidden
/// from help, because only phase starts it, as a host app of the
/// workspace's plan.
#[doc(hidden)]
pub const SERVICES_WORDS: [&str; 2] = ["phase", "services"];

/// Reports whether `args`, the whole command line, starts the app
/// `mxv-services`.
#[doc(hidden)]
#[must_use]
pub fn is_services(args: &[OsString]) -> bool {
    starts_with_words(args, &SERVICES_WORDS)
}

/// Serves the listeners that follow `mxv phase services` until TERM or
/// INT arrives. It writes the address of each listener and then
/// `mxv-services ready` to standard output, which phase keeps in the app's
/// log and whose last line the app's readiness check waits for. It writes
/// a failure to standard error and returns 1. It reads no environment
/// variable.
#[doc(hidden)]
#[must_use = "the exit code is the result of serving"]
pub fn services(args: &[OsString]) -> ExitCode {
    use std::io::Write as _;
    #[expect(
        clippy::disallowed_methods,
        reason = "crates/mxv/src/lib.rs owns standard output, and mxv-services writes its log there"
    )]
    let mut stdout = std::io::stdout().lock();
    #[expect(
        clippy::disallowed_methods,
        reason = "crates/mxv/src/lib.rs owns standard error, and mxv-services writes its failure there"
    )]
    let mut stderr = std::io::stderr();
    let words = args.get(1 + SERVICES_WORDS.len()..).unwrap_or_default();
    let result = services::parse(words)
        .map_err(|error| error.to_string())
        .and_then(|listeners| {
            services::serve(
                &listeners,
                |bound| {
                    for listener in bound {
                        drop(writeln!(
                            stdout,
                            "mxv-services: {} listens on http://{}",
                            listener.kind, listener.address
                        ));
                    }
                    drop(writeln!(stdout, "{SERVICES_READY}"));
                },
                services::signals,
            )
            .map_err(|error| error.to_string())
        });
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            drop(writeln!(stderr, "mxv-services: {error}"));
            ExitCode::FAILURE
        }
    }
}

/// The words that follow the program on the command line of the app
/// `mxv-postgres`, which runs a workspace's PostgreSQL cluster:
/// `mxv phase postgres <postgres> <service data> <port> <major>`. The
/// command is hidden from help, because only phase starts it.
#[doc(hidden)]
pub const POSTGRES_WORDS: [&str; 2] = ["phase", "postgres"];

/// Reports whether `args`, the whole command line, starts the app
/// `mxv-postgres`.
#[doc(hidden)]
#[must_use]
pub fn is_postgres(args: &[OsString]) -> bool {
    starts_with_words(args, &POSTGRES_WORDS)
}

/// Prepares the cluster that follows `mxv phase postgres` and becomes the
/// host's `postgres`. It returns only when it fails, after writing the
/// failure's code and message to standard error, which phase keeps in the
/// app's log. It reads only the superuser's password from `vars`.
#[doc(hidden)]
#[must_use = "the exit code is the result of the start"]
pub fn postgres(args: &[OsString], vars: &[(OsString, OsString)]) -> ExitCode {
    use std::io::Write as _;
    let words = args.get(1 + POSTGRES_WORDS.len()..).unwrap_or_default();
    let failure = postgres::start(words, vars);
    #[expect(
        clippy::disallowed_methods,
        reason = "crates/mxv/src/lib.rs owns standard error, and mxv-postgres writes its failure there"
    )]
    let mut stderr = std::io::stderr();
    drop(writeln!(
        stderr,
        "mxv-postgres: {}: {}",
        failure.code, failure.message
    ));
    ExitCode::FAILURE
}

/// The words that follow the program on the command line of the app
/// `mxv-mysql`, which runs a workspace's MySQL server:
/// `mxv phase mysql <mysqld> <service data> <port>`. The command is hidden
/// from help, because only phase starts it.
#[doc(hidden)]
pub const MYSQL_WORDS: [&str; 2] = ["phase", "mysql"];

/// Reports whether `args`, the whole command line, starts the app
/// `mxv-mysql`.
#[doc(hidden)]
#[must_use]
pub fn is_mysql(args: &[OsString]) -> bool {
    starts_with_words(args, &MYSQL_WORDS)
}

/// Prepares the server that follows `mxv phase mysql` and becomes the
/// host's `mysqld`. It returns only when it fails, after writing the
/// failure's code and message to standard error, which phase keeps in the
/// app's log. It reads only the admin's password from `vars`.
#[doc(hidden)]
#[must_use = "the exit code is the result of the start"]
pub fn mysql(args: &[OsString], vars: &[(OsString, OsString)]) -> ExitCode {
    use std::io::Write as _;
    let words = args.get(1 + MYSQL_WORDS.len()..).unwrap_or_default();
    let failure = mysql::start(words, vars);
    #[expect(
        clippy::disallowed_methods,
        reason = "crates/mxv/src/lib.rs owns standard error, and mxv-mysql writes its failure there"
    )]
    let mut stderr = std::io::stderr();
    drop(writeln!(
        stderr,
        "mxv-mysql: {}: {}",
        failure.code, failure.message
    ));
    ExitCode::FAILURE
}

/// The line that `mxv-services` writes once every listener is bound.
const SERVICES_READY: &str = multiverse::SERVICES_READY;

/// The environment source of a keeper, which mxv's plans never ask for:
/// no process of an mxv plan restarts, and the proxy's Caddy restarts with
/// the environment it started with, so no keeper resolves a fresh one.
struct NoFreshEnvironment;

impl multiverse::phase::EnvironmentSource for NoFreshEnvironment {
    fn resolve(
        &self,
        app: &multiverse::phase::AppName,
        process: &multiverse::phase::ProcessName,
        _deadline: std::time::Instant,
    ) -> Result<Box<dyn multiverse::phase::AppliedEnvironment>, multiverse::phase::EnvironmentError>
    {
        Err(multiverse::phase::EnvironmentError::new(
            format!("{app}/{process}"),
            "mxv".to_owned(),
            "mxv restarts no process with a fresh environment, so its keeper resolves none".into(),
        ))
    }
}

/// Runs phase's keeper with the arguments after `mxv phase keep` and the
/// environment `vars` that `main` read, and returns its exit status. The
/// keeper reads its specification from standard input and writes its
/// handshake to standard output. When the arguments start with
/// `--sandboxed`, it runs phase's launcher instead, which applies a
/// sandboxed app's sandbox and replaces this process with the app.
#[doc(hidden)]
#[must_use = "the exit code is the result of the keeper"]
pub fn keep(args: Vec<OsString>, vars: Vec<(OsString, OsString)>) -> ExitCode {
    use multiverse::phase::keeper::{KeeperArgs, KeeperEnvironment, KeeperExit, launch, run};
    let rest: Vec<OsString> = args.into_iter().skip(1 + KEEPER_WORDS.len()).collect();
    // A keeper starts a sandboxed app through `mxv phase keep --sandboxed`,
    // which applies the sandbox and becomes the app. It reads nothing else.
    if let Some(code) = launch(&rest) {
        return code;
    }
    let environment = KeeperEnvironment::from_vars(vars);
    let Ok(parsed) = KeeperArgs::parse(rest) else {
        return KeeperExit::BadInput.into();
    };
    #[expect(
        clippy::disallowed_methods,
        reason = "crates/mxv/src/lib.rs owns standard input, and phase's keeper reads its specification there"
    )]
    let input = std::io::stdin().lock();
    #[expect(
        clippy::disallowed_methods,
        reason = "crates/mxv/src/lib.rs owns standard output, and phase's keeper writes its handshake there"
    )]
    let output = std::io::stdout().lock();
    run(&parsed, environment, &NoFreshEnvironment, input, output).into()
}

/// Reports whether mxv's standard input is a terminal, which `mxv exec`
/// passes to phase so a container's command gets a terminal of its own.
pub(crate) fn stdin_is_terminal() -> bool {
    use std::io::IsTerminal as _;
    #[expect(
        clippy::disallowed_methods,
        reason = "crates/mxv/src/lib.rs owns standard input, and `mxv exec` asks only whether it is a terminal"
    )]
    let stdin = std::io::stdin();
    stdin.is_terminal()
}

/// Reports whether mxv's standard output is a terminal, which `mxv exec`
/// checks with standard input before it gives a container's command a
/// terminal.
pub(crate) fn stdout_is_terminal() -> bool {
    use std::io::IsTerminal as _;
    #[expect(
        clippy::disallowed_methods,
        reason = "crates/mxv/src/lib.rs owns standard output, and `mxv exec` asks only whether it is a terminal"
    )]
    let stdout = std::io::stdout();
    stdout.is_terminal()
}

/// Reports whether a person can answer a question: mxv's standard input
/// and standard error are both terminals, and crumbkit detects no coding
/// agent. It asks crumbkit about an agent only when both are terminals.
/// `mxv up`, `restart`, `grant`, `preflight` and `proxy install` and
/// `trust` ask only then.
pub(crate) fn person_can_answer() -> bool {
    use std::io::IsTerminal as _;
    #[expect(
        clippy::disallowed_methods,
        reason = "crates/mxv/src/lib.rs owns standard error, and `mxv up` asks only whether it is a terminal"
    )]
    let stderr = std::io::stderr();
    stdin_is_terminal() && stderr.is_terminal() && crumbkit::agent::detect().is_none()
}

/// Returns the size of the terminal that a question prints at, which is mxv's
/// standard error.
pub(crate) fn screen() -> question::ending::Screen {
    #[expect(
        clippy::disallowed_methods,
        reason = "crates/mxv/src/lib.rs owns standard error, and a question asks only how large it is"
    )]
    let stderr = std::io::stderr();
    let size = rustix::termios::tcgetwinsize(&stderr).ok();
    question::ending::Screen::of(size.map(|size| (size.ws_col, size.ws_row)))
}

/// Asks `question` on standard error and reads the answer from standard
/// input, as [`ask_to`] does. Call it only when [`person_can_answer`] is
/// true and `output` has no `--no-input`.
pub(crate) fn ask(output: &mut crumbkit::Run, question: &str) -> bool {
    let mut sink =
        crumbkit::Sink::with_input(std::io::sink(), stderr_writer(), stdin_reader(), true);
    ask_to(output, &mut sink, question)
}

/// Asks `question` through `sink` with crumbkit's `Run::confirm_lines_to`,
/// which adds ` [y/N] ` and reads one line, and reports whether the answer was
/// `y` or `yes`. Every failure of the question is no, and so is a dry run,
/// which reads no input.
pub(crate) fn ask_to<O, E, I>(
    output: &mut crumbkit::Run,
    sink: &mut crumbkit::Sink<O, E, I>,
    question: &str,
) -> bool
where
    O: std::io::Write,
    E: std::io::Write,
    I: std::io::BufRead,
{
    let question = question::lines(question);
    #[expect(
        clippy::disallowed_methods,
        reason = "ask_to asks the questions that no flag answers, and escapes each"
    )]
    let mut answer = |output: &mut crumbkit::Run| {
        output.confirm_lines_to(sink, crumbkit::Yes::default(), question.clone())
    };
    !output.is_dry_run() && answer(output).is_ok()
}

/// Returns a reader of mxv's standard input, where a person answers the
/// question of `mxv up` about wider permissions.
pub(crate) fn stdin_reader() -> std::io::StdinLock<'static> {
    #[expect(
        clippy::disallowed_methods,
        reason = "crates/mxv/src/lib.rs owns standard input, where a person answers the question of `mxv up`"
    )]
    let stdin = std::io::stdin();
    stdin.lock()
}

/// Returns a writer to mxv's standard error, which receives a build's
/// output from the pipe that the build writes to.
pub(crate) fn stderr_writer() -> Box<dyn std::io::Write + Send> {
    #[expect(
        clippy::disallowed_methods,
        reason = "crates/mxv/src/lib.rs owns standard error, and a build's output goes there beside the command's result"
    )]
    let stderr = std::io::stderr();
    Box::new(stderr)
}

/// Prints `line` on standard error: what deadband wrote about a wait for a
/// place, or what mxv does about a task's services before it runs the task.
pub(crate) fn notice(line: &str) {
    use std::io::Write as _;
    #[expect(
        clippy::disallowed_methods,
        reason = "crates/mxv/src/lib.rs owns standard error, and this line goes there beside the command's result"
    )]
    let mut stderr = std::io::stderr();
    // A line that cannot be written changes nothing the command does, so
    // its failure is ignored.
    drop(writeln!(stderr, "mxv: {line}."));
}

/// Prints each of `lines` on standard error as it is, for a command whose
/// notes carry their own words and punctuation.
pub(crate) fn say(lines: &[String]) {
    use std::io::Write as _;
    #[expect(
        clippy::disallowed_methods,
        reason = "crates/mxv/src/lib.rs owns standard error, and a lifecycle verb says what the proxy serves there beside its result"
    )]
    let mut stderr = std::io::stderr();
    for line in lines {
        // A line that cannot be written changes nothing the command does,
        // so its failure is ignored.
        drop(writeln!(stderr, "{line}"));
    }
}

/// Prints each of `warnings` on standard error as a line of its own, for
/// a command such as `mxv up` whose result has no field for them.
pub(crate) fn warn(warnings: &[String]) {
    use std::io::Write as _;
    if warnings.is_empty() {
        return;
    }
    #[expect(
        clippy::disallowed_methods,
        reason = "crates/mxv/src/lib.rs owns standard error, and a warning goes there beside the command's result"
    )]
    let mut stderr = std::io::stderr();
    for warning in warnings {
        // A warning that cannot be written changes nothing the command
        // does, so its failure is ignored. A warning names files and
        // branches that a repository chose, so it prints escaped.
        drop(writeln!(stderr, "{}", warning_line(warning)));
    }
}

/// Returns the line of standard error that prints `warning`, with each
/// control and format character of it escaped.
fn warning_line(warning: &str) -> String {
    format!("warning: {}.", multiverse::printable(warning))
}

/// Tells the person at a terminal that `mxv new` waits up to `wait` for
/// another mxv command to release the lock of `mirror`. `mxv new` passes
/// it to the library only when crumbkit's `Output::progress_allowed` is
/// true, so a pipe, a file and `--json` receive no progress line.
pub(crate) fn mirror_wait_notice(mirror: &std::path::Path, wait: std::time::Duration) {
    use std::io::Write as _;
    #[expect(
        clippy::disallowed_methods,
        reason = "crates/mxv/src/lib.rs owns standard error, and this progress line is drawn only when crumbkit allows progress"
    )]
    let mut stderr = std::io::stderr();
    // A progress line that cannot be written changes nothing the command
    // does, so its failure is ignored.
    drop(writeln!(
        stderr,
        "mxv is waiting up to {} seconds for another mxv command to finish with the mirror {}.",
        wait.as_secs(),
        crate::question::seen(mirror)
    ));
}
