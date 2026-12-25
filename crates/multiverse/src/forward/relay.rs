//! `mxv-forward relay`: passes each connection that launchd hands over to
//! Caddy's Unix socket.
//!
//! launchd starts the relay as the person who installed the forwarder, with
//! a listening TCP socket on standard input (`inetdCompatibility` with
//! `Wait`). The relay accepts each connection, opens the socket's directory
//! again, checks it, and connects to the socket inside it. It copies bytes
//! both ways, passes on a half close, and keeps none of the bytes and logs
//! none of them.

use std::io;
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::io::Errno;
use rustix::net::SocketType;

use crate::clock::{POLL_INTERVAL, pause};
use crate::printable::in_quotes;

mod socket_dir;
#[cfg(test)]
mod tests;

pub use socket_dir::SocketDir;

/// The most connections that one relay serves at once. A connection over
/// the limit is closed as soon as it is accepted.
pub const MOST_CONNECTIONS: usize = 256;

/// How long the relay waits for Caddy's socket to accept a connection.
pub const CONNECT_WAIT: Duration = Duration::from_secs(5);

/// How long a connection may pass no byte either way before the relay
/// closes it.
pub const IDLE: Duration = Duration::from_secs(5 * 60);

/// How many bytes the relay reads at once.
const CHUNK: usize = 16 * 1024;

/// The stack of each connection's thread, which holds only the copy loop.
const STACK: usize = 128 * 1024;

/// Why the relay refuses to run or to pass a connection.
#[derive(Debug)]
#[non_exhaustive]
pub enum RelayError {
    /// The relay runs as root.
    Root,
    /// Standard input is not a TCP listener.
    NotListener(io::Error),
    /// Standard input listens on an address that is not loopback.
    NotLoopback(SocketAddr),
    /// The socket path has no directory and file name.
    BadSocketPath(PathBuf),
    /// The socket's directory is not a directory of the relay's own user
    /// with mode 0700.
    UnsafeDirectory(String),
    /// The socket is missing or is not a socket.
    NotSocket(String),
    /// A step of opening the directory or connecting failed.
    Io(io::Error),
}

impl std::fmt::Display for RelayError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Root => f.write_str("mxv-forward relay refuses to run as root"),
            Self::NotListener(error) => write!(
                f,
                "standard input is not a TCP listener ({error}); launchd starts the relay with one"
            ),
            Self::NotLoopback(address) => {
                write!(
                    f,
                    "standard input listens on {address}, which is not loopback"
                )
            }
            Self::BadSocketPath(path) => {
                write!(
                    f,
                    "{} names no socket in a directory",
                    in_quotes(&path.display())
                )
            }
            Self::UnsafeDirectory(why) | Self::NotSocket(why) => f.write_str(why),
            Self::Io(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for RelayError {}

impl From<io::Error> for RelayError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<Errno> for RelayError {
    fn from(error: Errno) -> Self {
        Self::Io(error.into())
    }
}

/// Where the relay sends each connection.
pub trait Upstream: Send + Sync {
    /// Returns a new connection to Caddy.
    ///
    /// # Errors
    ///
    /// Returns why no connection was made.
    fn connect(&self) -> Result<UnixStream, RelayError>;
}

/// Checks that `listener`, the relay's standard input, is a TCP listener
/// on a loopback address, and returns the address.
///
/// # Errors
///
/// Returns [`RelayError::NotListener`] for a descriptor that is not a
/// stream socket with an address, and [`RelayError::NotLoopback`] for one
/// on another address.
pub fn check_listener(listener: &TcpListener) -> Result<SocketAddr, RelayError> {
    let kind = rustix::net::sockopt::socket_type(listener)
        .map_err(|error| RelayError::NotListener(error.into()))?;
    if kind != SocketType::STREAM {
        return Err(RelayError::NotListener(io::Error::other(
            "the socket is not a stream socket",
        )));
    }
    let address = listener.local_addr().map_err(RelayError::NotListener)?;
    if address.ip().is_loopback() {
        Ok(address)
    } else {
        Err(RelayError::NotLoopback(address))
    }
}

/// How many connections the relay serves at once and how long one may sit
/// idle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// The most connections at once.
    pub most: usize,
    /// How long a connection may pass no byte.
    pub idle: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            most: MOST_CONNECTIONS,
            idle: IDLE,
        }
    }
}

/// Accepts connections on `listener` and passes each to `upstream` on a
/// thread of its own, until accepting fails for a reason other than a
/// connection that was reset or a lack of descriptors. Returns that
/// failure.
pub fn serve(listener: &TcpListener, upstream: &Arc<dyn Upstream>, limits: Limits) -> io::Error {
    let open = Arc::new(AtomicUsize::new(0));
    loop {
        let client = match listener.accept() {
            Ok((client, _)) => client,
            Err(error) => match error.raw_os_error().map(Errno::from_raw_os_error) {
                Some(Errno::INTR | Errno::CONNABORTED) => continue,
                Some(Errno::MFILE | Errno::NFILE | Errno::NOBUFS | Errno::NOMEM) => {
                    pause(POLL_INTERVAL);
                    continue;
                }
                _ => return error,
            },
        };
        if open.fetch_add(1, Ordering::SeqCst) >= limits.most {
            open.fetch_sub(1, Ordering::SeqCst);
            drop(client);
            continue;
        }
        let slot = Slot(Arc::clone(&open));
        let upstream = Arc::clone(upstream);
        let spawned = std::thread::Builder::new()
            .stack_size(STACK)
            .spawn(move || {
                let _slot = slot;
                if let Ok(server) = upstream.connect() {
                    pump(&client, &server, limits.idle);
                }
            });
        // A thread that could not start dropped its connection and slot.
        drop(spawned);
    }
}

/// Counts one open connection until it is dropped.
struct Slot(Arc<AtomicUsize>);

impl Drop for Slot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Copies bytes between `client` and `server` until both directions have
/// ended, or until neither passes a byte for `idle`. When one side ends
/// its writes, the relay ends its writes to the other side and keeps
/// copying the other way.
fn pump(client: &TcpStream, server: &UnixStream, idle: Duration) {
    let _ = client.set_write_timeout(Some(idle));
    let _ = server.set_write_timeout(Some(idle));
    let timeout = Timespec::try_from(idle).unwrap_or(Timespec {
        tv_sec: 300,
        tv_nsec: 0,
    });
    let mut up_open = true;
    let mut down_open = true;
    let mut buffer = vec![0_u8; CHUNK];
    while up_open || down_open {
        let (up_ready, down_ready) = {
            let mut fds = Vec::with_capacity(2);
            if up_open {
                fds.push(PollFd::new(client, PollFlags::IN));
            }
            if down_open {
                fds.push(PollFd::new(server, PollFlags::IN));
            }
            match poll(&mut fds, Some(&timeout)) {
                Ok(0) => return,
                Ok(_) => {}
                Err(Errno::INTR) => continue,
                Err(_) => return,
            }
            let mut ready = fds.iter().map(|fd| !fd.revents().is_empty());
            let up = up_open && ready.next().unwrap_or(false);
            let down = down_open && ready.next().unwrap_or(false);
            (up, down)
        };
        if up_ready
            && !copy(
                &mut &*client,
                &mut &*server,
                &mut buffer,
                &mut up_open,
                || server.shutdown(Shutdown::Write),
            )
        {
            return;
        }
        if down_ready
            && !copy(
                &mut &*server,
                &mut &*client,
                &mut buffer,
                &mut down_open,
                || client.shutdown(Shutdown::Write),
            )
        {
            return;
        }
    }
}

/// Reads once from `from` and writes what it read to `to`. At the end of
/// `from` it marks the direction closed and runs `end`, which ends the
/// writes to `to`. Returns false when a read or write failed, which ends
/// the connection.
fn copy(
    from: &mut impl io::Read,
    to: &mut impl io::Write,
    buffer: &mut [u8],
    open: &mut bool,
    end: impl FnOnce() -> io::Result<()>,
) -> bool {
    match from.read(buffer) {
        Ok(0) => {
            *open = false;
            let _ = end();
            true
        }
        Ok(read) => buffer
            .get(..read)
            .is_some_and(|bytes| to.write_all(bytes).is_ok()),
        Err(error) => error.kind() == io::ErrorKind::Interrupted,
    }
}

/// Returns the listener that standard input holds.
///
/// # Errors
///
/// Returns the error of duplicating standard input.
pub fn stdin_listener() -> io::Result<TcpListener> {
    let owned = rustix::stdio::stdin().try_clone_to_owned()?;
    Ok(TcpListener::from(owned))
}

/// Runs the relay as `uid`, the effective user, for the socket at
/// `socket` and the listener on standard input. It returns only when it
/// refuses to run or when accepting fails.
///
/// # Errors
///
/// Returns [`RelayError::Root`] for root, the refusal of
/// [`check_listener`], and the failure of accepting.
pub fn run(uid: u32, socket: &Path, listener: &TcpListener) -> Result<(), RelayError> {
    if uid == 0 {
        return Err(RelayError::Root);
    }
    check_listener(listener)?;
    let upstream: Arc<dyn Upstream> = Arc::new(SocketDir::new(socket, uid)?);
    Err(RelayError::Io(serve(
        listener,
        &upstream,
        Limits::default(),
    )))
}
