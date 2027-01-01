//! The variables of an app's process: the names that the plan of a host
//! process or a task declares, the proxy URL variables (`MXV_DOMAIN`,
//! `MXV_HOST_*`, `MXV_URL_*`), the keyed digest of an app's variables, and the
//! source that gives phase the value of each variable of every app.

use std::borrow::Borrow;
use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::net::SocketAddr;
use std::process::Command;
use std::time::{Instant, SystemTime};

use hmac::{Hmac, KeyInit as _, Mac as _};
use phase::{
    AppName, AppliedEnvironment, EnvironmentError, EnvironmentSource, ProcessName, ProcessPlan,
};
use sha2::Sha256;

use super::PASSED_THROUGH;
use crate::manifest::host_label;
use crate::name::WorkspaceName;
use crate::proxy::Route;
use crate::redacted::{ExposeSecret, Redacted};

/// The prefix of the variable that holds a route's host name.
const HOST_PREFIX: &str = "MXV_HOST_";

/// The prefix of the variable that holds a route's URL.
const URL_PREFIX: &str = "MXV_URL_";

/// Returns the part of a port's variable that follows the prefix:
/// `web-ui` is `WEB_UI`. `MXV_PORT_`, `MXV_HOST_` and `MXV_URL_` spell a
/// port's or route's name the same way.
pub(super) fn port_suffix(port: &str) -> String {
    port.chars()
        .map(|character| match character {
            '-' => '_',
            other => other.to_ascii_uppercase(),
        })
        .collect()
}

/// The routes that the proxy serves for one workspace, and the HTTPS
/// address that their URLs carry. A workspace that serves no route has none,
/// and receives no variable.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ProxyUrls {
    /// The workspace's domain, such as `contacts.mxv.localhost`.
    domain: String,
    /// The routes, each with its host and URL.
    routes: Vec<(String, String, String)>,
}

impl ProxyUrls {
    /// Returns the names for `workspace` from `served`, the routes that the
    /// proxy serves for every workspace, whose URLs carry the port of
    /// `https` unless it is 443.
    pub(crate) fn of(
        workspace: &WorkspaceName,
        served: &[Route],
        https: SocketAddr,
        domain: &str,
    ) -> Self {
        let routes: Vec<(String, String, String)> = served
            .iter()
            .filter(|route| &route.workspace == workspace)
            .map(|route| (route.name.clone(), route.host.clone(), route.url(https)))
            .collect();
        if routes.is_empty() {
            return Self::default();
        }
        Self {
            domain: format!("{}.{domain}", host_label(workspace.as_str())),
            routes,
        }
    }

    /// Returns the variables that every host process and task of the
    /// workspace receives, or none when it serves no route.
    pub(crate) fn shared(&self) -> Vec<(String, String)> {
        if self.routes.is_empty() {
            return Vec::new();
        }
        let mut variables = vec![("MXV_DOMAIN".to_owned(), self.domain.clone())];
        for (name, host, url) in &self.routes {
            let suffix = port_suffix(name);
            variables.push((format!("{HOST_PREFIX}{suffix}"), host.clone()));
            variables.push((format!("{URL_PREFIX}{suffix}"), url.clone()));
        }
        variables
    }

    /// Returns the URL of the served route named `port`, or `None` when no
    /// served route has that name.
    pub(crate) fn url(&self, port: &str) -> Option<&str> {
        self.routes
            .iter()
            .find(|(name, _, _)| name == port)
            .map(|(_, _, url)| url.as_str())
    }

    /// Returns `MXV_HOST` and `MXV_URL` for a process that listens on the
    /// port `port`, or none when no served route has that name.
    pub(crate) fn listened(&self, port: &str) -> Vec<(String, String)> {
        self.routes
            .iter()
            .find(|(name, _, _)| name == port)
            .map(|(_, host, url)| {
                vec![
                    ("MXV_HOST".to_owned(), host.clone()),
                    ("MXV_URL".to_owned(), url.clone()),
                ]
            })
            .unwrap_or_default()
    }
}

/// Returns a digest of `vars` under `key`: HMAC-SHA256 under `key` over
/// each name and then its value, each after its length as eight big-endian
/// bytes. A value may be a secret, such as a postgres role's password, so
/// the digest resists a search for a value by anyone without the key.
pub(super) fn keyed_digest(key: &[u8; 32], vars: &[(String, Redacted)]) -> [u8; 32] {
    let Ok(mut mac) = Hmac::<Sha256>::new_from_slice(key) else {
        // HMAC takes a key of any length, so this never happens.
        return [0; 32];
    };
    for (name, value) in vars {
        for bytes in [name.as_bytes(), value.expose_secret().as_bytes()] {
            mac.update(&(bytes.len() as u64).to_be_bytes());
            mac.update(bytes);
        }
    }
    mac.finalize().into_bytes().into()
}

/// Names in `process` every variable that it receives: those of `vars`,
/// which have values, those of `secrets`, and each one of
/// [`PASSED_THROUGH`].
///
/// Each passed-through variable that is not in `set`, the variables that
/// mxv or the manifest sets, is optional, so the plan names the same
/// variables whatever the caller's environment holds, and the source leaves
/// out those it lacks. Each secret is optional in the plan too, so a build,
/// `exec` or task, which receives no secret, starts without it, and `up`
/// leaves out a unit whose required secret has no value before phase starts
/// it.
pub(super) fn name_variables<Name: Borrow<str> + Ord>(
    process: &mut ProcessPlan,
    vars: &BTreeMap<String, Redacted>,
    set: &BTreeSet<Name>,
    secrets: &[String],
) {
    process.optional_env = PASSED_THROUGH
        .iter()
        .filter(|name| !set.contains(**name))
        .map(|name| (*name).to_owned())
        .chain(secrets.iter().cloned())
        .collect();
    process.env = vars.keys().chain(&process.optional_env).cloned().collect();
}

/// The environment source of a workspace's plan, which holds the value of
/// each variable that the plan names for each app. Each value comes from
/// the manifest, the port ledger, the caller's environment or the
/// workspace's service secret. The secret itself and each postgres role's
/// password derived from it are secrets, so every value stays
/// [`Redacted`] and the digest is keyed HMAC-SHA256.
#[derive(Clone, Default)]
pub(crate) struct ManifestEnvironment {
    /// The variables of each app's process, in name order.
    pub(super) values: BTreeMap<AppName, Vec<(String, Redacted)>>,
    /// The values that phase compares for each host process, in name order,
    /// as the `compared` module returns them. An app that this map lacks
    /// compares none.
    pub(super) compared: BTreeMap<AppName, Vec<(String, Redacted)>>,
    /// Each value that mxv knows to be secret, of any app: the workspace's
    /// service secret, the passwords that derive from it, and each provided
    /// value that starmap holds as a secret. mxv masks them in the lines that
    /// it quotes from a unit's log.
    pub(crate) hidden: Vec<Redacted>,
}

impl EnvironmentSource for ManifestEnvironment {
    fn resolve(
        &self,
        app: &AppName,
        _process: &ProcessName,
        _deadline: Instant,
    ) -> Result<Box<dyn AppliedEnvironment>, EnvironmentError> {
        Ok(Box::new(Applied {
            vars: self.values.get(app).cloned().unwrap_or_default(),
        }))
    }

    /// Returns the values that phase compares, which hold no secret, not
    /// even the workspace's own.
    fn resolve_compared(
        &self,
        app: &AppName,
        _process: &ProcessName,
        _deadline: Instant,
    ) -> Result<Box<dyn AppliedEnvironment>, EnvironmentError> {
        Ok(Box::new(Applied {
            vars: self.compared.get(app).cloned().unwrap_or_default(),
        }))
    }
}

/// The resolved variables of one process.
struct Applied {
    /// The variables, in name order.
    vars: Vec<(String, Redacted)>,
}

impl AppliedEnvironment for Applied {
    fn names(&self) -> BTreeSet<String> {
        self.vars.iter().map(|(name, _)| name.clone()).collect()
    }

    fn expires_at(&self) -> Option<SystemTime> {
        None
    }

    fn digest(&self, key: &[u8; 32]) -> [u8; 32] {
        keyed_digest(key, &self.vars)
    }

    fn apply_as(&self, command: &mut Command, reference: &dyn Fn(&str) -> Option<String>) {
        for (name, value) in &self.vars {
            if let Some(reference) = reference(name) {
                command.env(reference, value.expose_secret());
            }
        }
    }

    fn write_value(&self, name: &str, out: &mut dyn io::Write) -> io::Result<()> {
        let (_, value) = self
            .vars
            .iter()
            .find(|(known, _)| known == name)
            .ok_or(io::ErrorKind::NotFound)?;
        out.write_all(value.expose_secret().as_bytes())
    }
}
