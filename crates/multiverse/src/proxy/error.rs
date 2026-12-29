//! Why the proxy could not serve the routes, with the sentence that says so.

use std::fmt;
use std::net::SocketAddr;
use std::path::PathBuf;

use super::running::MOST_SOCKET_BYTES;
use crate::error::Error;
use crate::printable::{in_quotes, path_in_quotes};

/// Why the proxy could not serve the routes.
#[derive(Debug)]
#[non_exhaustive]
pub enum ProxyError {
    /// Something else holds a listen address.
    PortHeld {
        /// The address.
        address: SocketAddr,
        /// The config key that sets it.
        key: &'static str,
        /// The config file that holds the key.
        config: PathBuf,
    },
    /// A listen address is in use while mxv's own Caddy runs and does not
    /// answer on its admin socket.
    OwnCaddySilent {
        /// The address.
        address: SocketAddr,
        /// Caddy's process id.
        pid: u32,
    },
    /// The system does not let this person listen on the address.
    PortDenied {
        /// The address.
        address: SocketAddr,
        /// The config key that sets it.
        key: &'static str,
        /// The config file that holds the key.
        config: PathBuf,
    },
    /// No Caddy program runs.
    CaddyMissing {
        /// The path that the config names, or `None` when mxv searched
        /// `PATH`.
        named: Option<PathBuf>,
        /// What the search or the program said.
        reason: String,
        /// The config file that names the program.
        config: PathBuf,
    },
    /// The Caddy program is older than mxv drives.
    CaddyTooOld {
        /// The program.
        path: PathBuf,
        /// Its version.
        found: String,
        /// The config file that names the program.
        config: PathBuf,
    },
    /// Caddy did not start.
    StartFailed {
        /// Why, in a sentence.
        message: String,
    },
    /// Caddy refused the configuration.
    LoadFailed {
        /// Why, in a sentence.
        message: String,
    },
    /// The admin socket's path is longer than a socket address can hold.
    SocketPathTooLong {
        /// The path.
        path: PathBuf,
        /// Its length in bytes.
        bytes: usize,
    },
    /// A file or lock of the proxy failed.
    Store(Error),
}

impl From<Error> for ProxyError {
    fn from(error: Error) -> Self {
        Self::Store(error)
    }
}

impl fmt::Display for ProxyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::PortHeld {
                address,
                key,
                config,
            } => write!(
                f,
                "{address}, which `{key}` in {} sets, is held by another process, so the proxy cannot listen on it",
                path_in_quotes(config)
            ),
            Self::OwnCaddySilent { address, pid } => write!(
                f,
                "{address} is in use, and mxv's own Caddy, process {pid}, runs but does not answer mxv, so it probably holds that address"
            ),
            Self::PortDenied {
                address,
                key,
                config,
            } => write!(
                f,
                "the system does not let this person listen on {address}, which `{key}` in {} sets",
                path_in_quotes(config)
            ),
            Self::CaddyMissing {
                named: Some(path),
                reason,
                config,
            } => write!(
                f,
                "the caddy program {}, which `caddy` in {} names, does not run ({reason})",
                path_in_quotes(path),
                path_in_quotes(config)
            ),
            Self::CaddyMissing {
                named: None,
                reason,
                config,
            } => write!(
                f,
                "mxv found no working `caddy` program on PATH ({reason}), and `caddy` in {} names none",
                path_in_quotes(config)
            ),
            Self::CaddyTooOld { path, found, .. } => write!(
                f,
                "{} is Caddy {found}, and mxv needs Caddy 2.8 or later",
                path_in_quotes(path),
                found = in_quotes(&found)
            ),
            Self::StartFailed { message } => write!(f, "Caddy did not start: {message}"),
            Self::LoadFailed { message } => write!(f, "Caddy refused the configuration: {message}"),
            Self::SocketPathTooLong { path, bytes } => write!(
                f,
                "the admin socket path {} is {bytes} bytes, and a socket path holds at most {MOST_SOCKET_BYTES}",
                path_in_quotes(path)
            ),
            Self::Store(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for ProxyError {}
