use std::collections::BTreeMap;
use std::net::{Ipv4Addr, TcpListener};
use std::path::Path;

use super::super::hosts::{Resolution, Resolver};
use super::super::tests::{fake_caddy, workspace};
use super::super::{Proxy, Settings};
use super::CheckState;
use crate::store::Store;

#[derive(Debug)]
struct Fake(BTreeMap<&'static str, Resolution>);

impl Resolver for Fake {
    fn resolve(&self, name: &str) -> Resolution {
        self.0.get(name).copied().unwrap_or(Resolution::Unresolved)
    }
}

fn free() -> std::net::SocketAddr {
    TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .unwrap()
        .local_addr()
        .unwrap()
}

fn proxy(dir: &Path) -> Proxy {
    Proxy::new(
        Settings::new(dir.join("state"), dir.join("data"))
            .with_addresses(free(), free())
            .with_search(vec![dir.join("empty")]),
    )
}

fn state_of(check: &super::Check, name: &str) -> Vec<CheckState> {
    check
        .rows
        .iter()
        .filter(|row| row.name == name)
        .map(|row| row.state)
        .collect()
}

#[test]
fn a_caddy_with_an_unparseable_version_makes_the_caddy_row_missing() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path().join("records"));
    let caddy = fake_caddy(dir.path(), "devel");
    let proxy = Proxy::new(
        Settings::new(dir.path().join("state"), dir.path().join("data"))
            .with_addresses(free(), free())
            .with_caddy(Some(caddy)),
    );
    let check = proxy.check(&store, &Fake(BTreeMap::new())).unwrap();
    let row = check.rows.iter().find(|row| row.name == "caddy").unwrap();
    assert_eq!(row.state, CheckState::Missing);
    assert!(row.detail.contains("\"devel\""), "{}", row.detail);
    assert!(check.failing() >= 1);
}

#[test]
fn a_machine_with_nothing_set_up_misses_caddy_the_authority_and_a_running_proxy() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path().join("records"));
    let check = proxy(dir.path())
        .check(&store, &Fake(BTreeMap::new()))
        .unwrap();
    assert_eq!(state_of(&check, "caddy"), [CheckState::Missing]);
    assert_eq!(state_of(&check, "http"), [CheckState::Ok]);
    assert_eq!(state_of(&check, "https"), [CheckState::Ok]);
    assert_eq!(state_of(&check, "authority"), [CheckState::Missing]);
    assert_eq!(state_of(&check, "caddy runs"), [CheckState::Ok]);
    assert_eq!(state_of(&check, "hosts"), [CheckState::Ok]);
    assert_eq!(check.failing(), 2);
    let runs = check
        .rows
        .iter()
        .find(|row| row.name == "caddy runs")
        .unwrap();
    assert_eq!(runs.detail, "not needed until a workspace declares a route");
    let authority = check
        .rows
        .iter()
        .find(|row| row.name == "authority")
        .unwrap();
    assert_eq!(
        authority.detail,
        "not created yet; a person runs `mxv proxy install`"
    );
}

#[test]
fn a_held_address_fails_its_row_and_names_the_config_key() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path().join("records"));
    let held = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let address = held.local_addr().unwrap();
    let proxy = Proxy::new(
        Settings::new(dir.path().join("state"), dir.path().join("data"))
            .with_addresses(free(), address),
    );
    let check = proxy.check(&store, &Fake(BTreeMap::new())).unwrap();
    assert_eq!(state_of(&check, "https"), [CheckState::Failed]);
    let row = check.rows.iter().find(|row| row.name == "https").unwrap();
    assert!(row.detail.contains("is held by another process"), "{row:?}");
    assert!(row.detail.contains("proxy_https"), "{row:?}");
}

#[test]
fn an_extra_host_that_does_not_resolve_to_loopback_gets_a_row_with_the_line_to_add() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path().join("records"));
    workspace(
        &store,
        dir.path(),
        "triage",
        "ports = [\"web\"]\nroutes = [\"web\"]\n[processes.web]\nargv = [\"web\"]\nports = { PORT = \"web\" }\nlisten = \"web\"\nhosts = [\"local.app.example.com\", \"other.app.example.com\"]\n",
        &[("web", 21001)],
    );
    let fake = Fake(BTreeMap::from([(
        "other.app.example.com",
        Resolution::Loopback,
    )]));
    let check = proxy(dir.path()).check(&store, &fake).unwrap();
    assert_eq!(state_of(&check, "hosts"), [CheckState::Missing]);
    let row = check.rows.iter().find(|row| row.name == "hosts").unwrap();
    assert_eq!(
        row.detail,
        "local.app.example.com does not resolve to this machine; the mxv.toml of the workspace triage lists that name, and a line for it in /etc/hosts sends it to this machine for every program"
    );
    assert_eq!(
        row.notes,
        ["add this line to /etc/hosts: 127.0.0.1 local.app.example.com"]
    );
}

#[test]
fn a_stopped_caddy_is_missing_once_a_workspace_declares_a_route() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path().join("records"));
    workspace(
        &store,
        dir.path(),
        "triage",
        "ports = [\"web\"]\nroutes = [\"web\"]\n[processes.web]\nargv = [\"web\"]\nports = { PORT = \"web\" }\nlisten = \"web\"\n",
        &[("web", 21001)],
    );
    let check = proxy(dir.path())
        .check(&store, &Fake(BTreeMap::new()))
        .unwrap();
    assert_eq!(state_of(&check, "caddy runs"), [CheckState::Missing]);
}

#[test]
fn a_host_lookup_that_times_out_is_unknown_and_gives_no_line_to_add() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path().join("records"));
    workspace(
        &store,
        dir.path(),
        "triage",
        "ports = [\"web\"]\nroutes = [\"web\"]\n[processes.web]\nargv = [\"web\"]\nports = { PORT = \"web\" }\nlisten = \"web\"\nhosts = [\"slow.app.example.com\"]\n",
        &[("web", 21001)],
    );
    let fake = Fake(BTreeMap::from([(
        "slow.app.example.com",
        Resolution::TimedOut,
    )]));
    let check = proxy(dir.path()).check(&store, &fake).unwrap();
    assert_eq!(state_of(&check, "hosts"), [CheckState::Unknown]);
    let row = check.rows.iter().find(|row| row.name == "hosts").unwrap();
    assert!(row.detail.contains("did not finish"), "{row:?}");
    assert!(row.notes.is_empty());
}

#[test]
fn an_authority_whose_trust_the_system_cannot_report_is_unknown_and_does_not_fail_the_check() {
    let row = Proxy::trust_row(None);
    assert_eq!(row.state, CheckState::Unknown);
    assert!(row.detail.contains("cannot tell"), "{row:?}");
    assert!(row.detail.contains("`mxv proxy install` asks"), "{row:?}");
    let check = super::Check { rows: vec![row] };
    assert_eq!(check.failing(), 0);
    assert_eq!(Proxy::trust_row(Some(false)).state, CheckState::Missing);
    assert_eq!(Proxy::trust_row(Some(true)).state, CheckState::Ok);
}

#[test]
fn the_messages_about_an_address_and_a_program_name_the_config_file_of_the_settings() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path().join("records"));
    let held = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let address = held.local_addr().unwrap();
    let config = dir.path().join("xdg/mxv/config.toml");
    let proxy = Proxy::new(
        Settings::new(dir.path().join("state"), dir.path().join("data"))
            .with_addresses(free(), address)
            .with_config(config.clone())
            .with_search(vec![dir.path().join("empty")]),
    );
    let check = proxy.check(&store, &Fake(BTreeMap::new())).unwrap();
    let row = check.rows.iter().find(|row| row.name == "https").unwrap();
    assert!(
        row.detail.contains(&config.display().to_string()),
        "{row:?}"
    );
    assert!(!row.detail.contains("~/.config"), "{row:?}");
    let error = proxy.caddy().unwrap_err();
    assert!(error.to_string().contains("no working `caddy`"), "{error}");
    assert!(
        error.to_string().contains(&config.display().to_string()),
        "{error}"
    );
}

/// Answers every request on `proxy`'s admin socket with `body`, as a
/// Caddy that holds that configuration does.
fn serve(proxy: &Proxy, body: String) {
    use std::io::{Read as _, Write as _};
    let socket = proxy.settings.socket();
    std::fs::create_dir_all(socket.parent().unwrap()).unwrap();
    let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            let mut buffer = [0_u8; 1024];
            let _ = stream.read(&mut buffer);
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
}

fn routed(dir: &Path) -> (Store, Proxy) {
    let store = Store::new(dir.join("records"));
    workspace(
        &store,
        dir,
        "triage",
        "ports = [\"web\"]\nroutes = [\"web\"]\n[processes.web]\nargv = [\"web\"]\nports = { PORT = \"web\" }\nlisten = \"web\"\n",
        &[("web", 21001)],
    );
    (store, proxy(dir))
}

#[test]
fn a_caddy_that_holds_the_current_routes_is_ok_and_says_they_are_loaded() {
    let dir = tempfile::tempdir().unwrap();
    let (store, proxy) = routed(dir.path());
    let (found, _) = super::declared(&store, &crate::Host::mxv()).unwrap();
    let wanted = super::super::caddy_config::render(
        &proxy.settings,
        &crate::proxy::derive(found).served,
        super::super::caddy_config::Listen::Ports,
    );
    serve(&proxy, wanted.to_string());
    let check = proxy.check(&store, &Fake(BTreeMap::new())).unwrap();
    let row = check
        .rows
        .iter()
        .find(|row| row.name == "caddy runs")
        .unwrap();
    assert_eq!(row.state, CheckState::Ok, "{row:?}");
    assert!(row.detail.ends_with("1 route loaded"), "{row:?}");
}

#[test]
fn a_caddy_that_holds_other_routes_than_the_records_fails_and_names_the_start_command() {
    let dir = tempfile::tempdir().unwrap();
    let (store, proxy) = routed(dir.path());
    serve(&proxy, "{}".to_owned());
    let check = proxy.check(&store, &Fake(BTreeMap::new())).unwrap();
    let row = check
        .rows
        .iter()
        .find(|row| row.name == "caddy runs")
        .unwrap();
    assert_eq!(row.state, CheckState::Failed, "{row:?}");
    assert!(row.detail.contains("`mxv proxy start`"), "{row:?}");
    assert_eq!(check.failing(), 3);
}

#[test]
fn a_check_never_starts_caddy_or_creates_the_proxy_directory() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path().join("records"));
    proxy(dir.path())
        .check(&store, &Fake(BTreeMap::new()))
        .unwrap();
    assert!(!dir.path().join("state").exists());
}
