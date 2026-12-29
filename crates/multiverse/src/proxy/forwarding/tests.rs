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
    assert_eq!(
        found.detail,
        "out of date: the installed relay did not report the relay code of this mxv; `mxv proxy forward install` replaces it, with one password"
    );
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
