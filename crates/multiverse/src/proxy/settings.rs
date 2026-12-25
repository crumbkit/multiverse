//! The proxy's settings: the addresses it listens on, the directories that
//! hold its files, and the programs it runs.

use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::path::{Path, PathBuf};

/// Where the proxy keeps its files and what it listens on.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Settings {
    /// mxv's state directory, whose `proxy` directory holds the proxy's
    /// files.
    state: PathBuf,
    /// mxv's data directory, whose `proxy/caddy` directory holds Caddy's
    /// data.
    data: PathBuf,
    /// The address that serves HTTP.
    pub(super) http: SocketAddr,
    /// The address that serves HTTPS.
    pub(super) https: SocketAddr,
    /// The Caddy program, or `None` to search `search` for it.
    pub(super) caddy: Option<PathBuf>,
    /// The directories that hold programs, in the order of `PATH`.
    pub(super) search: Vec<PathBuf>,
    /// The config file that sets the addresses and the Caddy program, which
    /// every message that tells a person to edit it names.
    pub(super) config: PathBuf,
    /// The forwarder's helper that this mxv ships, whose digest the
    /// installed copy must match, or `None` when mxv does not know it.
    pub(super) forwarder: Option<PathBuf>,
}

impl Settings {
    /// Returns settings for the state directory `state` and the data
    /// directory `data`, with no named Caddy program. HTTP is on
    /// 127.0.0.1:80 and HTTPS on 127.0.0.1:443, except on macOS, which
    /// lets only root listen below port 1024 on a loopback address, where
    /// they are on 127.0.0.1:8080 and 127.0.0.1:8443.
    #[must_use]
    pub fn new(state: PathBuf, data: PathBuf) -> Self {
        let (http, https) = if cfg!(target_os = "macos") {
            (8080, 8443)
        } else {
            (80, 443)
        };
        Self {
            state,
            data,
            http: SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::LOCALHOST, http)),
            https: SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::LOCALHOST, https)),
            caddy: None,
            search: Vec::new(),
            config: PathBuf::from("config.toml"),
            forwarder: None,
        }
    }

    /// Returns the settings with `path` as the forwarder's helper that this
    /// mxv ships.
    #[must_use]
    pub fn with_forwarder(mut self, path: PathBuf) -> Self {
        self.forwarder = Some(path);
        self
    }

    /// Returns the settings with `path` as the config file that messages
    /// name when they tell a person to set `proxy_http`, `proxy_https` or
    /// `caddy`.
    #[must_use]
    pub fn with_config(mut self, path: PathBuf) -> Self {
        self.config = path;
        self
    }

    /// Returns the config file that messages name.
    #[must_use]
    pub fn config(&self) -> &Path {
        &self.config
    }

    /// Returns the settings with `http` and `https` as the listen
    /// addresses.
    #[must_use]
    pub const fn with_addresses(mut self, http: SocketAddr, https: SocketAddr) -> Self {
        self.http = http;
        self.https = https;
        self
    }

    /// Returns the settings with `caddy` as the Caddy program, or with the
    /// search of `PATH` when it is `None`.
    #[must_use]
    pub fn with_caddy(mut self, caddy: Option<PathBuf>) -> Self {
        self.caddy = caddy;
        self
    }

    /// Returns the settings with `dirs`, the directories of the caller's
    /// `PATH`, as where to search for `caddy`.
    #[must_use]
    pub fn with_search(mut self, dirs: Vec<PathBuf>) -> Self {
        self.search = dirs;
        self
    }

    /// Returns the address that serves HTTP.
    #[must_use]
    pub const fn http(&self) -> SocketAddr {
        self.http
    }

    /// Returns the address that serves HTTPS.
    #[must_use]
    pub const fn https(&self) -> SocketAddr {
        self.https
    }

    /// Returns the directory that holds the proxy's files.
    #[must_use]
    pub fn dir(&self) -> PathBuf {
        self.state.join("proxy")
    }

    /// Returns the path of Caddy's admin socket.
    #[must_use]
    pub fn socket(&self) -> PathBuf {
        self.dir().join("admin.sock")
    }

    /// Returns the directory that holds Caddy's data, including its
    /// certificate authority.
    #[must_use]
    pub fn caddy_data(&self) -> PathBuf {
        self.data.join("proxy").join("caddy")
    }

    /// Returns the path of the local authority's root certificate.
    #[must_use]
    pub fn root_certificate(&self) -> PathBuf {
        self.caddy_data()
            .join("pki")
            .join("authorities")
            .join("local")
            .join("root.crt")
    }

    /// Returns the path of the file that Caddy starts from.
    pub(super) fn bootstrap(&self) -> PathBuf {
        self.dir().join("bootstrap.json")
    }
}
