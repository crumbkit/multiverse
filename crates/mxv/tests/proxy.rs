//! End-to-end tests of `mxv proxy` and of the routes that `mxv up`,
//! `mxv down` and the other lifecycle verbs keep in line with the
//! workspaces. The first tests need no Caddy process: they meet the
//! refusals and warnings, and read the routes that the records declare. The
//! last tests start a real Caddy and run only when `MXV_CADDY_TESTS` is `1`;
//! they take the program from `MXV_CADDY_BIN`, or else from `PATH`. They
//! listen on high loopback ports and never trust the certificate authority.

#![cfg(test)]
#![expect(
    clippy::disallowed_methods,
    reason = "the tests read the real clock and the files and directories that they and the code under test write"
)]

#[path = "support/grants.rs"]
mod grants;
#[path = "support/listen.rs"]
mod listen;
#[path = "support/git.rs"]
mod support;
#[path = "support/terminal.rs"]
mod terminal;
#[path = "support/ports.rs"]
mod test_ports;

use std::fs;
use std::net::{Ipv4Addr, TcpListener};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::Value;
use snapbox::cmd::Command;
use tempfile::TempDir;

use crate::listen::listen;
use crate::support::{GIT_ENV, PATH, repository};
use crate::test_ports::PortBlock;

/// How long a test waits for Caddy to answer.
const MOST_WAIT: Duration = Duration::from_secs(30);

/// Writes `text` to the file at `path`.
fn write(path: &Path, text: &str) {
    #[expect(
        clippy::disallowed_methods,
        reason = "the test writes a file that a person would write"
    )]
    fs::write(path, text).unwrap();
}

/// Returns two loopback ports that nothing listens on now. It holds the first
/// while it asks for the second, so the two always differ.
fn two_free_ports() -> (u16, u16) {
    let held = [(); 2].map(|()| TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap());
    let [http, https] = held.map(|listener| listener.local_addr().unwrap().port());
    (http, https)
}

/// Reads the environment variable `name`, for the gate of the real-Caddy
/// tests.
fn variable(name: &str) -> Option<String> {
    #[expect(
        clippy::disallowed_methods,
        reason = "the real-Caddy tests are gated by a variable of the test run"
    )]
    std::env::var(name).ok()
}

/// A temporary directory with a repository, a workspace root and a state
/// directory.
struct Setup {
    /// The temporary directory.
    dir: TempDir,
    /// The block of ports that the config file names.
    ports: PortBlock,
}

impl Setup {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        repository(&dir.path().canonicalize().unwrap());
        let setup = Self {
            dir,
            ports: PortBlock::claim(),
        };
        setup.config(&[]);
        setup
    }

    fn root(&self) -> PathBuf {
        self.dir.path().canonicalize().unwrap()
    }

    /// Writes the config file with the port range and `lines`.
    fn config(&self, lines: &[String]) {
        let config = self.root().join("config/mxv/config.toml");
        fs::create_dir_all(config.parent().unwrap()).unwrap();
        let mut text = self.ports.config_line();
        for line in lines {
            text.push_str(line);
            text.push('\n');
        }
        write(&config, &text);
    }

    /// Points mxv at a Caddy program that does not exist, and at free high
    /// ports, so that no test binds port 80 or 443.
    fn without_caddy(&self) {
        let (http, https) = two_free_ports();
        self.config(&[
            "caddy = \"/nonexistent/caddy\"".to_owned(),
            format!("proxy_http = \"127.0.0.1:{http}\""),
            format!("proxy_https = \"127.0.0.1:{https}\""),
        ]);
    }

    /// Returns the HTTPS port that `without_caddy` wrote to the config file.
    fn https_port(&self) -> u16 {
        let text = fs::read_to_string(self.root().join("config/mxv/config.toml")).unwrap();
        let line = text
            .lines()
            .find(|line| line.starts_with("proxy_https"))
            .unwrap();
        line.trim_end_matches('"')
            .rsplit(':')
            .next()
            .unwrap()
            .parse()
            .unwrap()
    }

    /// Creates the workspace `name` with `manifest`.
    fn workspace(&self, name: &str, manifest: &str) {
        let (exit, document) = self.json(&["new", name, "--repo", "app"]);
        assert_eq!(exit, 0, "{document}");
        self.manifest(name, manifest);
    }

    /// Writes `manifest` in the checkout of the workspace `name`, as a move
    /// to another branch does. Nothing syncs the proxy.
    fn manifest(&self, name: &str, manifest: &str) {
        write(
            &self
                .root()
                .join("workspaces")
                .join(name)
                .join("app/mxv.toml"),
            manifest,
        );
    }

    fn command(&self, args: &[&str]) -> Command {
        grants::before(&self.root().join("state/mxv"), args);
        self.with_variables(Command::new(env!("CARGO_BIN_EXE_mxv")).args(args))
    }

    /// Returns `command` with only the variables of a run of `mxv`.
    fn with_variables(&self, command: Command) -> Command {
        let root = self.root();
        command
            .current_dir(&root)
            .env_clear()
            .env("PATH", PATH)
            .envs(GIT_ENV.iter().copied())
            .env("HOME", &root)
            .env("XDG_CONFIG_HOME", root.join("config"))
            .env("XDG_STATE_HOME", root.join("state"))
            .env("MXV_ROOT", root.join("workspaces"))
    }

    /// Runs `mxv` with `args` and `--json`, and returns the exit code, the
    /// document and standard error.
    fn json_and_errors(&self, args: &[&str]) -> (i32, Value, String) {
        let output = self.command(args).arg("--json").output().unwrap();
        let document = serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
            panic!(
                "{args:?} printed no JSON ({error}): {}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            )
        });
        (
            output.status.code().unwrap(),
            document,
            String::from_utf8_lossy(&output.stderr).into_owned(),
        )
    }

    /// Runs `mxv` with `args`, `--no-input` and `--json` at a
    /// pseudo-terminal, and returns the exit code and the document.
    fn at_terminal(&self, args: &[&str]) -> (i32, Value) {
        let mut words = vec![env!("CARGO_BIN_EXE_mxv").to_owned()];
        words.extend(args.iter().map(|&arg| arg.to_owned()));
        words.extend(["--no-input".to_owned(), "--json".to_owned()]);
        let output = self
            .with_variables(terminal::script(&words))
            .timeout(Duration::from_secs(60))
            .output()
            .unwrap_or_else(|error| panic!("{args:?} at a terminal: {error}"));
        let text = String::from_utf8_lossy(&output.stdout);
        let document = terminal::document(&format!("{args:?}"), &text);
        (output.status.code().unwrap(), document)
    }

    fn json(&self, args: &[&str]) -> (i32, Value) {
        let (exit, document, _) = self.json_and_errors(args);
        (exit, document)
    }

    /// Runs `mxv` with `args`, and returns the exit code, standard output
    /// and standard error.
    fn text(&self, args: &[&str]) -> (i32, String, String) {
        let output = self.command(args).output().unwrap();
        (
            output.status.code().unwrap(),
            String::from_utf8(output.stdout).unwrap(),
            String::from_utf8(output.stderr).unwrap(),
        )
    }

    /// Returns the rows of `mxv proxy status`.
    fn routes(&self) -> Vec<Value> {
        let (exit, document) = self.json(&["proxy", "status"]);
        assert_eq!(exit, 0, "{document}");
        document["data"].as_array().cloned().unwrap_or_default()
    }
}

impl Drop for Setup {
    /// Stops the proxy and every unit that a test left running.
    fn drop(&mut self) {
        let _ = self.json(&["proxy", "stop"]);
        let (_, listed) = self.json(&["list"]);
        for row in listed["data"].as_array().cloned().unwrap_or_default() {
            let _ = self.json(&["down", "-w", row["name"].as_str().unwrap_or_default()]);
        }
    }
}

/// Returns a manifest whose `web` unit serves HTTP on the port `web` and
/// whose route `web` points at it, and which declares the port `api`, which
/// has no route. The unit is the `listen` example, which answers every
/// request with the body `hello-from-web`.
fn site() -> String {
    format!(
        r#"ports = ["web", "api"]
routes = ["web"]

[processes.web]
argv = ["{listen}", "hello-from-web"]
ports = {{ PORT = "web" }}
listen = "web"
ready = {{ timeout_seconds = 20 }}
"#,
        listen = listen()
    )
}

/// Returns a manifest with a route and no unit that listens on its port.
fn unlistened() -> String {
    r#"ports = ["web-ui"]
routes = ["web-ui"]

[processes.idle]
argv = ["sleep", "60"]
"#
    .to_owned()
}

#[test]
fn trust_without_a_terminal_refuses_and_names_the_person_to_ask() {
    let setup = Setup::new();
    let (exit, document, errors) = setup.json_and_errors(&["proxy", "trust"]);
    assert_eq!(exit, 1, "{document}{errors}");
    let text = document.to_string();
    assert!(text.contains("mxv::proxy::trust_needs_person"), "{text}");
    assert!(text.contains("mxv proxy trust"), "{text}");
}

#[test]
fn status_says_the_proxy_does_not_run_when_no_workspace_declares_a_route() {
    let setup = Setup::new();
    setup.workspace("plain", "ports = [\"api\"]\n");
    let (exit, text, _) = setup.text(&["proxy", "status"]);
    assert_eq!(exit, 0, "{text}");
    assert!(
        text.contains(
            "proxy: not running; no workspace declares a route, and `mxv up` starts it when one does"
        ),
        "{text}"
    );
}

#[test]
fn up_warns_that_caddy_is_missing_and_still_starts_the_unit() {
    let setup = Setup::new();
    setup.without_caddy();
    setup.workspace("reading-list", &site());
    let (exit, document, errors) = setup.json_and_errors(&["up", "-w", "reading-list"]);
    assert_eq!(exit, 0, "{document}{errors}");
    assert_eq!(document["data"][0]["state"], "running");
    assert!(
        errors.contains("mxv could not serve the routes of reading-list"),
        "{errors}"
    );
    assert!(
        errors.contains("error code: mxv::proxy::caddy_missing"),
        "{errors}"
    );
}

#[test]
fn up_warns_that_an_address_is_held_and_still_starts_the_unit() {
    let setup = Setup::new();
    let holder = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let held = holder.local_addr().unwrap();
    setup.config(&[format!("proxy_http = \"{held}\"")]);
    setup.workspace("reading-list", &site());
    let (exit, document, errors) = setup.json_and_errors(&["up", "-w", "reading-list"]);
    assert_eq!(exit, 0, "{document}{errors}");
    assert!(
        errors.contains(&format!("because {held}, which `proxy_http` in"))
            && errors.contains("is held by another process"),
        "{errors}"
    );
    assert!(
        errors.contains("error code: mxv::proxy::port_held"),
        "{errors}"
    );
}

#[test]
fn status_lists_the_route_of_a_stopped_workspace_with_its_unit_state() {
    let setup = Setup::new();
    setup.without_caddy();
    setup.workspace("triage", &site());
    let (exit, _, _) = setup.json_and_errors(&["up", "-w", "triage"]);
    assert_eq!(exit, 0);
    let (exit, _) = setup.json(&["down", "-w", "triage"]);
    assert_eq!(exit, 0);
    let routes = setup.routes();
    assert_eq!(routes.len(), 1, "{routes:?}");
    assert_eq!(routes[0]["route"], "web");
    assert_eq!(routes[0]["workspace"], "triage");
    assert_eq!(
        routes[0]["url"],
        format!("https://web.triage.mxv.localhost:{}", setup.https_port())
    );
    assert_eq!(routes[0]["unit"], "web");
    assert_eq!(routes[0]["state"], "stopped");
    let (_, text, _) = setup.text(&["proxy", "status"]);
    assert!(
        text.contains("proxy: not running, although 1 route exists\n"),
        "{text}"
    );
    let (_, status) = setup.json(&["proxy", "status"]);
    assert_eq!(start_step(&status), "mxv proxy start");
}

/// Returns the command line of the next step of `document`, or nothing.
fn start_step(document: &Value) -> &str {
    document["next"][0]["commands"][0]["call"]
        .as_str()
        .unwrap_or_default()
}

#[test]
fn a_real_caddy_is_started_by_the_step_of_the_status_that_finds_it_stopped() {
    let Some(real) = real() else { return };
    let setup = Setup::new();
    real.configure(&setup);
    setup.served_and_stopped(&real, "reading-list");
    let (exit, document) = setup.json(&["proxy", "stop"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(start_step(&document), "mxv proxy start", "{document}");
    let (_, status) = setup.json(&["proxy", "status"]);
    let words: Vec<&str> = start_step(&status).split(' ').skip(1).collect();
    let (exit, document) = setup.json(&words);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(document["summary"]["running"], true, "{document}");
    assert_eq!(start_step(&document), "", "{document}");
    real.wait_for("https", "web.reading-list.mxv.localhost", "502");
    setup.json(&["proxy", "stop"]);
}

#[test]
fn a_route_that_no_unit_listens_on_says_so() {
    let setup = Setup::new();
    setup.without_caddy();
    setup.workspace("triage", &unlistened());
    let (exit, _, _) = setup.json_and_errors(&["up", "-w", "triage"]);
    assert_eq!(exit, 0);
    let routes = setup.routes();
    assert_eq!(routes[0]["unit"], Value::Null);
    assert_eq!(routes[0]["state"], "no unit listens on web-ui");
}

#[test]
fn two_workspaces_that_make_one_host_label_serve_the_first_and_shadow_the_second() {
    let setup = Setup::new();
    setup.without_caddy();
    setup.workspace("my_notes", &site());
    setup.workspace("my.notes", &site());
    for name in ["my_notes", "my.notes"] {
        let (exit, _, _) = setup.json_and_errors(&["up", "-w", name]);
        assert_eq!(exit, 0);
    }
    let routes = setup.routes();
    let served = routes
        .iter()
        .find(|row| row["workspace"] == "my.notes")
        .unwrap();
    let shadowed = routes
        .iter()
        .find(|row| row["workspace"] == "my_notes")
        .unwrap();
    assert_eq!(
        served["url"],
        format!("https://web.my-notes.mxv.localhost:{}", setup.https_port())
    );
    assert_eq!(shadowed["url"], "(not served)");
    assert!(
        shadowed["notes"][0].as_str().unwrap().contains(
            "my_notes and my.notes both map to the host label my-notes; my.notes serves it"
        ),
        "{shadowed}"
    );
}

#[test]
fn the_shadowing_note_names_the_host_label_of_a_route_whose_name_is_not_one() {
    let setup = Setup::new();
    setup.without_caddy();
    let manifest = site()
        .replace("\"web\", \"api\"", "\"api_v2\"")
        .replace("routes = [\"web\"]", "routes = [\"api_v2\"]")
        .replace("\"web\"", "\"api_v2\"")
        .replace("processes.web", "processes.api_v2");
    setup.workspace("my_notes", &manifest);
    setup.workspace("my.notes", &manifest);
    for name in ["my_notes", "my.notes"] {
        let (exit, _, _) = setup.json_and_errors(&["up", "-w", name]);
        assert_eq!(exit, 0);
    }
    let routes = setup.routes();
    let shadowed = routes
        .iter()
        .find(|row| row["workspace"] == "my_notes")
        .unwrap();
    assert_eq!(shadowed["route"], "api_v2");
    assert!(
        shadowed["notes"][0].as_str().unwrap().contains(
            "my_notes and my.notes both map to the host label my-notes; my.notes serves it"
        ),
        "{shadowed}"
    );
}

/// Returns a manifest whose unit `web` serves the route `web`, lists the
/// extra host name `host`, and records its proxy variables in `proxy.txt`
/// in its checkout.
fn hosted(host: &str) -> String {
    format!(
        r#"ports = ["web"]
routes = ["web"]

[processes.web]
argv = ["sh", "-c", "echo \"$MXV_URL $MXV_DOMAIN $MXV_HOST_WEB\" > proxy.txt && exec sleep 60"]
ports = {{ PORT = "web" }}
listen = "web"
ready = {{ timeout_seconds = 1 }}
hosts = ["{host}"]
"#
    )
}

#[test]
fn a_unit_receives_the_proxy_names_of_its_workspace_in_its_environment() {
    let setup = Setup::new();
    setup.without_caddy();
    setup.workspace("triage", &hosted("app.localhost"));
    let (exit, _, errors) = setup.json_and_errors(&["up", "-w", "triage"]);
    let _ = errors;
    assert!(exit == 0 || exit == 1);
    let file = setup.root().join("workspaces/triage/app/proxy.txt");
    let deadline = Instant::now() + MOST_WAIT;
    while !file.exists() && Instant::now() < deadline {
        #[expect(
            clippy::disallowed_methods,
            reason = "the test polls for a file that the unit writes"
        )]
        std::thread::sleep(Duration::from_millis(100));
    }
    let port = setup.https_port();
    assert_eq!(
        fs::read_to_string(&file).unwrap().trim(),
        format!(
            "https://web.triage.mxv.localhost:{port} triage.mxv.localhost web.triage.mxv.localhost"
        )
    );
}

#[test]
fn status_lists_the_extra_host_names_under_the_route() {
    let setup = Setup::new();
    setup.without_caddy();
    setup.workspace("triage", &hosted("app.localhost"));
    let (exit, _, _) = setup.json_and_errors(&["up", "-w", "triage"]);
    assert!(exit == 0 || exit == 1);
    let routes = setup.routes();
    assert_eq!(
        routes[0]["notes"][0],
        format!("https://app.localhost:{}", setup.https_port())
    );
}

#[test]
fn status_names_the_workspace_that_serves_an_extra_host_name_that_two_list() {
    let setup = Setup::new();
    setup.without_caddy();
    setup.workspace("alpha", &hosted("app.localhost"));
    setup.workspace("beta", &hosted("app.localhost"));
    for name in ["alpha", "beta"] {
        let (exit, _, _) = setup.json_and_errors(&["up", "-w", name]);
        assert!(exit == 0 || exit == 1);
    }
    let routes = setup.routes();
    let beta = routes
        .iter()
        .find(|row| row["workspace"] == "beta")
        .unwrap();
    assert!(
        beta["notes"][0]
            .as_str()
            .unwrap()
            .contains("app.localhost is not served for beta; alpha lists it too and serves it"),
        "{beta}"
    );
}

#[test]
fn check_without_caddy_prints_a_row_for_each_check_and_fails_with_its_code() {
    let setup = Setup::new();
    setup.without_caddy();
    let (exit, text, errors) = setup.text(&["proxy", "check"]);
    assert_eq!(exit, 1, "{text}{errors}");
    for row in ["caddy", "http", "https", "authority", "caddy runs", "hosts"] {
        assert!(text.contains(row), "{row}: {text}");
    }
    assert!(text.contains("no extra host names"), "{text}");
    assert!(errors.contains("mxv::proxy::check_failed"), "{errors}");
    // A Mac adds the forwarder's row, which reads the machine's launchd, so
    // only the count of rows is fixed there.
    if cfg!(target_os = "macos") {
        assert!(text.contains("forward"), "{text}");
        assert!(errors.contains(" of 7 proxy checks failed"), "{errors}");
    } else {
        assert!(errors.contains("2 of 6 proxy checks failed"), "{errors}");
    }
    assert!(
        !setup.root().join("state/mxv/proxy").exists(),
        "a check created the proxy directory"
    );
}

#[test]
fn check_reports_an_address_that_another_process_holds() {
    let setup = Setup::new();
    let holder = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let held = holder.local_addr().unwrap();
    setup.config(&[format!("proxy_https = \"{held}\"")]);
    let (exit, printed, _) = setup.text(&["proxy", "check", "--json"]);
    assert_eq!(exit, 1, "{printed}");
    let document: Value = serde_json::from_str(printed.lines().next().unwrap()).unwrap();
    let rows = document["data"].as_array().unwrap();
    let https = rows.iter().find(|row| row["check"] == "https").unwrap();
    assert_eq!(https["state"], "failed");
    let config = setup.root().join("config/mxv/config.toml");
    assert!(
        https["detail"]
            .as_str()
            .unwrap()
            .contains(&config.display().to_string()),
        "the row names the config file under XDG_CONFIG_HOME: {https}"
    );
    assert!(
        https["detail"]
            .as_str()
            .unwrap()
            .contains(&format!("{held} is held by another process")),
        "{https}"
    );
}

#[test]
fn install_without_caddy_refuses_with_the_missing_caddy_code() {
    let setup = Setup::new();
    setup.without_caddy();
    let (exit, document, _) = setup.json_and_errors(&["proxy", "install"]);
    assert_eq!(exit, 1, "{document}");
    assert!(
        document.to_string().contains("mxv::proxy::caddy_missing"),
        "{document}"
    );
    // Only a person installs a program or says where the proxy's is.
    for step in [&document["recovery"], &document["alternatives"][0]] {
        assert_eq!(
            step["then"],
            serde_json::json!({"kind": "terminal", "call": "mxv proxy install"}),
            "{document}"
        );
    }
}

#[test]
fn a_caddy_that_ends_at_its_start_names_the_file_that_holds_its_output() {
    let setup = Setup::new();
    let caddy = setup.root().join("caddy");
    write(
        &caddy,
        "#!/bin/sh\n[ \"$1\" = version ] && { echo 'v2.10.0 h1:x'; exit 0; }\necho 'no such module'\nexit 3\n",
    );
    let mode = std::os::unix::fs::PermissionsExt::from_mode(0o755);
    fs::set_permissions(&caddy, mode).unwrap();
    let (http, https) = two_free_ports();
    setup.config(&[
        format!("caddy = {caddy:?}"),
        format!("proxy_http = \"127.0.0.1:{http}\""),
        format!("proxy_https = \"127.0.0.1:{https}\""),
    ]);

    let (exit, document, _) = setup.json_and_errors(&["proxy", "install"]);

    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["code"], "mxv::proxy::start_failed", "{document}");
    let message = document["message"].as_str().unwrap();
    assert!(message.contains("it exited with status 3; its log is \""));
    assert!(!message.contains("mxv logs"), "{message}");
    let log = message.rsplit('"').nth(1).unwrap();
    let text = fs::read_to_string(log).unwrap_or_else(|error| panic!("{log}: {error}"));
    assert!(text.contains("no such module"), "{text}");
    let step = &document["recovery"];
    assert!(step["repair"].as_str().unwrap().contains("the log which"));
    assert_eq!(step["then"]["call"], "mxv proxy install", "{document}");
}

/// A program that stands in for Caddy. It listens on its HTTP address and on
/// its admin socket, and writes its process id to the file `pid` beside it.
/// It keeps the configuration that it started with or loaded last, and returns
/// it to every other request. It refuses every admin request while the file
/// `mute` is beside it and every load while `refuse` is, and it never replies
/// while `silent` is.
const FAKE_CADDY: &str = r#"#!/usr/bin/perl
use strict;
use IO::Socket::INET;
use IO::Socket::UNIX;
use FindBin;
if ($ARGV[0] eq 'version') { print "v2.8.4 h1:x\n"; exit 0; }
open(my $file, '<', $ARGV[2]) or die;
my $config = join('', <$file>);
my ($path) = $config =~ m{"unix/([^"|]+)};
my $http = IO::Socket::INET->new(LocalAddr => '127.0.0.1:HTTP', Listen => 5, ReuseAddr => 1) or die;
my $admin = IO::Socket::UNIX->new(Local => $path, Listen => 5) or die;
open(my $pid, '>', "$FindBin::Bin/pid") or die;
print $pid $$;
close($pid);
$| = 1;
$SIG{PIPE} = 'IGNORE';
print STDERR "serving initial configuration\n";
print "serving initial configuration\n";
my @held;
while (my $client = $admin->accept()) {
    if (-e "$FindBin::Bin/silent") { push @held, $client; next; }
    my ($seen, $head, $sent) = ('', '', '');
    while (sysread($client, $seen, 1 << 16, length $seen)) {
        next unless $seen =~ /\r\n\r\n/;
        ($head, $sent) = split /\r\n\r\n/, $seen, 2;
        my $length = $head =~ /Content-Length: (\d+)/ ? $1 : 0;
        last if length $sent >= $length;
    }
    my $load = $head =~ /^POST/;
    my ($status, $body) = ('200 OK', $config);
    if (-e "$FindBin::Bin/mute" || ($load && -e "$FindBin::Bin/refuse")) {
        ($status, $body) = ('403 Forbidden', 'host not allowed');
    } elsif ($load) {
        ($config, $body) = ($sent, '');
    }
    print $client "HTTP/1.1 $status\r\nConnection: close\r\n\r\n$body";
    close($client);
}
"#;

/// The stand-in for Caddy of one test.
struct FakeCaddy {
    /// The directory of the program and its files.
    dir: PathBuf,
    /// The HTTP port, on which the program listens.
    http: u16,
}

impl FakeCaddy {
    /// Writes the program and the config that points `setup` at it, and
    /// starts a workspace that declares a route.
    fn new(setup: &Setup, mute: bool) -> Self {
        let dir = setup.root().join("caddy");
        fs::create_dir_all(&dir).unwrap();
        let (http, https) = two_free_ports();
        let program = dir.join("caddy");
        write(&program, &FAKE_CADDY.replace("HTTP'", &format!("{http}'")));
        let mode = std::os::unix::fs::PermissionsExt::from_mode(0o755);
        fs::set_permissions(&program, mode).unwrap();
        setup.config(&[
            format!("caddy = {program:?}"),
            format!("proxy_http = \"127.0.0.1:{http}\""),
            format!("proxy_https = \"127.0.0.1:{https}\""),
        ]);
        let fake = Self { dir, http };
        if mute {
            fake.mute();
        }
        setup.workspace("reading-list", &unlistened());
        fake
    }

    /// Makes the program refuse every admin request from now on.
    fn mute(&self) {
        write(&self.dir.join("mute"), "");
    }

    /// Makes the program refuse every load from now on, and keep serving
    /// what it loaded before.
    fn refuse_loads(&self) {
        write(&self.dir.join("refuse"), "");
    }

    /// Makes the program accept every admin request from now on and never
    /// reply.
    fn silence(&self) {
        write(&self.dir.join("silent"), "");
    }

    /// Makes the program reply again, so the end of the test can stop it
    /// without a wait.
    fn speak(&self) {
        fs::remove_file(self.dir.join("silent")).unwrap();
    }

    /// Asserts that the program ran, and that its process is gone and its
    /// HTTP address free.
    fn assert_gone(&self) {
        let pid = fs::read_to_string(self.dir.join("pid")).unwrap();
        let alive = Command::new("kill").args(["-0", &pid]).output().unwrap();
        assert!(!alive.status.success(), "process {pid} still runs");
        TcpListener::bind((Ipv4Addr::LOCALHOST, self.http)).unwrap();
    }
}

#[test]
fn a_caddy_that_refuses_its_first_load_is_stopped_and_its_answer_is_shown() {
    let setup = Setup::new();
    let fake = FakeCaddy::new(&setup, true);
    let (exit, document, errors) = setup.json_and_errors(&["up", "-w", "reading-list"]);
    assert_eq!(exit, 0, "{document}{errors}");
    assert!(
        errors.contains("error code: mxv::proxy::load_failed"),
        "{errors}"
    );
    assert!(errors.contains("host not allowed"), "{errors}");
    fake.assert_gone();

    let (exit, document, _) = setup.json_and_errors(&["proxy", "start"]);
    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["code"], "mxv::proxy::load_failed", "{document}");
    fake.assert_gone();
}

/// Returns [`site`] with a unit `worker` that has no address, so a test can
/// start one unit without the one that the route needs.
fn site_and_worker() -> String {
    format!(
        "{}\n[processes.worker]\nargv = [\"sleep\", \"60\"]\n",
        site()
    )
}

/// Returns the host port that the workspace `name` holds for `web`.
fn web_port(setup: &Setup, name: &str) -> u64 {
    let (_, shown) = setup.json(&["show", name]);
    shown["data"][0]["ports"]["web"].as_u64().unwrap()
}

#[test]
fn the_address_of_a_unit_is_its_route_while_the_proxy_serves_it_and_its_own_port_otherwise() {
    let setup = Setup::new();
    let _fake = FakeCaddy::new(&setup, false);
    setup.workspace("triage", &site_and_worker());
    let route = format!("https://web.triage.mxv.localhost:{}", setup.https_port());
    let served = format!("mxv serves web at {route}.\n");

    // The table of this start does not hold the unit behind the route.
    let (exit, table, errors) = setup.text(&["up", "-w", "triage", "worker"]);
    assert_eq!(exit, 0, "{table}{errors}");
    assert_eq!(table, "NAME    STATE\nworker  running\n");
    assert!(errors.contains(&served), "{errors}");

    let (exit, table, errors) = setup.text(&["up", "-w", "triage"]);
    assert_eq!(exit, 0, "{table}{errors}");
    let row = format!("web     running  {route}\n");
    assert!(table.contains(&row), "{table}");
    assert!(!errors.contains("mxv serves"), "{errors}");
    let (_, status, _) = setup.text(&["status", "-w", "triage"]);
    assert!(status.contains(&row), "{status}");

    for flags in [&["--json"][..], &["--long"], &["--fields", "name"]] {
        let (_, _, errors) = setup.text(&[&["up", "-w", "triage"], flags].concat());
        assert!(errors.contains(&served), "{flags:?}: {errors}");
    }

    let (exit, document) = setup.json(&["proxy", "stop"]);
    assert_eq!(exit, 0, "{document}");
    let (_, status, _) = setup.text(&["status", "-w", "triage"]);
    let port = web_port(&setup, "triage");
    assert!(
        status.contains(&format!("web     running  http://127.0.0.1:{port}\n")),
        "{status}"
    );
}

#[test]
fn a_unit_whose_host_label_another_workspace_keeps_has_the_address_of_its_own_port() {
    let setup = Setup::new();
    let _fake = FakeCaddy::new(&setup, false);
    for name in ["my_notes", "my.notes"] {
        setup.workspace(name, &site());
        let (exit, table, errors) = setup.text(&["up", "-w", name]);
        assert_eq!(exit, 0, "{table}{errors}");
    }
    let route = format!("https://web.my-notes.mxv.localhost:{}", setup.https_port());
    let port = web_port(&setup, "my_notes");
    for (name, address) in [
        ("my.notes", route),
        ("my_notes", format!("http://127.0.0.1:{port}")),
    ] {
        let (_, status, _) = setup.text(&["status", "-w", name]);
        assert!(
            status.contains(&format!("web   running  {address}\n")),
            "{name}: {status}"
        );
    }
}

/// Asserts that the table `table` gives the unit `web` of the workspace
/// `name` the address of its own port.
fn assert_own_port(setup: &Setup, name: &str, table: &str) {
    let port = web_port(setup, name);
    assert!(
        table.contains(&format!("web   running  http://127.0.0.1:{port}\n")),
        "{name}: {table}"
    );
}

#[test]
fn a_host_that_caddy_still_forwards_to_another_workspace_is_no_address() {
    let setup = Setup::new();
    let _fake = FakeCaddy::new(&setup, false);
    for name in ["my_notes", "my.notes"] {
        setup.workspace(name, &site());
        let (exit, table, errors) = setup.text(&["up", "-w", name]);
        assert_eq!(exit, 0, "{table}{errors}");
    }
    // `my.notes` no longer declares the route, so the files on disk give the
    // host label to `my_notes`, and Caddy still forwards it to `my.notes`.
    setup.manifest("my.notes", &site().replace("routes = [\"web\"]\n", ""));
    for name in ["my_notes", "my.notes"] {
        let (_, table, _) = setup.text(&["status", "-w", name]);
        assert_own_port(&setup, name, &table);
    }
}

#[test]
fn a_route_that_caddy_refused_to_load_is_no_address() {
    let setup = Setup::new();
    let fake = FakeCaddy::new(&setup, false);
    setup.workspace("my_notes", &site());
    let (exit, table, errors) = setup.text(&["up", "-w", "my_notes"]);
    assert_eq!(exit, 0, "{table}{errors}");
    fake.refuse_loads();
    setup.workspace("my.notes", &site());
    let (exit, table, errors) = setup.text(&["up", "-w", "my.notes"]);
    assert_eq!(exit, 0, "{table}{errors}");
    assert!(errors.contains("mxv::proxy::load_failed"), "{errors}");
    assert_own_port(&setup, "my.notes", &table);
}

#[test]
fn a_route_that_the_manifest_gained_after_the_start_is_no_address() {
    let setup = Setup::new();
    let _fake = FakeCaddy::new(&setup, false);
    setup.workspace("triage", &site().replace("routes = [\"web\"]\n", ""));
    for name in ["reading-list", "triage"] {
        let (exit, table, errors) = setup.text(&["up", "-w", name]);
        assert_eq!(exit, 0, "{table}{errors}");
    }
    setup.manifest("triage", &site());
    let (_, table, _) = setup.text(&["status", "-w", "triage"]);
    assert_own_port(&setup, "triage", &table);
}

#[test]
fn a_caddy_that_never_replies_delays_status_briefly_and_never_fails_it() {
    let setup = Setup::new();
    let fake = FakeCaddy::new(&setup, false);
    setup.workspace("triage", &site());
    let (exit, table, errors) = setup.text(&["up", "-w", "triage"]);
    assert_eq!(exit, 0, "{table}{errors}");
    fake.silence();
    let begun = Instant::now();
    let (exit, table, errors) = setup.text(&["status", "-w", "triage"]);
    let took = begun.elapsed();
    fake.speak();
    assert_eq!(exit, 0, "{table}{errors}");
    assert_own_port(&setup, "triage", &table);
    assert!(took < Duration::from_secs(6), "{took:?}");
}

#[test]
fn up_without_caddy_prints_the_units_own_port_as_its_address() {
    let setup = Setup::new();
    setup.without_caddy();
    setup.workspace("triage", &site());
    let (exit, table, errors) = setup.text(&["up", "-w", "triage"]);
    assert_eq!(exit, 0, "{table}{errors}");
    let port = web_port(&setup, "triage");
    assert_eq!(
        table,
        format!("NAME  STATE    ADDRESS\nweb   running  http://127.0.0.1:{port}\n")
    );
    assert!(errors.contains("mxv::proxy::caddy_missing"), "{errors}");
}

#[test]
fn an_address_that_mxvs_own_silent_caddy_holds_names_the_stop_that_frees_it() {
    let setup = Setup::new();
    let fake = FakeCaddy::new(&setup, false);
    let (exit, document, errors) = setup.json_and_errors(&["up", "-w", "reading-list"]);
    assert_eq!(exit, 0, "{document}{errors}");
    assert!(!errors.contains("mxv::proxy::"), "{errors}");
    fake.mute();

    let (exit, document, _) = setup.json_and_errors(&["proxy", "start"]);
    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["code"], "mxv::proxy::port_held", "{document}");
    let message = document["message"].as_str().unwrap();
    assert!(message.contains("mxv's own Caddy, process "), "{message}");
    assert!(
        document["recovery"].to_string().contains("mxv proxy stop"),
        "{document}"
    );
    let (_, check, _) = setup.text(&["proxy", "check"]);
    for row in ["http ", "caddy runs"] {
        let line = check.lines().find(|line| line.contains(row));
        let line = line.unwrap_or_else(|| panic!("no row {row}: {check}"));
        assert!(line.contains("`mxv proxy stop` stops it"), "{line}");
    }

    let (exit, document) = setup.json(&["proxy", "stop"]);
    assert_eq!(exit, 0, "{document}");
    fake.assert_gone();
}

#[test]
fn a_start_that_fails_leaves_a_caddy_that_an_earlier_command_started() {
    let setup = Setup::new();
    let fake = FakeCaddy::new(&setup, false);
    let (exit, document, errors) = setup.json_and_errors(&["up", "-w", "reading-list"]);
    assert_eq!(exit, 0, "{document}{errors}");
    let pid = fs::read_to_string(fake.dir.join("pid")).unwrap();
    fake.mute();
    // Other listen addresses are free, so the start gets as far as phase,
    // which runs this Caddy already.
    let (http, https) = two_free_ports();
    setup.config(&[
        format!("caddy = {:?}", fake.dir.join("caddy")),
        format!("proxy_http = \"127.0.0.1:{http}\""),
        format!("proxy_https = \"127.0.0.1:{https}\""),
    ]);

    let (exit, document, _) = setup.json_and_errors(&["proxy", "start"]);
    assert_eq!(exit, 1, "{document}");
    assert_eq!(document["code"], "mxv::proxy::start_failed", "{document}");
    let alive = Command::new("kill").args(["-0", &pid]).output().unwrap();
    assert!(alive.status.success(), "process {pid} was stopped");

    let (exit, document) = setup.json(&["proxy", "stop"]);
    assert_eq!(exit, 0, "{document}");
    fake.assert_gone();
}

#[test]
fn down_of_a_workspace_with_no_routes_leaves_no_proxy_files() {
    let setup = Setup::new();
    setup.workspace("plain", "ports = [\"api\"]\n");
    let (exit, _) = setup.json(&["down", "-w", "plain"]);
    assert_eq!(exit, 0);
    assert!(!setup.root().join("state/mxv/proxy").exists());
}

#[test]
fn an_undeclared_route_fails_up_with_the_manifest_code() {
    let setup = Setup::new();
    setup.workspace("bad", "ports = [\"api\"]\nroutes = [\"web\"]\n");
    let (exit, document, errors) = setup.json_and_errors(&["up", "-w", "bad"]);
    assert_ne!(exit, 0, "{document}{errors}");
    assert!(
        document.to_string().contains("mxv::manifest::invalid"),
        "{document}"
    );
}

/// What a real-Caddy test holds: the program and the two ports.
struct Real {
    /// The path of the program.
    caddy: String,
    /// The HTTP port.
    http: u16,
    /// The HTTPS port.
    https: u16,
}

/// Returns the real Caddy to test with, or `None` when `MXV_CADDY_TESTS` is
/// not `1`, which is the case of the pull request lane.
fn real() -> Option<Real> {
    (variable("MXV_CADDY_TESTS").as_deref() == Some("1")).then(|| {
        let (http, https) = two_free_ports();
        Real {
            caddy: variable("MXV_CADDY_BIN").unwrap_or_else(|| "caddy".to_owned()),
            http,
            https,
        }
    })
}

impl Real {
    /// Writes the config that points mxv at this Caddy and these ports.
    fn configure(&self, setup: &Setup) {
        setup.config(&[
            format!("caddy = \"{}\"", self.caddy),
            format!("proxy_http = \"127.0.0.1:{}\"", self.http),
            format!("proxy_https = \"127.0.0.1:{}\"", self.https),
        ]);
    }

    /// Asks `curl` for `host` over `scheme`, resolving the name to the
    /// loopback address, and returns the status code and the body. HTTPS
    /// does not verify the certificate, so no root is trusted.
    fn get(&self, scheme: &str, host: &str) -> (String, String) {
        let port = if scheme == "https" {
            self.https
        } else {
            self.http
        };
        let output = Command::new("curl")
            .args([
                "-sk",
                "--max-time",
                "5",
                "--resolve",
                &format!("{host}:{port}:127.0.0.1"),
                "-w",
                "\n%{http_code}",
                &format!("{scheme}://{host}:{port}/"),
            ])
            .env("PATH", PATH)
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&output.stdout).into_owned();
        let (body, code) = text.rsplit_once('\n').unwrap_or(("", "000"));
        (code.to_owned(), body.to_owned())
    }

    /// Asks again until `host` answers with `code`, or fails after
    /// [`MOST_WAIT`].
    fn wait_for(&self, scheme: &str, host: &str, code: &str) -> String {
        let deadline = Instant::now() + MOST_WAIT;
        loop {
            let (got, body) = self.get(scheme, host);
            if got == code {
                return body;
            }
            assert!(
                Instant::now() < deadline,
                "{scheme}://{host} answered {got} and not {code}: {body}"
            );
            #[expect(
                clippy::disallowed_methods,
                reason = "the test polls Caddy, which has no event to wait for"
            )]
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

#[test]
fn a_real_caddy_answers_a_route_over_http_and_https_and_explains_a_stopped_workspace() {
    let Some(real) = real() else { return };
    let setup = Setup::new();
    real.configure(&setup);
    setup.workspace("reading-list", &site());
    let (exit, document, errors) = setup.json_and_errors(&["up", "-w", "reading-list"]);
    assert_eq!(exit, 0, "{document}{errors}");
    let host = "web.reading-list.mxv.localhost";
    assert!(
        real.wait_for("http", host, "200")
            .contains("hello-from-web")
    );
    assert!(
        real.wait_for("https", host, "200")
            .contains("hello-from-web")
    );
    let (_, table, _) = setup.text(&["status", "-w", "reading-list"]);
    let url = format!("web   running  https://{host}:{}\n", setup.https_port());
    assert!(table.contains(&url), "{table}");
    let (_, text, _) = setup.text(&["proxy", "status"]);
    assert!(text.contains("proxy: running (caddy "), "{text}");
    // Only macOS can ask the system whether it trusts the root, so any other
    // system says that mxv cannot tell.
    let authority = if cfg!(target_os = "macos") {
        "certificate authority: created, not trusted by this machine"
    } else {
        "certificate authority: created; mxv cannot tell whether this machine trusts it"
    };
    assert!(text.contains(authority), "{text}");
    let (exit, _) = setup.json(&["down", "-w", "reading-list"]);
    assert_eq!(exit, 0);
    let body = real.wait_for("https", host, "502");
    assert!(
        body.contains("is a route of the stopped workspace reading-list"),
        "{body}"
    );
    assert!(body.contains("mxv up -w reading-list"), "{body}");
}

#[test]
fn a_restarted_caddy_serves_the_routes_of_the_last_load() {
    let Some(real) = real() else { return };
    let setup = Setup::new();
    real.configure(&setup);
    setup.workspace("reading-list", &site());
    let (exit, _, errors) = setup.json_and_errors(&["up", "-w", "reading-list"]);
    assert_eq!(exit, 0, "{errors}");
    let host = "web.reading-list.mxv.localhost";
    real.wait_for("https", host, "200");
    let (_, status) = setup.json(&["proxy", "status"]);
    let pid = status["summary"]["pid"].as_u64().unwrap();
    let killed = Command::new("kill")
        .args(["-9", &pid.to_string()])
        .env("PATH", PATH)
        .output()
        .unwrap();
    assert!(killed.status.success());
    assert!(
        real.wait_for("https", host, "200")
            .contains("hello-from-web")
    );
}

#[test]
fn starting_the_proxy_again_with_the_routes_unchanged_keeps_the_same_caddy() {
    let Some(real) = real() else { return };
    let setup = Setup::new();
    real.configure(&setup);
    setup.workspace("reading-list", &site());
    let (exit, _, errors) = setup.json_and_errors(&["up", "-w", "reading-list"]);
    assert_eq!(exit, 0, "{errors}");
    let (_, first) = setup.json(&["proxy", "status"]);
    let (exit, second) = setup.json(&["proxy", "start"]);
    assert_eq!(exit, 0, "{second}");
    assert_eq!(first["summary"]["pid"], second["summary"]["pid"]);
}

#[test]
fn starting_the_proxy_again_with_the_routes_unchanged_loads_nothing() {
    let Some(real) = real() else { return };
    let setup = Setup::new();
    real.configure(&setup);
    setup.workspace("reading-list", &site());
    let (exit, _, errors) = setup.json_and_errors(&["up", "-w", "reading-list"]);
    assert_eq!(exit, 0, "{errors}");
    let bootstrap = setup.root().join("state/mxv/proxy/bootstrap.json");
    let before = fs::metadata(&bootstrap).unwrap().modified().unwrap();
    for _ in 0..2 {
        let (exit, document) = setup.json(&["proxy", "start"]);
        assert_eq!(exit, 0, "{document}");
    }
    assert_eq!(
        fs::metadata(&bootstrap).unwrap().modified().unwrap(),
        before
    );
}

#[test]
fn a_real_caddy_serves_an_extra_host_name_and_prints_the_hosts_line_for_it() {
    let Some(real) = real() else { return };
    let setup = Setup::new();
    real.configure(&setup);
    let manifest = site().replace(
        "listen = \"web\"\n",
        "listen = \"web\"\nhosts = [\"local.app.invalid\"]\n",
    );
    setup.workspace("reading-list", &manifest);
    let (exit, _, errors) = setup.json_and_errors(&["up", "-w", "reading-list"]);
    assert_eq!(exit, 0, "{errors}");
    assert!(
        errors.contains(&format!(
            "mxv also serves web at https://local.app.invalid:{}",
            real.https
        )),
        "{errors}"
    );
    assert!(
        errors.contains(
            "note: local.app.invalid does not resolve to this machine; a line for it in /etc/hosts sends that name, which the workspace's mxv.toml chose, to this machine for every program; add this line to /etc/hosts: 127.0.0.1 local.app.invalid"
        ),
        "{errors}"
    );
    assert!(
        real.wait_for("https", "local.app.invalid", "200")
            .contains("hello-from-web")
    );
    let (exit, text, _) = setup.text(&["proxy", "check"]);
    assert_eq!(exit, 1, "{text}");
    assert!(
        text.contains("local.app.invalid does not resolve"),
        "{text}"
    );
    assert!(
        text.contains("add this line to /etc/hosts: 127.0.0.1 local.app.invalid"),
        "{text}"
    );
}

#[test]
fn a_real_caddy_that_install_starts_before_any_route_exists_leaves_the_trust_to_a_person() {
    let Some(real) = real() else { return };
    let setup = Setup::new();
    real.configure(&setup);
    let (exit, document, _) = setup.json_and_errors(&["proxy", "install"]);
    assert_eq!(exit, 1, "{document}");
    assert!(
        document
            .to_string()
            .contains("mxv::proxy::trust_needs_person"),
        "{document}"
    );
    let (exit, status) = setup.json(&["proxy", "status"]);
    assert_eq!(exit, 0, "{status}");
    assert!(status.to_string().contains("\"running\":true"), "{status}");
    let (_, text, _) = setup.text(&["proxy", "check"]);
    let running = text
        .lines()
        .find(|line| line.starts_with("caddy runs"))
        .unwrap();
    assert!(running.contains("ok"), "{running}");
    let authority = text
        .lines()
        .find(|line| line.starts_with("authority"))
        .unwrap();
    assert!(!authority.contains("not created yet"), "{authority}");
    let before = caddy_pid(&setup);
    let (exit, _, errors) = setup.json_and_errors(&["proxy", "install"]);
    assert_eq!(
        exit, 1,
        "a second install finds Caddy running and asks again"
    );
    assert!(errors.contains("Caddy already runs"), "{errors}");
    assert_eq!(
        caddy_pid(&setup),
        before,
        "a second install leaves the same Caddy running"
    );
    setup.json(&["proxy", "stop"]);
}

/// Returns the process id that `mxv proxy status` reports for Caddy.
fn caddy_pid(setup: &Setup) -> u64 {
    fn find(value: &Value) -> Option<u64> {
        match value {
            Value::Object(map) => map
                .get("pid")
                .and_then(Value::as_u64)
                .or_else(|| map.values().find_map(find)),
            Value::Array(items) => items.iter().find_map(find),
            Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => None,
        }
    }
    let (_, status) = setup.json(&["proxy", "status"]);
    find(&status).unwrap_or_else(|| panic!("Caddy has no pid: {status}"))
}

#[test]
fn a_real_caddy_that_install_started_stops_when_a_sync_finds_no_route() {
    let Some(real) = real() else { return };
    let setup = Setup::new();
    real.configure(&setup);
    setup.workspace("plain", "[processes.idle]\nargv = [\"sleep\", \"60\"]\n");
    let (exit, _, _) = setup.json_and_errors(&["proxy", "install"]);
    assert_eq!(exit, 1);
    let (_, status) = setup.json(&["proxy", "status"]);
    assert!(status.to_string().contains("\"running\":true"), "{status}");
    let (exit, _, errors) = setup.json_and_errors(&["down", "-w", "plain"]);
    assert_eq!(exit, 0, "{errors}");
    let (_, status) = setup.json(&["proxy", "status"]);
    assert!(
        status.to_string().contains("\"running\":false"),
        "a sync with no route stops the route-free Caddy: {status}"
    );
}

#[test]
fn a_real_caddy_that_holds_a_route_the_records_no_longer_declare_fails_the_check() {
    let Some(real) = real() else { return };
    let setup = Setup::new();
    real.configure(&setup);
    setup.workspace("reading-list", &site());
    let (exit, _, errors) = setup.json_and_errors(&["up", "-w", "reading-list"]);
    assert_eq!(exit, 0, "{errors}");
    let (_, text, _) = setup.text(&["proxy", "check"]);
    let running = text
        .lines()
        .find(|line| line.starts_with("caddy runs"))
        .unwrap();
    assert!(running.contains("1 route loaded"), "{running}");
    write(
        &setup.root().join("workspaces/reading-list/app/mxv.toml"),
        "[processes.idle]\nargv = [\"sleep\", \"60\"]\n",
    );
    let (_, text, _) = setup.text(&["proxy", "check"]);
    let running = text
        .lines()
        .find(|line| line.starts_with("caddy runs"))
        .unwrap();
    assert!(running.contains("failed"), "{running}");
    assert!(running.contains("mxv proxy start"), "{running}");
    setup.json(&["proxy", "stop"]);
}

impl Setup {
    /// Starts the workspace `name`, which serves the route `web`, waits
    /// until `real` serves it, and stops it, so a later archive has no unit
    /// to stop.
    fn served_and_stopped(&self, real: &Real, name: &str) {
        self.workspace(name, &site());
        let (exit, document, errors) = self.json_and_errors(&["up", "-w", name]);
        assert_eq!(exit, 0, "{document}{errors}");
        real.wait_for("https", &format!("web.{name}.mxv.localhost"), "200");
        let (exit, document) = self.json(&["down", "-w", name]);
        assert_eq!(exit, 0, "{document}");
    }

    /// Returns the path of the archive record of `name`.
    fn archive_record(&self, name: &str) -> PathBuf {
        self.root()
            .join("state/mxv/archives")
            .join(name)
            .join("archive.json")
    }

    /// Returns the path of the workspace record of `name`.
    fn workspace_record(&self, name: &str) -> PathBuf {
        self.root()
            .join("state/mxv/workspaces")
            .join(format!("{name}.json"))
    }

    /// Returns the line of `mxv proxy check` that starts with `caddy runs`.
    fn caddy_runs(&self) -> String {
        let (_, text, _) = self.text(&["proxy", "check"]);
        text.lines()
            .find(|line| line.starts_with("caddy runs"))
            .unwrap_or_else(|| panic!("no caddy runs row: {text}"))
            .to_owned()
    }
}

#[test]
fn a_restore_rerun_serves_the_routes_that_an_interrupted_restore_left_out() {
    let Some(real) = real() else { return };
    let setup = Setup::new();
    real.configure(&setup);
    setup.served_and_stopped(&real, "reading-list");
    let (exit, document) = setup.json(&["archive", "-w", "reading-list", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    let record = setup.archive_record("reading-list");
    let saved = fs::read_to_string(&record).unwrap();
    let (exit, document) = setup.json(&["restore", "reading-list", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    // A restore that stopped after it wrote the workspace's record and
    // before it deleted the archive and synced leaves the archive record
    // and a proxy that does not serve the workspace.
    let (exit, document) = setup.json(&["proxy", "stop"]);
    assert_eq!(exit, 0, "{document}");
    fs::create_dir_all(record.parent().unwrap()).unwrap();
    write(&record, &saved);
    let host = "web.reading-list.mxv.localhost";
    assert_eq!(real.get("https", host).0, "000");
    let (exit, document, errors) = setup.json_and_errors(&["restore", "reading-list", "--yes"]);
    assert_eq!(exit, 0, "{document}{errors}");
    assert_eq!(document["data"]["state"], "unchanged", "{document}");
    assert!(!record.exists(), "{document}");
    let body = real.wait_for("https", host, "502");
    assert!(
        body.contains("is a route of the stopped workspace reading-list"),
        "{body}"
    );
}

#[test]
fn an_archive_rerun_takes_away_the_routes_that_an_interrupted_archive_left() {
    let Some(real) = real() else { return };
    let setup = Setup::new();
    real.configure(&setup);
    setup.served_and_stopped(&real, "reading-list");
    let workspace = setup.workspace_record("reading-list");
    let saved = fs::read_to_string(&workspace).unwrap();
    let (exit, document) = setup.json(&["archive", "-w", "reading-list", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    // An archive that stopped after it finished and before it synced
    // leaves Caddy serving the archived workspace's route. The test loads
    // that route by writing the record and the manifest back for one
    // `mxv proxy start`, then takes them away again.
    let manifest = setup.root().join("workspaces/reading-list/app/mxv.toml");
    fs::create_dir_all(manifest.parent().unwrap()).unwrap();
    write(&manifest, &site());
    write(&workspace, &saved);
    let (exit, document) = setup.json(&["proxy", "start"]);
    assert_eq!(exit, 0, "{document}");
    let host = "web.reading-list.mxv.localhost";
    real.wait_for("https", host, "502");
    fs::remove_file(&workspace).unwrap();
    fs::remove_dir_all(setup.root().join("workspaces/reading-list")).unwrap();
    assert!(setup.caddy_runs().contains("failed"));
    let (exit, document, errors) =
        setup.json_and_errors(&["archive", "-w", "reading-list", "--yes"]);
    assert_eq!(exit, 0, "{document}{errors}");
    assert_eq!(document["data"]["state"], "unchanged", "{document}");
    let (code, body) = real.get("https", host);
    assert!(
        !body.contains("reading-list"),
        "{host} answered {code} as the archived workspace's route: {body}"
    );
    let running = setup.caddy_runs();
    assert!(!running.contains("failed"), "{running}");
}

#[test]
fn a_real_caddy_that_install_starts_with_no_input_at_a_terminal_leaves_the_trust_to_a_person() {
    let Some(real) = real() else { return };
    let setup = Setup::new();
    real.configure(&setup);
    let (exit, document) = setup.at_terminal(&["proxy", "install"]);
    assert_eq!(exit, 1, "{document}");
    assert_eq!(
        document["code"], "mxv::proxy::trust_needs_person",
        "{document}"
    );
    assert_eq!(
        document["recovery"]["then"],
        serde_json::json!({"kind": "terminal", "call": "mxv proxy install"}),
        "{document}"
    );
    let (exit, status) = setup.json(&["proxy", "status"]);
    assert_eq!(exit, 0, "{status}");
    assert!(status.to_string().contains("\"running\":true"), "{status}");
}

#[test]
fn a_real_caddy_that_install_starts_leaves_the_trust_to_a_person_at_a_terminal() {
    let Some(real) = real() else { return };
    let setup = Setup::new();
    real.configure(&setup);
    setup.workspace("reading-list", &site());
    let (exit, _, errors) = setup.json_and_errors(&["up", "-w", "reading-list"]);
    assert_eq!(exit, 0, "{errors}");
    let (exit, _) = setup.json(&["proxy", "stop"]);
    assert_eq!(exit, 0);
    let (exit, document, _) = setup.json_and_errors(&["proxy", "install"]);
    assert_eq!(exit, 1, "{document}");
    assert!(
        document
            .to_string()
            .contains("mxv::proxy::trust_needs_person"),
        "{document}"
    );
    assert!(
        document.to_string().contains("mxv proxy install"),
        "{document}"
    );
    let (_, text, _) = setup.text(&["proxy", "check"]);
    let running = text
        .lines()
        .find(|line| line.starts_with("caddy runs"))
        .unwrap();
    assert!(running.contains("ok"), "{running}");
}
