//! Caddy's socket in its directory: opens the directory, checks it and the
//! socket, and connects inside it through the same descriptor.

use std::ffi::OsString;
use std::io;
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::fs::{AtFlags, FileType, Mode, OFlags};
use rustix::io::Errno;
use rustix::net::{AddressFamily, SocketAddrUnix, SocketType};

use super::{CONNECT_WAIT, RelayError, Upstream};
use crate::printable::in_quotes;

/// Caddy's socket in its directory, which the relay checks at each
/// connection and connects to through the directory it opened.
#[derive(Debug)]
pub struct SocketDir {
    /// The directory.
    dir: PathBuf,
    /// The socket's name in the directory.
    name: OsString,
    /// The user that must own the directory: the relay's own.
    uid: u32,
    /// How long a connection may take.
    wait: Duration,
    /// Held while the relay's working directory is the socket's directory,
    /// so two connections never change it at once.
    turn: Mutex<()>,
}

impl SocketDir {
    /// Returns the socket at `path`, whose directory `uid` must own.
    ///
    /// # Errors
    ///
    /// Returns [`RelayError::BadSocketPath`] when `path` has no directory or
    /// no file name.
    pub fn new(path: &Path, uid: u32) -> Result<Self, RelayError> {
        let bad = || RelayError::BadSocketPath(path.to_path_buf());
        let dir = path
            .parent()
            .filter(|dir| dir.is_absolute())
            .ok_or_else(bad)?;
        let name = path.file_name().ok_or_else(bad)?;
        Ok(Self {
            dir: dir.to_path_buf(),
            name: name.to_owned(),
            uid,
            wait: CONNECT_WAIT,
            turn: Mutex::new(()),
        })
    }

    /// Opens the directory without following a link in its last part, and
    /// checks it and the socket. Returns the open directory.
    ///
    /// # Errors
    ///
    /// Returns [`RelayError::UnsafeDirectory`] for a directory that another
    /// user owns, that is not mode 0700, or that lies on a volume that
    /// ignores ownership, and [`RelayError::NotSocket`] when the name is
    /// missing or is not a socket, such as a symbolic link.
    pub fn open_checked(&self) -> Result<OwnedFd, RelayError> {
        let dir = rustix::fs::open(
            &self.dir,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )?;
        let stat = rustix::fs::fstat(&dir)?;
        let mode = stat.st_mode & 0o7777;
        if stat.st_uid != self.uid || mode != 0o700 {
            return Err(RelayError::UnsafeDirectory(format!(
                "{} is owned by uid {} with mode {mode:o}, and the relay needs uid {} with mode 700",
                in_quotes(&self.dir.display()),
                stat.st_uid,
                self.uid
            )));
        }
        if ignores_ownership(&dir)? {
            return Err(RelayError::UnsafeDirectory(format!(
                "{} lies on a volume that ignores ownership",
                in_quotes(&self.dir.display())
            )));
        }
        let entry = rustix::fs::statat(&dir, self.name.as_os_str(), AtFlags::SYMLINK_NOFOLLOW)
            .map_err(|error| {
                RelayError::NotSocket(format!("{}: {error}", in_quotes(&self.path().display())))
            })?;
        if FileType::from_raw_mode(entry.st_mode) != FileType::Socket {
            return Err(RelayError::NotSocket(format!(
                "{} is not a socket",
                in_quotes(&self.path().display())
            )));
        }
        Ok(dir)
    }

    /// Returns the socket's path.
    fn path(&self) -> PathBuf {
        self.dir.join(&self.name)
    }
}

impl Upstream for SocketDir {
    fn connect(&self) -> Result<UnixStream, RelayError> {
        let dir = self.open_checked()?;
        let address = SocketAddrUnix::new(self.name.as_os_str())?;
        let socket = rustix::net::socket(AddressFamily::UNIX, SocketType::STREAM, None)?;
        rustix::io::ioctl_fionbio(&socket, true)?;
        let started = {
            // The relay connects by the name inside the directory it
            // checked, as connectat(2) would, by making that directory its
            // working directory while it connects.
            // BASE-50: the lock guards `()`, so a poisoned lock holds no
            // half-changed data, and recovering it is safe.
            let _turn = self
                .turn
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            rustix::process::fchdir(&dir)?;
            rustix::net::connect(&socket, &address)
        };
        match started {
            Ok(()) => {}
            Err(error) if error == Errno::INPROGRESS || error == Errno::AGAIN => {
                wait_writable(&socket, self.wait)?;
                rustix::net::sockopt::socket_error(&socket)??;
            }
            Err(error) => return Err(error.into()),
        }
        rustix::io::ioctl_fionbio(&socket, false)?;
        Ok(UnixStream::from(socket))
    }
}

/// Reports whether `dir` lies on a volume mounted to ignore ownership, on
/// which every file reads as the caller's.
#[cfg(target_os = "macos")]
fn ignores_ownership(dir: &OwnedFd) -> Result<bool, RelayError> {
    let flags = rustix::fs::fstatfs(dir)?.f_flags;
    let ignore = u32::try_from(libc::MNT_IGNORE_OWNERSHIP).unwrap_or(u32::MAX);
    Ok(flags & ignore != 0)
}

/// Reports whether `dir` lies on a volume mounted to ignore ownership,
/// which only macOS offers.
#[cfg(not(target_os = "macos"))]
#[expect(
    clippy::unnecessary_wraps,
    reason = "the macOS version of this function can fail, and both share one signature"
)]
const fn ignores_ownership(_dir: &OwnedFd) -> Result<bool, RelayError> {
    Ok(false)
}

/// Waits at most `wait` for `socket` to finish connecting.
fn wait_writable(socket: &OwnedFd, wait: Duration) -> Result<(), RelayError> {
    let timeout = Timespec::try_from(wait).unwrap_or(Timespec {
        tv_sec: 5,
        tv_nsec: 0,
    });
    let mut fds = [PollFd::new(socket, PollFlags::OUT)];
    match poll(&mut fds, Some(&timeout)) {
        Ok(0) => Err(RelayError::Io(io::ErrorKind::TimedOut.into())),
        Ok(_) => Ok(()),
        Err(error) => Err(error.into()),
    }
}
