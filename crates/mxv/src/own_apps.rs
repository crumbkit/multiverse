//! The hidden commands that phase starts as mxv's own processes: phase's
//! keeper, the provisioning of a workspace's services, the local AWS
//! services, and the start of the host's `postgres` and `mysqld`.
//!
//! `main` recognises each one by its words before it starts the usage log,
//! and passes on the command line and the variables that it read. This
//! module owns the standard streams of these processes (BASE-5).

use std::ffi::OsString;
use std::process::ExitCode;

use crate::clock;
// `{self}` imports the module alone, because the crate root also exports a
// function of its name.
use crate::mysql::{self};
use crate::postgres::{self};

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
        reason = "crates/mxv/src/own_apps.rs owns standard output, and the provisioning writes its log there"
    )]
    let mut stdout = std::io::stdout().lock();
    #[expect(
        clippy::disallowed_methods,
        reason = "crates/mxv/src/own_apps.rs owns standard error, and the provisioning writes its failure there"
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
        reason = "crates/mxv/src/own_apps.rs owns standard output, and mxv-services writes its log there"
    )]
    let mut stdout = std::io::stdout().lock();
    #[expect(
        clippy::disallowed_methods,
        reason = "crates/mxv/src/own_apps.rs owns standard error, and mxv-services writes its failure there"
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
        reason = "crates/mxv/src/own_apps.rs owns standard error, and mxv-postgres writes its failure there"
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
        reason = "crates/mxv/src/own_apps.rs owns standard error, and mxv-mysql writes its failure there"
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
        reason = "crates/mxv/src/own_apps.rs owns standard input, and phase's keeper reads its specification there"
    )]
    let input = std::io::stdin().lock();
    #[expect(
        clippy::disallowed_methods,
        reason = "crates/mxv/src/own_apps.rs owns standard output, and phase's keeper writes its handshake there"
    )]
    let output = std::io::stdout().lock();
    run(&parsed, environment, &NoFreshEnvironment, input, output).into()
}
