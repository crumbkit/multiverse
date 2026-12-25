//! `mxv proxy install`, which starts Caddy and asks a person to trust its
//! certificate authority, and `mxv proxy trust`, which only asks.

use std::fmt;

use crumbkit::{Prose, Run, Yes};
use multiverse::{Proxy, Store, in_quotes};
use schemars::JsonSchema;
use serde::Serialize;

use super::{ProxyFailure, fail_in};
use crate::environment::Environment;

/// What `mxv proxy trust` did.
#[derive(Debug, Serialize, JsonSchema)]
pub(crate) struct TrustResult {
    /// The common name of the authority that this machine now trusts.
    authority: String,
}

impl fmt::Display for TrustResult {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("mxv asked Caddy to trust its local certificate authority.")
    }
}

/// Asks the person to confirm, then runs `caddy trust`, which adds the
/// proxy's certificate authority to this machine's trust store. A run
/// without a terminal, with `--no-input` or by a coding agent has nobody to
/// answer, so each is refused before the proxy is touched.
pub(crate) fn trust(
    output: &mut Run,
    environment: &Environment,
) -> Result<Prose<TrustResult>, crumbkit::Error> {
    if output.no_input() || !crate::person_can_answer() {
        return Err(ProxyFailure::TrustNeedsPerson(&["proxy", "trust"]).into());
    }
    let proxy = environment.proxy()?;
    let authority = ask_and_trust(output, &proxy)?;
    Ok(Prose::new(TrustResult { authority }))
}

/// Asks the person to confirm, runs `caddy trust` against the running
/// proxy and returns the authority's name.
fn ask_and_trust(output: &mut Run, proxy: &Proxy) -> Result<String, crumbkit::Error> {
    let Some(authority) = proxy.authority_name() else {
        return Err(ProxyFailure::NotRunning.into());
    };
    let key = proxy
        .settings()
        .caddy_data()
        .join("pki/authorities/local/root.key");
    let question = format!(
        "mxv will ask Caddy to add its local certificate authority, {authority}, to this machine's trust store.\nThe system will ask for your password. Any program that can read the authority's key at {} could then sign a certificate that this machine trusts for any name.\nContinue?",
        crate::question::seen(&key),
        authority = in_quotes(&authority)
    );
    crate::question::confirm(output, Yes::default(), &question)?;
    let ended =
        crate::signals::handing_over(|| proxy.trust()).map_err(fail_in(&["proxy", "trust"]))?;
    if !ended.success() {
        return Err(ProxyFailure::TrustFailed {
            ended: ended.to_string(),
        }
        .into());
    }
    Ok(authority)
}

/// What `mxv proxy install` did.
#[derive(Debug, Serialize, JsonSchema)]
pub(crate) struct InstallResult {
    /// The path of the Caddy program.
    caddy: String,
    /// Caddy's version.
    version: String,
    /// Whether this run started Caddy, which is false when it already ran.
    started: bool,
    /// Whether this machine already trusted the certificate authority, so
    /// that mxv asked nothing.
    already_trusted: bool,
    /// The common name of the authority that this machine trusts.
    authority: Option<String>,
}

impl fmt::Display for InstallResult {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.already_trusted {
            formatter
                .write_str("This machine already trusts Caddy's local certificate authority.")?;
        } else {
            formatter.write_str("mxv asked Caddy to trust its local certificate authority.")?;
        }
        formatter.write_str(
            "\nmxv's proxy is ready. `mxv up` serves each route of a workspace at https://<route>.<workspace>.mxv.localhost.",
        )
    }
}

/// The steps of `mxv proxy install` that touch the machine, so that a test
/// can stand in for each one and end the run between them.
pub(crate) struct InstallSteps<'a> {
    /// Starts Caddy when it does not run, with the routes there are or with
    /// none, and says whether it started it.
    pub(crate) start: &'a mut dyn FnMut() -> Result<bool, crumbkit::Error>,
    /// Says whether this machine trusts the local certificate authority.
    pub(crate) trusted: &'a mut dyn FnMut() -> Result<bool, crumbkit::Error>,
    /// Asks the person, runs `caddy trust` and returns the authority's name.
    pub(crate) trust: &'a mut dyn FnMut() -> Result<String, crumbkit::Error>,
    /// Whether a person can answer the question.
    pub(crate) can_answer: bool,
}

/// What the steps of an install did.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Installed {
    /// Whether this run started Caddy.
    pub(super) started: bool,
    /// Whether the machine already trusted the authority.
    pub(super) already_trusted: bool,
    /// The authority that this run asked the machine to trust.
    pub(super) authority: Option<String>,
}

/// Runs the steps of an install in order: start Caddy, then read the trust,
/// then ask when the machine does not trust the authority. Each step leaves
/// a state that the next run finds and continues from. A Caddy that started
/// stays running when the trust is refused or fails, and the next run asks
/// again because it reads the trust again.
pub(crate) fn install_with(steps: InstallSteps<'_>) -> Result<Installed, crumbkit::Error> {
    let started = (steps.start)()?;
    let already_trusted = (steps.trusted)()?;
    let authority = if already_trusted {
        None
    } else {
        if !steps.can_answer {
            return Err(ProxyFailure::TrustNeedsPerson(&["proxy", "install"]).into());
        }
        Some((steps.trust)()?)
    };
    Ok(Installed {
        started,
        already_trusted,
        authority,
    })
}

/// Returns the line that says what an install did to Caddy, which listens
/// on `http` and `https` and serves `routes` routes.
pub(super) fn ran_line(
    started: bool,
    routes: usize,
    http: std::net::SocketAddr,
    https: std::net::SocketAddr,
) -> String {
    if started {
        format!("mxv started Caddy on {http} and {https}.")
    } else if routes > 0 {
        format!("Caddy already runs on {http} and {https}; mxv loaded the current routes.")
    } else {
        format!("Caddy already runs on {http} and {https}.")
    }
}

/// Sets the proxy up: finds Caddy, starts it, and asks the person to trust
/// its certificate authority unless this machine already does. Caddy starts
/// with the routes of every workspace, or with none, so the person can trust
/// the authority before any workspace declares a route. It never stops a
/// Caddy that runs. Running it again changes nothing that is already set up.
/// Without a terminal, with `--no-input` or by a coding agent, it starts
/// Caddy and then refuses to ask.
pub(crate) fn install(
    output: &mut Run,
    environment: &Environment,
) -> Result<Prose<InstallResult>, crumbkit::Error> {
    let can_answer = !output.no_input() && crate::person_can_answer();
    let proxy = environment.proxy()?;
    let store = Store::new(environment.records()?);
    let fail = fail_in(&["proxy", "install"]);
    let (caddy, version) = proxy.caddy().map_err(fail)?;
    let settings = proxy.settings();
    let (http, https) = (settings.http(), settings.https());
    crate::say(&[format!(
        "mxv found caddy {} at {}.",
        in_quotes(&version),
        in_quotes(&caddy.display())
    )]);
    let mut start = || {
        let ensured = proxy.ensure_running(&store).map_err(fail)?;
        crate::say(&[ran_line(ensured.started, ensured.routes, http, https)]);
        Ok(ensured.started)
    };
    let mut trusted = || {
        Ok(proxy
            .status(&store)
            .map_err(fail)?
            .authority
            .is_some_and(|authority| authority.trusted == Some(true)))
    };
    let mut trust = || ask_and_trust(output, &proxy);
    let done = install_with(InstallSteps {
        start: &mut start,
        trusted: &mut trusted,
        trust: &mut trust,
        can_answer,
    })?;
    Ok(Prose::new(InstallResult {
        caddy: caddy.display().to_string(),
        version,
        started: done.started,
        already_trusted: done.already_trusted,
        authority: done.authority,
    }))
}
