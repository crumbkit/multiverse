//! The proxy that serves each workspace's HTTP ports at stable names.
//!
//! A manifest's `routes` name ports. The proxy is a Caddy process that
//! phase supervises, and it forwards `<port>.<workspace>.mxv.localhost` to
//! the workspace's host port. [`Proxy::sync`] rebuilds the whole
//! configuration from the workspace records on every call and remembers
//! nothing, so a record that changes while no sync runs is picked up by the
//! next one.
//!
//! The proxy keeps its files in `<state>/proxy`: the admin socket
//! `admin.sock`, the lock `lock`, the file `bootstrap.json` that Caddy
//! starts from, and phase's own state in `phase`. Caddy's data, including
//! its certificate authority, is in `<data>/proxy/caddy`.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use phase::Phase;

use crate::forward::Launchd;
use crate::host::Host;
use crate::phase_plan::CallerEnvironment;
use crate::store::{self, LOCK_WAIT, Store};

mod admin;
mod authority;
mod caddy_config;
mod check;
mod ended;
mod environment;
mod error;
mod forwarding;
mod hosts;
mod process;
mod routes;
mod running;
mod settings;
mod synced;
#[cfg(test)]
mod tests;

pub use authority::Authority;
pub use check::{Check, CheckRow, CheckState};
pub use error::ProxyError;
pub use forwarding::ForwardVerb;
pub use hosts::{Resolution, Resolver, SystemResolver, line_for, missing};
pub use routes::{DOMAIN, Declared, Derived, ProxyProblem, Route, Shadowed, ShadowedHost, derive};
use routes::{declared, derive_under};
pub use settings::Settings;
pub use synced::{Ensured, SyncMode, Synced};

/// Returns the routes that the proxy serves for the workspaces of `store`,
/// and a problem for each record or manifest that is left out, or for the
/// store that cannot be read, in which case there are no routes.
pub(crate) fn served(store: &Store, host: &Host) -> (Vec<Route>, Vec<ProxyProblem>) {
    match declared(store, host) {
        Ok((found, mut problems)) => {
            let derived = derive_under(found, host.proxy_domain());
            problems.extend(derived.problems);
            (derived.served, problems)
        }
        Err(error) => (
            Vec::new(),
            vec![ProxyProblem::RecordsUnreadable {
                error: error.to_string(),
            }],
        ),
    }
}

/// The state of the proxy.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Status {
    /// Whether Caddy answers on the admin socket.
    pub running: bool,
    /// Caddy's version, when mxv could run `caddy version`.
    pub version: Option<String>,
    /// Caddy's process id, when phase has it.
    pub pid: Option<u32>,
    /// The address that serves HTTP.
    pub http: SocketAddr,
    /// The address that serves HTTPS.
    pub https: SocketAddr,
    /// The authority, or `None` when Caddy has not made one.
    pub authority: Option<Authority>,
    /// The routes, served and shadowed, and the problems.
    pub routes: Derived,
    /// Whether the forwarder serves, so the routes' URLs carry no port.
    pub forwarded: bool,
}

impl Status {
    /// Returns the address whose port the routes' URLs carry: the HTTPS
    /// address, or port 443 while the forwarder serves.
    #[must_use]
    pub fn url_address(&self) -> SocketAddr {
        if self.forwarded {
            SocketAddr::new(self.https.ip(), 443)
        } else {
            self.https
        }
    }
}

/// The proxy: Caddy, supervised by phase, and the files around it.
#[derive(Debug)]
pub struct Proxy {
    /// Where the files are and what the proxy listens on.
    settings: Settings,
    /// The phase that supervises Caddy.
    phase: Phase,
    /// The host whose domain the routes lie below.
    host: Host,
    /// What launchd says about the forwarder's jobs.
    launchd: Arc<dyn Launchd>,
}

impl Proxy {
    /// Returns the proxy for `settings`, which reads the forwarder's jobs
    /// from this machine's launchd on macOS. The library's own tests never
    /// read the machine's launchd.
    #[must_use]
    pub fn new(settings: Settings) -> Self {
        let phase = Phase::new(settings.dir().join("phase"));
        let launchd: Arc<dyn Launchd> = if cfg!(all(target_os = "macos", not(test))) {
            Arc::new(crate::forward::SystemLaunchd)
        } else {
            Arc::new(crate::forward::NoLaunchd)
        };
        Self {
            settings,
            phase,
            host: Host::mxv(),
            launchd,
        }
    }

    /// Returns the proxy with `launchd` as what it reads the forwarder's
    /// jobs from.
    #[must_use]
    pub fn with_launchd(mut self, launchd: Arc<dyn Launchd>) -> Self {
        self.launchd = launchd;
        self
    }

    /// Returns the proxy with `host`'s names: each route's host name lies
    /// below `host`'s [`Host::proxy_domain`], and each workspace's
    /// manifest is read under `host`'s names. Without it the proxy uses
    /// [`Host::mxv`], whose domain is [`DOMAIN`].
    #[must_use]
    pub fn with_host(mut self, host: Host) -> Self {
        self.host = host;
        self
    }

    /// Returns the proxy with `program`, followed by `leading`, as the
    /// program that runs phase's keeper, as [`crate::Runs::with_keeper`]
    /// names it.
    #[must_use]
    pub fn with_keeper(mut self, program: PathBuf, leading: Vec<std::ffi::OsString>) -> Self {
        self.phase = self.phase.with_keeper(program, leading);
        self
    }

    /// Returns the proxy with `caller` as the variables that Caddy's keeper
    /// receives.
    #[must_use]
    pub fn with_caller(mut self, caller: &CallerEnvironment) -> Self {
        self.phase = self.phase.with_inherited(caller.inherited());
        self
    }

    /// Returns the settings.
    #[must_use]
    pub const fn settings(&self) -> &Settings {
        &self.settings
    }

    /// Brings the proxy in line with the workspace records. `caller_routes`
    /// says whether the workspace that asked declares a route. A caller
    /// without routes finds nothing to do while Caddy has never run.
    ///
    /// # Errors
    ///
    /// Returns the [`ProxyError`] that stopped Caddy from starting or from
    /// loading the configuration.
    pub fn sync(
        &self,
        store: &Store,
        mode: SyncMode,
        caller_routes: bool,
    ) -> Result<Synced, ProxyError> {
        let socket = self.settings.socket();
        if !caller_routes && !socket.exists() {
            return Ok(Synced::default());
        }
        store::private_dir(&self.settings.dir())?;
        let lock = store::lock(&self.settings.dir().join("lock"), LOCK_WAIT)?;
        let (found, mut problems) = declared(store, &self.host)?;
        let mut derived = derive_under(found, self.host.proxy_domain());
        problems.append(&mut derived.problems);
        let current = self.current();
        if derived.served.is_empty() {
            if current.is_some() {
                self.stop_locked()?;
            }
            return Ok(Synced::default());
        }
        if current.is_none() {
            if mode == SyncMode::IfRunning {
                return Ok(Synced::default());
            }
            self.start_serving(&derived.served)?;
        } else {
            self.load_changed(&derived.served, current.as_ref())?;
        }
        let mode = self.mode();
        // The installed relay may take seconds to answer, and nothing below
        // reads or writes the proxy's files.
        drop(lock);
        Ok(Synced {
            served: derived.served,
            https: Some(mode.url_address(self.settings.https)),
            shadowed: derived.shadowed,
            shadowed_hosts: derived.shadowed_hosts,
            problems,
            forwarder_stale: mode.forwarded && Self::forwarder_stale(),
        })
    }

    /// Makes sure Caddy runs, as `mxv proxy install` needs, whether or not
    /// any workspace declares a route. A Caddy that is not running starts
    /// with the routes there are, and with none it starts with only its
    /// local certificate authority, which `mxv proxy install` asks the person
    /// to trust. A Caddy that runs gets the current routes when there are
    /// any, and is never stopped. Returns what the call did.
    ///
    /// # Errors
    ///
    /// Returns the [`ProxyError`] that stopped Caddy from starting or from
    /// loading the configuration.
    pub fn ensure_running(&self, store: &Store) -> Result<Ensured, ProxyError> {
        store::private_dir(&self.settings.dir())?;
        let _lock = store::lock(&self.settings.dir().join("lock"), LOCK_WAIT)?;
        let (found, _) = declared(store, &self.host)?;
        let derived = derive_under(found, self.host.proxy_domain());
        let current = self.current();
        let started = current.is_none();
        let serves = !derived.served.is_empty() || self.mode().forwarded;
        match (started, serves) {
            (true, true) => self.start_serving(&derived.served)?,
            (true, false) => {
                self.start_locked(&derived.served)?;
            }
            (false, true) => self.load_changed(&derived.served, current.as_ref())?,
            (false, false) => {}
        }
        Ok(Ensured {
            started,
            routes: derived.served.len(),
        })
    }

    /// Stops Caddy when it runs.
    ///
    /// # Errors
    ///
    /// Returns the error of the lock or of phase.
    pub fn stop(&self) -> Result<bool, ProxyError> {
        store::private_dir(&self.settings.dir())?;
        let _lock = store::lock(&self.settings.dir().join("lock"), LOCK_WAIT)?;
        let was = self.answering() || self.pid().is_some();
        self.stop_locked()?;
        Ok(was)
    }

    /// Returns the state of the proxy and the routes of `store`.
    ///
    /// # Errors
    ///
    /// Returns the error of reading the store.
    pub fn status(&self, store: &Store) -> Result<Status, ProxyError> {
        let (found, problems) = declared(store, &self.host)?;
        let mut routes = derive_under(found, self.host.proxy_domain());
        routes.problems.extend(problems);
        let running = self.answering();
        let version = self.program().ok().map(|(_, version)| version.to_string());
        let certificate = self.settings.root_certificate();
        let authority = certificate.exists().then(|| Authority {
            trusted: process::trusted(&certificate),
        });
        Ok(Status {
            running,
            version,
            pid: self.pid(),
            http: self.settings.http,
            https: self.settings.https,
            authority,
            routes,
            forwarded: self.mode().forwarded,
        })
    }

    /// Returns the Caddy program and its version, or why mxv cannot use
    /// Caddy.
    ///
    /// # Errors
    ///
    /// Returns [`ProxyError::CaddyMissing`] or [`ProxyError::CaddyTooOld`].
    pub fn caddy(&self) -> Result<(PathBuf, String), ProxyError> {
        self.program()
            .map(|(path, version)| (path, version.to_string()))
    }

    /// Reports whether Caddy answers on the admin socket.
    fn answering(&self) -> bool {
        admin::get(&self.settings.socket(), "/config/").is_ok_and(|response| response.status == 200)
    }

    /// Returns the configuration that Caddy runs, or `None` when it does
    /// not answer. This is the only request that a sync makes to find out.
    fn current(&self) -> Option<serde_json::Value> {
        self.current_within(admin::IO_TIMEOUT)
    }

    /// Returns what [`Proxy::current`] does, or `None` when Caddy does not
    /// answer within `limit`.
    fn current_within(&self, limit: Duration) -> Option<serde_json::Value> {
        let response = admin::get_within(&self.settings.socket(), "/config/", limit).ok()?;
        (response.status == 200)
            .then(|| serde_json::from_slice(&response.body).unwrap_or(serde_json::Value::Null))
    }

    /// Returns the Caddy program and its version, or why there is none.
    fn program(&self) -> Result<(PathBuf, process::CaddyVersion), ProxyError> {
        let path = match &self.settings.caddy {
            Some(path) => path.clone(),
            None => {
                process::find(&self.settings.search).ok_or_else(|| ProxyError::CaddyMissing {
                    named: None,
                    reason: "no executable file is named caddy".to_owned(),
                    config: self.settings.config.clone(),
                })?
            }
        };
        match process::version(&path) {
            process::Version::Unusable(reason) => Err(ProxyError::CaddyMissing {
                named: self.settings.caddy.clone(),
                reason,
                config: self.settings.config.clone(),
            }),
            process::Version::Found(found) => {
                if found.major_minor() < process::OLDEST {
                    Err(ProxyError::CaddyTooOld {
                        path,
                        found: found.to_string(),
                        config: self.settings.config.clone(),
                    })
                } else {
                    Ok((path, found))
                }
            }
        }
    }
}
