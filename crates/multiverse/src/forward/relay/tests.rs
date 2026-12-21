#![expect(
    clippy::disallowed_methods,
    reason = "the tests connect to the relay, write files and read the real clock"
)]

use std::io::{Read as _, Write as _};
use std::net::{Ipv4Addr, Shutdown, TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt as _;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::{Limits, RelayError, SocketDir, Upstream, check_listener, run, serve};

/// Connects to a socket by its whole path, as a test's stand-in for the
/// relay's checked directory.
#[derive(Debug)]
struct Plain(PathBuf);

impl Upstream for Plain {
    fn connect(&self) -> Result<UnixStream, RelayError> {
        Ok(UnixStream::connect(&self.0)?)
    }
}

fn uid() -> u32 {
    rustix::process::getuid().as_raw()
}

/// Starts a relay with `limits` in front of the socket at `socket`, and
/// returns the address that clients connect to.
fn relay(socket: &Path, limits: Limits) -> std::net::SocketAddr {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let address = listener.local_addr().unwrap();
    let upstream: Arc<dyn Upstream> = Arc::new(Plain(socket.to_path_buf()));
    std::thread::spawn(move || serve(&listener, &upstream, limits));
    address
}

fn client(address: std::net::SocketAddr) -> TcpStream {
    let stream = TcpStream::connect(address).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    stream
}

#[test]
fn a_half_closed_request_gets_its_whole_answer_back_through_the_relay() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("http.sock");
    let server = UnixListener::bind(&socket).unwrap();
    std::thread::spawn(move || {
        let (mut stream, _) = server.accept().unwrap();
        let mut request = Vec::new();
        stream.read_to_end(&mut request).unwrap();
        write!(stream, "got {} bytes", request.len()).unwrap();
    });
    let mut stream = client(relay(&socket, Limits::default()));
    stream.write_all(&[7_u8; 100_000]).unwrap();
    stream.shutdown(Shutdown::Write).unwrap();
    let mut answer = String::new();
    stream.read_to_string(&mut answer).unwrap();
    assert_eq!(answer, "got 100000 bytes");
}

#[test]
fn a_connection_over_the_limit_is_closed_while_the_others_stay_open() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("http.sock");
    let server = UnixListener::bind(&socket).unwrap();
    std::thread::spawn(move || {
        let mut held = Vec::new();
        for stream in server.incoming() {
            held.push(stream.unwrap());
        }
    });
    let address = relay(
        &socket,
        Limits {
            most: 2,
            idle: Duration::from_secs(60),
        },
    );
    let first = client(address);
    let second = client(address);
    // Each of the first two has reached its thread before the third comes.
    for stream in [&first, &second] {
        stream
            .set_read_timeout(Some(Duration::from_millis(200)))
            .unwrap();
        let error = (&*stream).read(&mut [0_u8; 1]).unwrap_err();
        assert!(
            matches!(
                error.kind(),
                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
            ),
            "{error}"
        );
    }
    let mut third = client(address);
    let mut byte = [0_u8; 1];
    assert_eq!(third.read(&mut byte).unwrap(), 0);
    drop(first);
    drop(second);
}

#[test]
fn a_stalled_upstream_is_closed_after_the_idle_time_and_holds_up_no_other_connection() {
    let dir = tempfile::tempdir().unwrap();
    let stalled = dir.path().join("stalled.sock");
    let server = UnixListener::bind(&stalled).unwrap();
    std::thread::spawn(move || {
        let mut held = Vec::new();
        for stream in server.incoming() {
            held.push(stream.unwrap());
        }
    });
    let address = relay(
        &stalled,
        Limits {
            most: 8,
            idle: Duration::from_millis(300),
        },
    );
    let started = Instant::now();
    let mut first = client(address);
    first.write_all(b"GET / HTTP/1.1\r\n\r\n").unwrap();
    let mut second = client(address);
    let mut byte = [0_u8; 1];
    assert_eq!(second.read(&mut byte).unwrap(), 0);
    assert_eq!(first.read(&mut byte).unwrap(), 0);
    assert!(started.elapsed() < Duration::from_secs(5));
}

#[test]
fn the_relay_refuses_to_run_as_root() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let error = run(0, Path::new("/tmp/http.sock"), &listener).unwrap_err();
    assert!(matches!(error, RelayError::Root), "{error}");
}

#[test]
fn a_listener_on_every_interface_is_refused_and_one_on_loopback_is_not() {
    let wide = TcpListener::bind((Ipv4Addr::UNSPECIFIED, 0)).unwrap();
    assert!(matches!(
        check_listener(&wide),
        Err(RelayError::NotLoopback(_))
    ));
    let narrow = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    assert!(check_listener(&narrow).is_ok());
}

/// Returns a 0700 directory in `parent` that holds a socket named
/// `http.sock`, and the listener behind it.
fn socket_dir(parent: &Path) -> (PathBuf, UnixListener) {
    let dir = parent.join("proxy");
    std::fs::create_dir(&dir).unwrap();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    let listener = UnixListener::bind(dir.join("http.sock")).unwrap();
    (dir, listener)
}

#[test]
fn a_private_directory_of_the_relays_user_with_a_socket_passes_the_check() {
    let parent = tempfile::tempdir().unwrap();
    let (dir, _listener) = socket_dir(parent.path());
    let checked = SocketDir::new(&dir.join("http.sock"), uid()).unwrap();
    assert!(checked.open_checked().is_ok());
}

#[test]
fn a_directory_that_others_can_read_is_refused() {
    let parent = tempfile::tempdir().unwrap();
    let (dir, _listener) = socket_dir(parent.path());
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
    let checked = SocketDir::new(&dir.join("http.sock"), uid()).unwrap();
    assert!(matches!(
        checked.open_checked(),
        Err(RelayError::UnsafeDirectory(_))
    ));
}

#[test]
fn a_directory_of_another_user_is_refused() {
    let parent = tempfile::tempdir().unwrap();
    let (dir, _listener) = socket_dir(parent.path());
    let checked = SocketDir::new(&dir.join("http.sock"), uid() + 1).unwrap();
    assert!(matches!(
        checked.open_checked(),
        Err(RelayError::UnsafeDirectory(_))
    ));
}

#[test]
fn a_symbolic_link_in_place_of_the_socket_is_refused() {
    let parent = tempfile::tempdir().unwrap();
    let (dir, _listener) = socket_dir(parent.path());
    std::os::unix::fs::symlink(dir.join("http.sock"), dir.join("link.sock")).unwrap();
    let checked = SocketDir::new(&dir.join("link.sock"), uid()).unwrap();
    assert!(matches!(
        checked.open_checked(),
        Err(RelayError::NotSocket(_))
    ));
}

#[test]
fn a_symbolic_link_in_place_of_the_directory_is_refused() {
    let parent = tempfile::tempdir().unwrap();
    let (dir, _listener) = socket_dir(parent.path());
    let link = parent.path().join("elsewhere");
    std::os::unix::fs::symlink(&dir, &link).unwrap();
    let checked = SocketDir::new(&link.join("http.sock"), uid()).unwrap();
    assert!(checked.open_checked().is_err());
}

#[test]
fn a_regular_file_in_place_of_the_socket_is_refused() {
    let parent = tempfile::tempdir().unwrap();
    let (dir, _listener) = socket_dir(parent.path());
    std::fs::write(dir.join("file.sock"), b"").unwrap();
    let checked = SocketDir::new(&dir.join("file.sock"), uid()).unwrap();
    assert!(matches!(
        checked.open_checked(),
        Err(RelayError::NotSocket(_))
    ));
}

#[test]
fn a_relative_socket_path_is_refused() {
    assert!(matches!(
        SocketDir::new(Path::new("proxy/http.sock"), uid()),
        Err(RelayError::BadSocketPath(_))
    ));
}
