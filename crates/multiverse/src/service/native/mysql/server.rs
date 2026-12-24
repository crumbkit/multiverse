//! The workspace's MySQL server as `mxv phase mysql` runs it: the data
//! directory's state, its initialisation, the init file that sets the
//! admin's password, and the command line of `mysqld`.
//!
//! The data lives in `mysql/` of the workspace's service data. An empty
//! one is initialised with `mysqld --initialize-insecure` into
//! `mysql.init/`, which an earlier initialisation that stopped partway
//! leaves and the next start deletes first, and is renamed to `mysql/`
//! once `mysqld` exits with 0. `mysql.run/`, mode 0700, holds the socket,
//! the pid file and the init file, mode 0600, which `mysqld` runs before it
//! accepts connections. The init file creates or alters [`ADMIN`] with the
//! password from the workspace's secret and drops `root`, which
//! `--initialize-insecure` makes without a password. `mysqld` reads no
//! option file, listens on 127.0.0.1 alone, runs without the X plugin,
//! whose fixed port would clash between workspaces, and without the binary
//! log, which would keep a copy of each change for 30 days and stop an
//! account without SUPER from creating a trigger.

use std::fmt;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use secrecy::ExposeSecret;

use crate::disk::service_data::{MYSQL_INIT_DIR, ServiceData};
use crate::printable::in_quotes;
use crate::process::{self, Ran};
use crate::redacted::Redacted;
use crate::store;

use super::literal;

#[cfg(test)]
mod tests;

/// The account that only mxv logs in as, over the socket.
pub(crate) const ADMIN: &str = "mxv-admin";

/// The variable that gives `mxv phase mysql` the admin's password.
pub const PASSWORD_VARIABLE: &str = "MXV_MYSQL_PASSWORD";

/// The line that `mysqld` writes to its log once it ran the init file and
/// accepts connections, which the readiness check of `mxv-mysql` waits
/// for.
pub(crate) const READY_LINE: &str = "ready for connections";

/// The file name of the socket in `mysql.run/`.
const SOCKET_FILE: &str = "mysqld.sock";

/// The file name of the init file in `mysql.run/`.
const INIT_FILE: &str = "init.sql";

/// The most bytes of a socket's path that macOS accepts. `mysqld` refuses
/// a longer one at start.
pub(crate) const MOST_SOCKET_BYTES: usize = 103;

/// How long `mysqld --initialize-insecure` may take.
const INIT_WAIT: Duration = Duration::from_secs(300);

/// The workspace's server as `mxv phase mysql` runs it: the host's
/// `mysqld`, the workspace's service data and the host port.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Server {
    /// The absolute path of `mysqld`.
    pub program: PathBuf,
    /// The workspace's service data.
    pub data: ServiceData,
    /// The host port the server listens on.
    pub port: u16,
}

/// Why `mxv phase mysql` could not prepare the server, or why a plan
/// refuses to run it.
#[derive(Debug)]
#[non_exhaustive]
pub enum ServerError {
    /// The data directory exists and cannot be listed, so mxv cannot tell
    /// whether it holds data and initialises nothing over it:
    /// `mxv::mysql::data_unreadable`.
    Unreadable {
        /// The data directory.
        dir: PathBuf,
        /// The error that listing it gave.
        source: std::io::Error,
    },
    /// The socket's path is longer than 103 bytes, the most that macOS allows:
    /// `mxv::mysql::socket_path`.
    SocketPath {
        /// The socket's path.
        path: PathBuf,
    },
    /// `mysqld --initialize-insecure` failed or did not finish:
    /// `mxv::mysql::init`.
    Init {
        /// What it did, such as `exited with an error`.
        what: &'static str,
    },
    /// A directory or file of the service data could not be written.
    Unwritable(crate::Error),
}

impl ServerError {
    /// Returns the code of the failure.
    #[must_use]
    pub const fn code(&self) -> &'static str {
        match self {
            Self::Unreadable { .. } => "mxv::mysql::data_unreadable",
            Self::SocketPath { .. } => "mxv::mysql::socket_path",
            Self::Init { .. } => "mxv::mysql::init",
            Self::Unwritable(_) => "mxv::file::unwritable",
        }
    }
}

impl fmt::Display for ServerError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unreadable { dir, source } => write!(
                formatter,
                "the MySQL data directory {} cannot be read ({source}), so mxv cannot tell whether it holds data and initialises nothing over it",
                in_quotes(&dir.display())
            ),
            Self::SocketPath { path } => write!(
                formatter,
                "MySQL's socket {} has a path of {} bytes, more than the {MOST_SOCKET_BYTES} that macOS allows",
                in_quotes(&path.display()),
                path.as_os_str().len()
            ),
            Self::Init { what } => write!(
                formatter,
                "mysqld --initialize-insecure {what} while it made the data directory, and its output is above in this log; the next start deletes the unfinished directory and initialises again"
            ),
            Self::Unwritable(error) => error.fmt(formatter),
        }
    }
}

impl std::error::Error for ServerError {}

/// What the data directory holds.
#[derive(Debug)]
pub(crate) enum DataState {
    /// No data: the directory is missing or empty.
    Absent,
    /// Data that `mysqld` reads, and upgrades in place when it is newer.
    Present,
    /// A directory that cannot be listed.
    Unreadable(ServerError),
}

/// Returns what the data directory `dir` holds. Only a missing or empty
/// directory means no data, so `mysqld` never initialises over data that
/// mxv could not read.
pub(crate) fn data_state(dir: &Path) -> DataState {
    match store::read_dir(dir).map(|mut entries| entries.next().is_none()) {
        Ok(true) => DataState::Absent,
        Ok(false) => DataState::Present,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => DataState::Absent,
        Err(source) => DataState::Unreadable(ServerError::Unreadable {
            dir: dir.to_path_buf(),
            source,
        }),
    }
}

/// Returns the path of the server's socket in `data`.
#[must_use]
pub(crate) fn socket(data: &ServiceData) -> PathBuf {
    data.mysql_run().join(SOCKET_FILE)
}

/// Returns the socket's path when it is at most [`MOST_SOCKET_BYTES`]
/// bytes.
///
/// # Errors
///
/// Returns [`ServerError::SocketPath`] for a longer path.
pub(crate) fn checked_socket(data: &ServiceData) -> Result<PathBuf, ServerError> {
    let path = socket(data);
    if path.as_os_str().len() > MOST_SOCKET_BYTES {
        return Err(ServerError::SocketPath { path });
    }
    Ok(path)
}

/// Returns the refusal of a plan that runs the server on `data`: a socket
/// path that is too long, or a data directory that cannot be listed.
pub(crate) fn refusal(data: &ServiceData) -> Option<ServerError> {
    if let Err(error) = checked_socket(data) {
        return Some(error);
    }
    match data_state(&data.mysql()) {
        DataState::Unreadable(error) => Some(error),
        DataState::Absent | DataState::Present => None,
    }
}

/// Prepares the server for a start: it refuses a socket path that is too
/// long and a data directory it cannot list, initialises the data when
/// there is none, and writes the init file that sets the admin's password
/// to `password`, so a replaced secret takes effect.
///
/// # Errors
///
/// Returns [`ServerError`] for the first step that fails.
pub fn prepare(server: &Server, password: &Redacted) -> Result<(), ServerError> {
    checked_socket(&server.data)?;
    match data_state(&server.data.mysql()) {
        DataState::Present => {}
        DataState::Absent => init(server)?,
        DataState::Unreadable(error) => return Err(error),
    }
    let run = server.data.mysql_run();
    store::private_dir(&run).map_err(ServerError::Unwritable)?;
    let file = run.join(INIT_FILE);
    store::write_file_with(&file, 0o600, |handle| {
        use std::io::Write as _;
        handle
            .write_all(init_sql(password).as_bytes())
            .map_err(|source| crate::Error::Unwritable {
                path: file.clone(),
                source,
            })
    })
    .map_err(ServerError::Unwritable)
}

/// Returns the init file's statements, which make [`ADMIN`] the one
/// account with every privilege and drop `root`.
pub(crate) fn init_sql(password: &Redacted) -> String {
    let admin = format!("{}@'localhost'", literal(ADMIN));
    let password = literal(password.expose_secret());
    let mut sql = String::new();
    let _ = writeln!(
        sql,
        "CREATE USER IF NOT EXISTS {admin} IDENTIFIED BY {password};"
    );
    let _ = writeln!(
        sql,
        "ALTER USER {admin} IDENTIFIED BY {password} ACCOUNT UNLOCK;"
    );
    let _ = writeln!(sql, "GRANT ALL ON *.* TO {admin} WITH GRANT OPTION;");
    let _ = writeln!(sql, "DROP USER IF EXISTS 'root'@'localhost';");
    sql
}

/// Initialises the data in `mysql.init/` and renames it to `mysql/`.
fn init(server: &Server) -> Result<(), ServerError> {
    let data = &server.data;
    store::private_dir(data.dir()).map_err(ServerError::Unwritable)?;
    let init_dir = data.mysql_init();
    if std::fs::symlink_metadata(&init_dir).is_ok() {
        crate::disk::remove_tree(data.dir(), MYSQL_INIT_DIR).map_err(|(path, source)| {
            ServerError::Unwritable(crate::Error::Unwritable { path, source })
        })?;
    }
    let words = [
        server.program.display().to_string(),
        "--no-defaults".to_owned(),
        "--initialize-insecure".to_owned(),
        format!("--datadir={}", init_dir.display()),
    ];
    let ran = process::run_logged(&words, &[], &[PASSWORD_VARIABLE], Vec::new(), INIT_WAIT);
    let what = match ran {
        Ran::Exited { success: true, .. } => None,
        Ran::Exited { .. } => Some("exited with an error"),
        Ran::Unstartable => Some("could not be started"),
        Ran::TimedOut => Some("did not finish in time"),
    };
    if let Some(what) = what {
        return Err(ServerError::Init { what });
    }
    store::move_aside(&init_dir, &data.mysql()).map_err(ServerError::Unwritable)
}

/// Returns the command line of the server.
pub(crate) fn command(server: &Server) -> Vec<String> {
    let data = &server.data;
    let run = data.mysql_run();
    vec![
        server.program.display().to_string(),
        "--no-defaults".to_owned(),
        format!("--datadir={}", data.mysql().display()),
        format!("--socket={}", socket(data).display()),
        format!("--pid-file={}", run.join("mysqld.pid").display()),
        format!("--port={}", server.port),
        format!("--bind-address={}", crate::service::HOST),
        "--mysqlx=OFF".to_owned(),
        "--disable-log-bin".to_owned(),
        "--skip-name-resolve".to_owned(),
        format!("--init-file={}", run.join(INIT_FILE).display()),
    ]
}

/// Replaces mxv with the server, which phase's keeper supervises and stops
/// with SIGTERM, MySQL's clean shutdown, without the admin's password in
/// its environment. It returns only when the server cannot be started.
#[must_use]
pub fn serve(server: &Server) -> std::io::Error {
    process::exec(&command(server), &[PASSWORD_VARIABLE])
}
