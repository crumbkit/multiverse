use std::path::Path;

use multiverse::Workspace;

use super::*;

/// A route's port, a container with a route and a database, a worker that
/// calls both, and services that mxv runs itself.
const MANIFEST: &str = r#"
ports = ["web", "api", "admin", "db"]
routes = ["web", "admin"]

[processes.web]
argv = ["web"]
ports = { PORT = "web", API_PORT = "api" }
listen = "web"

[processes.api]
argv = ["api"]
ports = { PORT = "api" }
listen = "api"

[processes.worker]
argv = ["worker"]
ports = { API_PORT = "api" }

[containers.store]
image = "acme/store:1"
ports = { 80 = "admin", 5432 = "db" }

[service.mail]
kind = "smtp"
"#;

/// Returns the addresses of the units `running` of [`MANIFEST`], whose ports
/// count from 20001 in name order, where the proxy serves `routes`.
fn found(routes: &[(&str, &str)], running: &[&str]) -> Addresses {
    let manifest = Manifest::parse(MANIFEST, Path::new("mxv.toml")).unwrap();
    let mut workspace: Workspace = crate::rows::tests::workspace(None);
    workspace.ports = ["admin", "api", "db", "mxv-smtp", "mxv-smtp-http", "web"]
        .into_iter()
        .zip(20001..)
        .map(|(name, port)| (name.to_owned(), port))
        .collect();
    let routes = routes
        .iter()
        .map(|(name, url)| ((*name).to_owned(), (*url).to_owned()))
        .collect();
    addresses_of(&workspace, &manifest, &routes, running)
}

#[test]
fn a_unit_has_the_address_of_its_own_ports_and_none_of_the_ports_that_it_calls() {
    let found = found(&[], &["web", "api", "worker"]);
    assert_eq!(found.of("web"), Some("http://127.0.0.1:20006"));
    assert_eq!(found.of("api"), Some("http://127.0.0.1:20002"));
    assert_eq!(found.of("worker"), None);
    assert_eq!(found.routes, Vec::<String>::new());
}

#[test]
fn a_route_that_the_proxy_serves_takes_the_place_of_the_port_behind_it() {
    let url = "https://web.triage.mxv.localhost";
    let found = found(&[("web", url)], &["web", "store"]);
    assert_eq!(found.of("web"), Some(url));
    assert_eq!(found.routes, [format!("web at {url}")]);
    // The proxy does not serve `admin`, such as when another workspace keeps
    // its host label.
    assert_eq!(
        found.of("store"),
        Some("http://127.0.0.1:20001, 127.0.0.1:20003")
    );
}

#[test]
fn a_mail_service_has_the_address_that_takes_mail_and_the_page_that_shows_it() {
    assert_eq!(
        found(&[], &["mxv-smtp"]).of("mxv-smtp"),
        Some("smtp://127.0.0.1:20004, http://127.0.0.1:20005")
    );
}

#[test]
fn a_unit_that_does_not_run_has_no_address() {
    assert_eq!(found(&[], &["api"]).of("web"), None);
}

#[test]
fn a_unit_that_waits_for_its_restart_has_no_address() {
    assert!(!answers(&ProcessState::Restarting, Some(false)));
    assert!(answers(&ProcessState::Starting { pid: None }, Some(false)));
    assert!(!answers(&ProcessState::Stopped, None));
}
