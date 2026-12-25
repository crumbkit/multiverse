//! Caddy's local certificate authority: its name, and the run of `caddy
//! trust` that asks this machine to trust it.

use std::process::ExitStatus;

use super::{Proxy, ProxyError, admin, process};

/// The local certificate authority that Caddy made.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Authority {
    /// Whether this machine trusts the root, or `None` when mxv cannot
    /// tell on this system.
    pub trusted: Option<bool>,
}

impl Proxy {
    /// Returns the name of the local authority's root certificate, which
    /// Caddy reports once it runs, or `None` when Caddy does not run.
    #[must_use]
    pub fn authority_name(&self) -> Option<String> {
        let response = admin::get(&self.settings.socket(), "/pki/ca/local").ok()?;
        let value: serde_json::Value = serde_json::from_slice(&response.body).ok()?;
        value.get("root_common_name")?.as_str().map(str::to_owned)
    }

    /// Runs `caddy trust` against the running proxy, with the terminal of
    /// the caller.
    ///
    /// # Errors
    ///
    /// Returns a [`ProxyError`] when Caddy is missing or does not run, and
    /// the I/O error of starting `caddy trust` as [`ProxyError::StartFailed`].
    pub fn trust(&self) -> Result<ExitStatus, ProxyError> {
        let (caddy, _) = self.program()?;
        if !self.answering() {
            return Err(ProxyError::StartFailed {
                message: "the proxy does not run, so it has no authority to trust".to_owned(),
            });
        }
        process::trust(&caddy, &self.settings.socket()).map_err(|error| ProxyError::StartFailed {
            message: error.to_string(),
        })
    }
}
