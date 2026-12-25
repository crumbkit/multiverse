//! `mxv proxy` and the sync that the lifecycle verbs run.
//!
//! The proxy is Caddy, which serves each route that a workspace's manifest
//! declares at a stable name below `mxv.localhost`. The library keeps the
//! routes in line with the workspace records; this module prints what the
//! library did and turns its errors into failures and warnings.

use std::process::ExitCode;

use crumbkit::{Document, Listing, Prose, Run};
use multiverse::{ForwardVerb, Store, SyncMode, Workspace};

use crate::caller::Caller;
use crate::environment::Environment;

mod check;
mod command;
mod failure;
mod forward;
mod install;
mod lines;
mod recovery;
mod status;
#[cfg(test)]
pub(crate) mod tests;

use check::{CheckLine, finish_check};
pub(crate) use command::{ForwardCommand, ProxyCommand};
pub(crate) use failure::{CODES, ProxyFailure, fail};
pub use failure::{
    PROXY_CADDY_MISSING, PROXY_CADDY_TOO_OLD, PROXY_CHECK_FAILED, PROXY_FORWARD_FAILED,
    PROXY_FORWARD_HELPER_MISSING, PROXY_FORWARD_NEEDS_PERSON, PROXY_FORWARD_UNSUPPORTED,
    PROXY_LOAD_FAILED, PROXY_PORT_DENIED, PROXY_PORT_HELD, PROXY_SOCKET_PATH_TOO_LONG,
    PROXY_START_FAILED, PROXY_TRUST_FAILED, PROXY_TRUST_NEEDS_PERSON,
};
use failure::{code_of, fail_in};
pub(crate) use forward::{FORWARD_INSTALL, FORWARD_REMOVE};
use install::{InstallResult, TrustResult, install, trust};
use lines::{displaced_lines, stale_line, warning};
use status::{ProxySummary, RouteRow, States, listing};

/// The document that `mxv proxy status` prints.
pub(crate) const STATUS: Document<Listing<RouteRow, ProxySummary>> = Document::new(
    "mxv",
    "proxy-status",
    1,
    "Whether the proxy runs, its addresses and certificate authority, and each route that a workspace declares with the unit behind it.",
)
.when_empty("no workspace declares a route");

/// The document that `mxv proxy start` prints.
pub(crate) const START: Document<Listing<RouteRow, ProxySummary>> = Document::new(
    "mxv",
    "proxy-start",
    1,
    "The state of the proxy once it serves the routes of every workspace, and each route.",
)
.when_empty("no workspace declares a route");

/// The document that `mxv proxy stop` prints.
pub(crate) const STOP: Document<Listing<RouteRow, ProxySummary>> = Document::new(
    "mxv",
    "proxy-stop",
    1,
    "The state of the proxy once it has stopped, and each route that a workspace declares.",
)
.when_empty("no workspace declares a route");

/// The document that `mxv proxy trust` prints.
pub(crate) const TRUST: Document<Prose<TrustResult>> = Document::new(
    "mxv",
    "proxy-trust",
    1,
    "The name of the certificate authority that this machine now trusts.",
);

/// The document that `mxv proxy check` prints.
pub(crate) const CHECK: Document<Listing<CheckLine>> = Document::new(
    "mxv",
    "proxy-check",
    1,
    "One row for each thing the proxy needs: the Caddy program, its two addresses, the certificate authority, a running Caddy and each extra host name, and whether it is set up.",
);

/// The document that `mxv proxy install` prints.
pub(crate) const INSTALL: Document<Prose<InstallResult>> = Document::new(
    "mxv",
    "proxy-install",
    1,
    "Whether Caddy was started and whether this machine trusts its certificate authority once the install is done.",
);

/// What a lifecycle verb says about the proxy once its own work is done:
/// the line that names the URLs, and the warnings. The verb prints it
/// after its document, so the line follows the unit lines.
#[derive(Debug, Default)]
pub(crate) struct Served {
    /// The lines for standard error.
    lines: Vec<String>,
}

impl Served {
    /// Prints the lines on standard error.
    pub(crate) fn print(&self) {
        crate::say(&self.lines);
    }

    /// Returns the lines, for a test.
    #[cfg(test)]
    pub(crate) fn lines(&self) -> &[String] {
        &self.lines
    }
}

/// Brings the proxy in line with the records after a lifecycle verb ran
/// for `workspace`, and leaves in `served` the line that names the URLs of
/// the workspace's routes, or a warning that carries the failure's code.
/// A failure never fails the verb, because the units already run or
/// stopped.
pub(crate) fn sync(
    environment: &Environment,
    store: &Store,
    workspace: &Workspace,
    mode: SyncMode,
    served: &mut Served,
) {
    let declares = workspace
        .manifest()
        .ok()
        .flatten()
        .is_some_and(|manifest| !manifest.routes.is_empty());
    let proxy = match environment.proxy() {
        Ok(proxy) => proxy,
        Err(failure) => {
            served.lines.push(format!(
                "warning: mxv could not read the proxy's settings: {failure}."
            ));
            return;
        }
    };
    match proxy.sync(store, mode, declares) {
        Ok(synced) => {
            if mode == SyncMode::Start {
                let urls = synced.urls_of(&workspace.name);
                if !urls.is_empty() {
                    served.lines.push(format!("mxv serves {}.", join(&urls)));
                }
                served.lines.extend(extra_lines(
                    &synced.extra_urls_of(&workspace.name),
                    &synced.extra_hosts_of(&workspace.name),
                    &*environment.resolver(),
                ));
                served.lines.extend(
                    synced
                        .problems_of(&workspace.name)
                        .iter()
                        .map(|problem| format!("note: {problem}.")),
                );
                served.lines.extend(stale_line(&synced));
                let mut states = States::new(environment, store);
                served.lines.extend(displaced_lines(
                    &workspace.name,
                    &synced.displaced_by(&workspace.name),
                    &mut |other| states.of(other).values().any(|state| *state == "running"),
                ));
            }
        }
        Err(error) => served.lines.extend(warning(&workspace.name, mode, error)),
    }
}

/// Returns the lines about a workspace's extra host names: where the proxy
/// serves them, and for each name that does not resolve to this machine the
/// line to add to `/etc/hosts`. `urls` holds each route and URL as
/// `web at https://name`, and `hosts` the names. mxv never writes the file.
fn extra_lines(
    urls: &[String],
    hosts: &[String],
    resolver: &dyn multiverse::Resolver,
) -> Vec<String> {
    if urls.is_empty() {
        return Vec::new();
    }
    let mut lines = vec![format!("mxv also serves {}.", join(urls))];
    lines.extend(
        multiverse::missing_hosts(hosts, resolver)
            .into_iter()
            .map(|(name, found)| match found.advice(&name) {
                Some(advice) => format!(
                    "note: {}; a line for it in /etc/hosts sends that name, which the workspace's mxv.toml chose, to this machine for every program; {advice}",
                    found.detail(&name)
                ),
                None => format!("note: {}", found.detail(&name)),
            }),
    );
    lines
}

/// Joins `items` as a sentence does: `a`, `a and b`, `a, b and c`.
fn join(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [only] => only.clone(),
        [init @ .., last] => format!("{} and {last}", init.join(", ")),
    }
}

/// Returns the state and routes of the proxy.
pub(crate) fn status(
    environment: &Environment,
) -> Result<Listing<RouteRow, ProxySummary>, crumbkit::Error> {
    let proxy = environment.proxy()?;
    let store = Store::new(environment.records()?);
    listing(environment, &proxy, &store)
}

/// Starts the proxy, whether or not the workspace that asks declares a
/// route, and returns its state and routes.
pub(crate) fn start(
    environment: &Environment,
) -> Result<Listing<RouteRow, ProxySummary>, crumbkit::Error> {
    let proxy = environment.proxy()?;
    let store = Store::new(environment.records()?);
    let synced = proxy.sync(&store, SyncMode::Start, true).map_err(fail)?;
    crate::say(&stale_line(&synced).into_iter().collect::<Vec<_>>());
    listing(environment, &proxy, &store)
}

/// Stops the proxy, and returns its state and routes.
pub(crate) fn stop(
    environment: &Environment,
) -> Result<Listing<RouteRow, ProxySummary>, crumbkit::Error> {
    let proxy = environment.proxy()?;
    let store = Store::new(environment.records()?);
    proxy.stop().map_err(fail)?;
    listing(environment, &proxy, &store)
}

/// Runs the `mxv proxy` verb `command` and returns the exit code.
pub(crate) fn run(
    mut output: Run,
    environment: &Environment,
    command: ProxyCommand,
    caller: &Caller,
) -> ExitCode {
    match command {
        ProxyCommand::Status => crumbkit::finish(output, STATUS, status(environment)),
        ProxyCommand::Start => crumbkit::finish(output, START, start(environment)),
        ProxyCommand::Stop => crumbkit::finish(output, STOP, stop(environment)),
        ProxyCommand::Check => finish_check(output, environment),
        // `install` asks for confirmation through `&mut output`, as `trust`
        // does.
        ProxyCommand::Install => {
            let result = caller.told(install(&mut output, environment));
            crumbkit::finish(output, INSTALL, result)
        }
        // `trust` asks for confirmation through `&mut output`, so it runs
        // before `finish`.
        ProxyCommand::Trust => {
            let result = caller.told(trust(&mut output, environment));
            crumbkit::finish(output, TRUST, result)
        }
        ProxyCommand::Forward {
            command: ForwardCommand::Install,
        } => {
            let result = caller.told(forward::forward(&output, environment, ForwardVerb::Install));
            crumbkit::finish(output, FORWARD_INSTALL, result)
        }
        ProxyCommand::Forward {
            command: ForwardCommand::Remove,
        } => {
            let result = caller.told(forward::forward(
                &output,
                environment,
                ForwardVerb::Uninstall,
            ));
            crumbkit::finish(output, FORWARD_REMOVE, result)
        }
    }
}

/// Runs a lifecycle verb that keeps the proxy's routes in line with the
/// workspace records. `call` runs the verb with the notes to fill, and
/// `finish` prints its result and returns the exit code. The notes about the
/// routes print after the result.
pub(crate) fn serving<T>(
    mut output: Run,
    call: impl FnOnce(&mut Run, &mut Served) -> T,
    finish: impl FnOnce(Run, T) -> ExitCode,
) -> ExitCode {
    let mut served = Served::default();
    let result = call(&mut output, &mut served);
    let code = finish(output, result);
    served.print();
    code
}
