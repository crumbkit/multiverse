//! End-to-end tests of the built `mxv-forward`. The relay runs as launchd
//! starts it, with a listening TCP socket on standard input, in front of a
//! Unix socket in a private directory. Install and uninstall run as the
//! test's own user, which is not root, so they refuse; the library's tests
//! run them against a scratch root folder.

#![cfg(test)]
#![expect(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "the tests start the built helper, connect to it and write the files that it reads"
)]

use std::io::{Read as _, Write as _};
use std::net::{Ipv4Addr, Shutdown, TcpListener, TcpStream};
use std::os::fd::OwnedFd;
use std::os::unix::fs::PermissionsExt as _;
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

#[path = "support/git.rs"]
#[expect(
    dead_code,
    reason = "the tests take only the shared variables of the support file"
)]
mod support;

use support::GIT_ENV;

/// The built helper.
const HELPER: &str = env!("CARGO_BIN_EXE_mxv-forward");

/// A relay process that the test stops when it ends.
struct Relay(Child);

impl Drop for Relay {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Returns a 0700 directory below `parent` with a socket named `http.sock`
/// that answers each request with `served`.
fn caddy_stand_in(parent: &Path) -> PathBuf {
    let dir = parent.join("proxy");
    std::fs::create_dir(&dir).unwrap();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    let listener = UnixListener::bind(dir.join("http.sock")).unwrap();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut request = Vec::new();
            stream.read_to_end(&mut request).unwrap();
            write!(stream, "served {}", String::from_utf8_lossy(&request)).unwrap();
        }
    });
    dir
}

/// Starts the relay for `socket` with a fresh loopback listener on its
/// standard input, and returns it and the listener's address.
fn relay(socket: &Path) -> (Relay, std::net::SocketAddr) {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let address = listener.local_addr().unwrap();
    let child = Command::new(HELPER)
        .args(["relay", "--socket"])
        .arg(socket)
        .envs(GIT_ENV.iter().copied())
        .stdin(Stdio::from(OwnedFd::from(listener)))
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    (Relay(child), address)
}

fn ask(address: std::net::SocketAddr, request: &str) -> String {
    let mut stream = TcpStream::connect(address).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    stream.write_all(request.as_bytes()).unwrap();
    stream.shutdown(Shutdown::Write).unwrap();
    let mut answer = String::new();
    stream.read_to_string(&mut answer).unwrap();
    answer
}

/// Reports whether the relay closed a connection that sent `request`
/// without answering: the read ends with nothing, or the connection was
/// reset because the relay closed it before reading the request.
fn closed_unanswered(address: std::net::SocketAddr, request: &str) -> bool {
    let mut stream = TcpStream::connect(address).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let _ = stream.write_all(request.as_bytes());
    let _ = stream.shutdown(Shutdown::Write);
    let mut answer = Vec::new();
    match stream.read_to_end(&mut answer) {
        Ok(_) => answer.is_empty(),
        Err(error) => error.kind() == std::io::ErrorKind::ConnectionReset,
    }
}

#[test]
fn the_relay_passes_a_connection_from_its_listener_to_the_socket_in_a_private_directory() {
    let parent = tempfile::tempdir().unwrap();
    let dir = caddy_stand_in(parent.path());
    let (_relay, address) = relay(&dir.join("http.sock"));
    assert_eq!(ask(address, "hello"), "served hello");
    assert_eq!(ask(address, "again"), "served again");
}

#[test]
fn the_relay_closes_a_connection_when_the_socket_is_a_symbolic_link() {
    let parent = tempfile::tempdir().unwrap();
    let dir = caddy_stand_in(parent.path());
    std::os::unix::fs::symlink(dir.join("http.sock"), dir.join("link.sock")).unwrap();
    let (_relay, address) = relay(&dir.join("link.sock"));
    assert!(closed_unanswered(address, "hello"));
}

#[test]
fn the_relay_closes_a_connection_when_others_can_enter_the_directory() {
    let parent = tempfile::tempdir().unwrap();
    let dir = caddy_stand_in(parent.path());
    let (_relay, address) = relay(&dir.join("http.sock"));
    assert_eq!(ask(address, "first"), "served first");
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o711)).unwrap();
    assert!(closed_unanswered(address, "second"));
}

fn run(words: &[&str], stdin: Stdio) -> (i32, String) {
    let output = Command::new(HELPER)
        .args(words)
        .stdin(stdin)
        .envs(GIT_ENV.iter().copied())
        .env_remove("SUDO_UID")
        .output()
        .unwrap();
    (
        output.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

#[test]
fn the_relay_refuses_a_standard_input_that_is_not_a_listener() {
    let (code, stderr) = run(&["relay", "--socket", "/tmp/http.sock"], Stdio::null());
    assert_eq!(code, 1);
    assert!(
        stderr.contains("standard input is not a TCP listener"),
        "{stderr}"
    );
}

#[test]
fn install_and_uninstall_refuse_to_run_without_root() {
    for words in [&["install", "--state", "/tmp"][..], &["uninstall"][..]] {
        let (code, stderr) = run(words, Stdio::null());
        assert_eq!(code, 1, "{words:?}");
        assert!(stderr.contains("run only as root"), "{stderr}");
    }
}

#[test]
fn the_built_helper_reports_the_relay_code() {
    let output = Command::new(HELPER)
        .arg("code")
        .stdin(Stdio::null())
        .envs(GIT_ENV.iter().copied())
        .env_remove("SUDO_UID")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        format!("{}\n", multiverse::forward::RELAY_CODE)
    );
    assert!(output.stderr.is_empty(), "{output:?}");
}

#[test]
fn other_words_print_the_usage_and_exit_two() {
    let (code, stderr) = run(&["relay"], Stdio::null());
    assert_eq!(code, 2);
    assert!(stderr.starts_with("usage: mxv-forward"), "{stderr}");
}
