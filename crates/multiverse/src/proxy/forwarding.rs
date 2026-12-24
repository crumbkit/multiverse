//! What the forwarder means for the proxy: where Caddy serves the routes,
//! which port their URLs carry, the token that proves ports 80 and 443
//! reach this Caddy, and the `forward` row of `mxv proxy check`.
//!
//! Caddy serves the routes on its sockets alone while launchd has all four
//! of the forwarder's jobs loaded and they name this proxy's sockets. Then
//! the routes' URLs carry no port. Otherwise Caddy serves them on its TCP
//! addresses and the URLs carry the HTTPS port.

use std::io::Read as _;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::caddy_config::{Listen, TOKEN_PATH, both_loopbacks};
use super::check::{CheckRow, CheckState};
use super::{Proxy, ProxyError, Settings};
use crate::error::Error;
use crate::forward::{self, Forwarder, JOBS, Ports};
use crate::printable::in_quotes;
use crate::process::{Ran, run_command};
use crate::store;

/// The name of the file in the proxy's directory that holds the token.
const TOKEN_FILE: &str = "forward-token";

/// How many random bytes the token holds.
const TOKEN_BYTES: usize = 32;

/// How long one probe of the forwarder may take.
const PROBE_WAIT: Duration = Duration::from_secs(5);

/// The program that probes the forwarder's addresses.
const CURL: &str = "/usr/bin/curl";

/// Where Caddy serves the routes, read once for one call.
#[derive(Debug)]
pub(super) struct Mode {
    /// Whether the forwarder serves, so Caddy serves the routes on its
    /// sockets alone.
    pub(super) forwarded: bool,
    /// The token that Caddy answers the forwarder's probe with.
    token: Option<String>,
    /// The domain that the routes lie below.
    domain: String,
}

impl Mode {
    /// Returns where Caddy listens.
    pub(super) fn listen(&self) -> Listen<'_> {
        if self.forwarded {
            Listen::Sockets {
                token: self.token.as_deref(),
                domain: &self.domain,
            }
        } else {
            Listen::Ports
        }
    }

    /// Returns the address whose port the URLs carry: `https`, or port 443
    /// while the forwarder serves.
    pub(super) fn url_address(&self, https: SocketAddr) -> SocketAddr {
        if self.forwarded {
            SocketAddr::new(https.ip(), 443)
        } else {
            https
        }
    }

    /// Returns each TCP address that Caddy listens on, with the config key
    /// that sets it. Caddy holds both loopback addresses at each port, so no
    /// other account can listen on the other one.
    pub(super) fn addresses(&self, settings: &Settings) -> Vec<(SocketAddr, &'static str)> {
        [
            (settings.http, "proxy_http"),
            (settings.https, "proxy_https"),
        ]
        .into_iter()
        .flat_map(|(address, key)| {
            both_loopbacks(address)
                .into_iter()
                .map(move |one| (one, key))
        })
        .collect()
    }
}

impl Proxy {
    /// Returns the state of the forwarder's jobs for this proxy.
    #[must_use]
    pub fn forwarder(&self) -> Forwarder {
        forward::forwarder(&*self.launchd, &self.settings.dir())
    }

    /// Returns the address whose port the routes' URLs carry: the HTTPS
    /// address, or port 443 while the forwarder serves.
    #[must_use]
    pub fn url_address(&self) -> SocketAddr {
        self.mode().url_address(self.settings.https)
    }

    /// Reads where Caddy serves the routes.
    pub(super) fn mode(&self) -> Mode {
        let forwarded = self.forwarder().serves();
        let token = forwarded
            .then(|| store::read_to_string(self.token_path()).ok())
            .flatten();
        Mode {
            forwarded,
            token,
            domain: self.host.proxy_domain().to_owned(),
        }
    }

    /// Returns the path of the token file.
    fn token_path(&self) -> PathBuf {
        self.settings.dir().join(TOKEN_FILE)
    }

    /// Writes a new random token, readable by the person alone, which each
    /// start of Caddy does.
    pub(super) fn write_token(&self) -> Result<(), ProxyError> {
        let path = self.token_path();
        let unreadable = |source| Error::Unwritable {
            path: PathBuf::from("/dev/urandom"),
            source,
        };
        let mut bytes = [0_u8; TOKEN_BYTES];
        store::open("/dev/urandom")
            .and_then(|mut random| random.read_exact(&mut bytes))
            .map_err(unreadable)?;
        let token = forward::digest_of(&bytes);
        store::write_file_with(&path, 0o600, |file| {
            std::io::Write::write_all(file, token.as_bytes()).map_err(|source| Error::Unwritable {
                path: path.clone(),
                source,
            })
        })?;
        Ok(())
    }

    /// Writes a token when there is none, which `mxv proxy forward
    /// install` does for a Caddy that started before it.
    ///
    /// # Errors
    ///
    /// Returns the error of making the directory or writing the token.
    pub fn ensure_token(&self) -> Result<(), ProxyError> {
        if self.token_path().exists() {
            return Ok(());
        }
        store::private_dir(&self.settings.dir())?;
        self.write_token()
    }

    /// Deletes the token, which `mxv proxy forward remove` does.
    ///
    /// # Errors
    ///
    /// Returns the error of deleting a token that exists.
    pub fn remove_token(&self) -> Result<(), ProxyError> {
        let path = self.token_path();
        match std::fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(source) => Err(Error::Unwritable { path, source }.into()),
        }
    }

    /// Reports whether the installed relay's SHA-256 differs from that of
    /// the helper this mxv ships. It is false when either cannot be read.
    pub(super) fn forwarder_stale(&self) -> bool {
        let Some(shipped) = &self.settings.forwarder else {
            return false;
        };
        match (
            forward::digest_file(&forward::copy_path(Path::new("/"))),
            forward::digest_file(shipped),
        ) {
            (Some(installed), Some(shipped)) => installed != shipped,
            _ => false,
        }
    }

    /// Returns the `forward` row of the check. Caddy runs when `running`.
    pub(super) fn forward_row(&self, running: bool) -> CheckRow {
        let state = self.forwarder();
        let mode = self.mode();
        let probe = || {
            let Some(token) = &mode.token else {
                return None;
            };
            Some(
                JOBS.iter()
                    .map(|job| {
                        let address = job.address(Ports::standard());
                        (address, self.probe(address, token))
                    })
                    .collect(),
            )
        };
        forward_row(&Facts {
            state: &state,
            dir: &self.settings.dir(),
            running,
            probe: &probe,
            stale: &|| self.forwarder_stale(),
        })
    }

    /// Reports whether `address` answers the forwarder's probe with
    /// `token`: port 80 over plain HTTP, and port 443 over HTTPS with a
    /// certificate of this proxy's authority.
    fn probe(&self, address: SocketAddr, token: &str) -> bool {
        let domain = self.host.proxy_domain();
        let mut words: Vec<String> = [CURL, "-q", "-s", "--max-time", "3", "--noproxy", "*"]
            .iter()
            .map(|word| (*word).to_owned())
            .collect();
        if address.port() == 443 {
            let ip = match address {
                SocketAddr::V4(v4) => v4.ip().to_string(),
                SocketAddr::V6(v6) => format!("[{}]", v6.ip()),
            };
            words.extend([
                "--cacert".to_owned(),
                self.settings.root_certificate().display().to_string(),
                "--resolve".to_owned(),
                format!("{domain}:443:{ip}"),
                format!("https://{domain}{TOKEN_PATH}"),
            ]);
        } else {
            words.extend([
                "-H".to_owned(),
                format!("Host: {domain}"),
                format!("http://{address}{TOKEN_PATH}"),
            ]);
        }
        matches!(
            run_command(&words, Path::new("/"), PROBE_WAIT, true),
            Ran::Exited { success: true, stdout } if stdout == token.as_bytes()
        )
    }
}

/// What `mxv proxy forward` asks the helper to do as root.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ForwardVerb {
    /// Install the jobs, or bring them up to date.
    Install,
    /// Remove the jobs and the installed copy.
    Uninstall,
}

impl Proxy {
    /// Returns the words that run `helper` as root through `sudo`, which no
    /// shell reads: `install --state <dir>` names this proxy's directory,
    /// which holds the sockets.
    #[must_use]
    pub fn forward_words(&self, sudo: &Path, helper: &Path, verb: ForwardVerb) -> Vec<String> {
        let mut words = vec![sudo.display().to_string(), helper.display().to_string()];
        match verb {
            ForwardVerb::Install => words.extend([
                "install".to_owned(),
                "--state".to_owned(),
                self.settings.dir().display().to_string(),
            ]),
            ForwardVerb::Uninstall => words.push("uninstall".to_owned()),
        }
        words
    }

    /// Runs `words` with the caller's terminal, so sudo can ask for the
    /// password, and returns how they ended.
    ///
    /// # Errors
    ///
    /// Returns the error of starting the program.
    pub fn run_at_terminal(words: &[String]) -> std::io::Result<std::process::ExitStatus> {
        super::process::at_terminal(words)
    }

    /// Makes the proxy's directory, which holds the sockets, as a private
    /// directory, so the install can check it.
    ///
    /// # Errors
    ///
    /// Returns the error of making the directory.
    pub fn make_dir(&self) -> Result<(), ProxyError> {
        store::private_dir(&self.settings.dir())?;
        Ok(())
    }
}

/// What the `forward` row is made from.
pub(super) struct Facts<'a> {
    /// The jobs' state.
    pub(super) state: &'a Forwarder,
    /// The proxy's directory, which holds the sockets.
    pub(super) dir: &'a Path,
    /// Whether Caddy runs.
    pub(super) running: bool,
    /// Probes each of the four addresses, or returns `None` when Caddy
    /// holds no token.
    pub(super) probe: &'a dyn Fn() -> Option<Vec<(SocketAddr, bool)>>,
    /// Reports whether the installed relay is out of date.
    pub(super) stale: &'a dyn Fn() -> bool,
}

/// The sentence that says what an account can do while the jobs are not
/// all loaded.
const OPEN_PORTS: &str = "any account can then listen on ports 80 and 443 and receive requests for the names without a port, with their cookies";

/// Returns the `forward` row: launchd's state first, then, only with all
/// four jobs loaded and Caddy running, whether each address reaches this
/// Caddy, and then whether the installed relay is out of date.
pub(super) fn forward_row(facts: &Facts<'_>) -> CheckRow {
    let row = |state, detail: String| CheckRow::new("forward", state, detail);
    match facts.state {
        Forwarder::Absent => {
            return row(
                CheckState::Ok,
                "not installed, so the names carry the HTTPS port; `mxv proxy forward install` removes the port, with one password".to_owned(),
            );
        }
        Forwarder::SwitchedOff => {
            return row(
                CheckState::Missing,
                format!(
                    "switched off in Login Items, and {OPEN_PORTS}; switch mxv-forward on in System Settings, General, Login Items, or run `mxv proxy forward install` or `mxv proxy forward remove`"
                ),
            );
        }
        Forwarder::PartInstalled { loaded } => {
            return row(
                CheckState::Failed,
                format!(
                    "{loaded} of 4 jobs are loaded, and {OPEN_PORTS}; `mxv proxy forward install` finishes the install, or `mxv proxy forward remove` removes it"
                ),
            );
        }
        Forwarder::OtherSocket { socket } => {
            return row(
                CheckState::Failed,
                format!(
                    "the jobs pass connections to {}, outside {}; `mxv proxy forward install` points them here",
                    in_quotes(&socket.display()),
                    in_quotes(&facts.dir.display())
                ),
            );
        }
        Forwarder::Loaded => {}
    }
    if !facts.running {
        return row(
            CheckState::Missing,
            "installed; Caddy does not run, so ports 80 and 443 answer nothing; `mxv proxy start` starts it".to_owned(),
        );
    }
    let Some(probed) = (facts.probe)() else {
        return row(
            CheckState::Failed,
            "installed; the running Caddy holds no token for the probe; `mxv proxy stop` and `mxv proxy start` give it one".to_owned(),
        );
    };
    let silent: Vec<String> = probed
        .iter()
        .filter(|(_, answered)| !answered)
        .map(|(address, _)| address.to_string())
        .collect();
    if !silent.is_empty() {
        return row(
            CheckState::Failed,
            format!(
                "installed, and {} did not reach mxv's Caddy; `mxv proxy forward install` installs it again",
                silent.join(", ")
            ),
        );
    }
    if (facts.stale)() {
        return row(
            CheckState::Failed,
            "out of date: the installed relay's SHA-256 differs from the one this mxv ships; `mxv proxy forward install` replaces it, with one password".to_owned(),
        );
    }
    row(
        CheckState::Ok,
        "installed; ports 80 and 443 on 127.0.0.1 and ::1 reach mxv's Caddy".to_owned(),
    )
}

#[cfg(test)]
mod tests {
    use std::net::SocketAddr;
    use std::path::{Path, PathBuf};

    use super::{CheckState, Facts, Forwarder, forward_row};
    use crate::forward::{JOBS, Ports};

    fn all(answered: bool) -> Option<Vec<(SocketAddr, bool)>> {
        Some(
            JOBS.iter()
                .map(|job| (job.address(Ports::standard()), answered))
                .collect(),
        )
    }

    fn row(
        state: &Forwarder,
        running: bool,
        probed: Option<Vec<(SocketAddr, bool)>>,
        stale: bool,
    ) -> super::CheckRow {
        let probe = move || probed.clone();
        forward_row(&Facts {
            state,
            dir: Path::new("/state/mxv/proxy"),
            running,
            probe: &probe,
            stale: &move || stale,
        })
    }

    #[test]
    fn a_working_forwarder_is_ok_once_all_four_addresses_answer_with_the_token() {
        let found = row(&Forwarder::Loaded, true, all(true), false);
        assert_eq!(found.state, CheckState::Ok, "{found:?}");
    }

    #[test]
    fn a_missing_forwarder_does_not_fail_the_check_and_names_the_install() {
        let found = row(&Forwarder::Absent, true, all(true), false);
        assert_eq!(found.state, CheckState::Ok);
        assert!(
            found.detail.contains("`mxv proxy forward install`"),
            "{found:?}"
        );
    }

    #[test]
    fn switched_off_and_part_installed_jobs_say_that_another_account_can_take_the_ports() {
        for state in [
            Forwarder::SwitchedOff,
            Forwarder::PartInstalled { loaded: 2 },
        ] {
            let found = row(&state, true, all(true), false);
            assert_ne!(found.state, CheckState::Ok, "{found:?}");
            assert!(
                found
                    .detail
                    .contains("any account can then listen on ports 80 and 443"),
                "{found:?}"
            );
        }
    }

    #[test]
    fn the_launchd_state_is_reported_before_any_probe_runs() {
        let probe = || -> Option<Vec<(SocketAddr, bool)>> { panic!("the row probed") };
        let found = forward_row(&Facts {
            state: &Forwarder::PartInstalled { loaded: 1 },
            dir: Path::new("/state"),
            running: true,
            probe: &probe,
            stale: &|| false,
        });
        assert_eq!(found.state, CheckState::Failed);
    }

    #[test]
    fn jobs_for_another_state_directory_name_its_socket() {
        let found = row(
            &Forwarder::OtherSocket {
                socket: PathBuf::from("/other/http.sock"),
            },
            true,
            all(true),
            false,
        );
        assert_eq!(found.state, CheckState::Failed);
        assert!(found.detail.contains("/other/http.sock"), "{found:?}");
    }

    #[test]
    fn an_address_that_does_not_answer_with_the_token_fails_and_is_named() {
        let mut probed = all(true).unwrap();
        probed[3].1 = false;
        let found = row(&Forwarder::Loaded, true, Some(probed), false);
        assert_eq!(found.state, CheckState::Failed);
        assert!(found.detail.contains("[::1]:443"), "{found:?}");
    }

    #[test]
    fn an_out_of_date_relay_fails_and_names_the_install() {
        let found = row(&Forwarder::Loaded, true, all(true), true);
        assert_eq!(found.state, CheckState::Failed);
        assert!(found.detail.starts_with("out of date"), "{found:?}");
    }

    #[test]
    fn a_stopped_caddy_is_missing_while_the_jobs_are_loaded() {
        let found = row(&Forwarder::Loaded, false, all(true), false);
        assert_eq!(found.state, CheckState::Missing);
        assert!(found.detail.contains("`mxv proxy start`"), "{found:?}");
    }

    /// A launchd with all four jobs loaded, naming the sockets of `dir`.
    #[derive(Debug)]
    struct Loaded(PathBuf);

    impl crate::forward::Launchd for Loaded {
        fn print(&self, label: &str) -> Option<String> {
            let job = JOBS.iter().find(|job| job.label == label)?;
            Some(format!(
                "\targuments = {{\n\t\t/x\n\t\trelay\n\t\t--socket\n\t\t{}\n\t}}\n",
                job.socket(&self.0).display()
            ))
        }

        fn disabled(&self) -> Option<String> {
            Some(String::new())
        }
    }

    fn settings() -> crate::proxy::Settings {
        crate::proxy::Settings::new(PathBuf::from("/state/mxv"), PathBuf::from("/data/mxv"))
            .with_addresses(
                SocketAddr::from(([127, 0, 0, 1], 8080)),
                SocketAddr::from(([127, 0, 0, 1], 8443)),
            )
    }

    fn forwarded() -> crate::proxy::Proxy {
        let settings = settings();
        let dir = settings.dir();
        crate::proxy::Proxy::new(settings).with_launchd(std::sync::Arc::new(Loaded(dir)))
    }

    #[test]
    fn a_proxy_whose_forwarder_serves_gives_urls_without_a_port_and_holds_both_loopbacks() {
        let proxy = forwarded();
        assert_eq!(proxy.url_address().port(), 443);
        let mode = proxy.mode();
        assert!(mode.forwarded);
        let addresses: Vec<String> = mode
            .addresses(proxy.settings())
            .iter()
            .map(|(address, _)| address.to_string())
            .collect();
        assert_eq!(
            addresses,
            [
                "127.0.0.1:8080",
                "[::1]:8080",
                "127.0.0.1:8443",
                "[::1]:8443"
            ]
        );
    }

    #[test]
    fn a_proxy_without_the_forwarder_keeps_the_https_port_in_its_urls() {
        let proxy = crate::proxy::Proxy::new(settings());
        assert_eq!(proxy.url_address().port(), 8443);
        assert!(!proxy.mode().forwarded);
    }

    #[test]
    fn a_proxy_without_the_forwarder_holds_both_loopbacks_at_its_ported_numbers() {
        let proxy = crate::proxy::Proxy::new(settings());
        let addresses: Vec<String> = proxy
            .mode()
            .addresses(proxy.settings())
            .iter()
            .map(|(address, _)| address.to_string())
            .collect();
        assert_eq!(
            addresses,
            [
                "127.0.0.1:8080",
                "[::1]:8080",
                "127.0.0.1:8443",
                "[::1]:8443"
            ]
        );
    }

    #[test]
    fn socket_mode_serves_routes_on_the_sockets_and_redirects_the_ported_addresses() {
        let derived = crate::proxy::derive(vec![crate::proxy::Declared::new(
            "triage".parse().unwrap(),
            vec!["web".to_owned()],
            std::collections::BTreeMap::from([("web".to_owned(), 21001)]),
            std::collections::BTreeMap::new(),
            std::collections::BTreeMap::new(),
        )]);
        let config = super::super::caddy_config::render(
            &settings(),
            &derived.served,
            super::Listen::Sockets {
                token: Some("abc"),
                domain: "mxv.localhost",
            },
        );
        let servers = &config["apps"]["http"]["servers"];
        assert_eq!(
            servers["mxv-http"]["listen"][0],
            "unix//state/mxv/proxy/http.sock|0600"
        );
        assert_eq!(servers["mxv-http"]["automatic_https"]["disable"], true);
        assert_eq!(
            servers["mxv-https"]["listen"][0],
            "unix//state/mxv/proxy/https.sock|0600"
        );
        assert_eq!(
            servers["mxv-https"]["tls_connection_policies"][0],
            serde_json::json!({})
        );
        for server in ["mxv-http", "mxv-https"] {
            let routes = servers[server]["routes"].as_array().unwrap();
            assert_eq!(routes[0]["handle"][0]["body"], "abc", "{server}");
            assert_eq!(
                routes[1]["handle"][0]["handler"], "reverse_proxy",
                "{server}"
            );
        }
        let ported = &servers["mxv-ported"];
        assert_eq!(
            ported["listen"],
            serde_json::json!([
                "127.0.0.1:8080",
                "[::1]:8080",
                "127.0.0.1:8443",
                "[::1]:8443"
            ])
        );
        let redirect = &ported["routes"][0];
        assert_eq!(redirect["match"][0]["host"][0], "web.triage.mxv.localhost");
        assert_eq!(redirect["handle"][0]["status_code"], "307");
        assert_eq!(
            redirect["handle"][0]["headers"]["Location"][0],
            "{http.request.scheme}://{http.request.host}{http.request.uri}"
        );
        assert_eq!(
            redirect["handle"][0]["headers"]["Cache-Control"][0],
            "no-store"
        );
        assert!(redirect["handle"][0]["headers"].get("Set-Cookie").is_none());
        let other = &ported["routes"][1];
        assert!(other.get("match").is_none());
        assert_eq!(other["handle"][0]["status_code"], "404");
        assert!(config.get("logging").is_some());
        for server in ["mxv-http", "mxv-https", "mxv-ported"] {
            assert!(
                servers[server].get("logs").is_none(),
                "{server} logs requests"
            );
        }
    }

    #[test]
    fn socket_mode_holds_the_ported_addresses_with_no_route() {
        let config = super::super::caddy_config::render(
            &settings(),
            &[],
            super::Listen::Sockets {
                token: None,
                domain: "mxv.localhost",
            },
        );
        let ported = &config["apps"]["http"]["servers"]["mxv-ported"];
        assert_eq!(ported["listen"].as_array().unwrap().len(), 4);
        assert_eq!(ported["routes"][0]["handle"][0]["status_code"], "404");
    }
}
