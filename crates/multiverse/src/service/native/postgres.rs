//! The facts of the `postgres` kind: the names of its host app, roles and
//! databases, and the URL that a process receives.
//!
//! Every postgres service of a workspace is one database of one cluster,
//! which the host app [`POSTGRES_APP`] runs from the host's `postgres` on
//! 127.0.0.1 alone, with no Unix socket. Each service's database is named
//! after the service and owned by the NOLOGIN group role
//! [`group`]`(service)`. Each process that needs the service logs in as a
//! role named after the process, which is a member of the group and takes
//! the group's role in the database, so the service's processes share its
//! tables. Every task logs in as [`TASK_ROLE`], which is a member of every
//! group. The superuser is [`SUPERUSER`], which only mxv logs in as. Names
//! that start with [`crate::service::RESERVED_PREFIX`] belong to mxv, so no
//! process's role can clash with a group or the superuser.

use std::fmt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use secrecy::ExposeSecret;

use crate::disk::service_data::{POSTGRES_INIT_DIR, ServiceData};
use crate::printable::{in_quotes, path_in_quotes};
use crate::process::{self, Ran};
use crate::redacted::Redacted;
use crate::store;

pub(crate) mod collation;
pub(crate) mod extension;
#[cfg(test)]
mod tests;

/// The host app that runs the workspace's PostgreSQL cluster.
pub const POSTGRES_APP: &str = "mxv-postgres";

/// The superuser that `initdb` creates and that only mxv logs in as.
pub(crate) const SUPERUSER: &str = "mxv-admin";

/// The role that every task logs in as.
pub(crate) const TASK_ROLE: &str = "mxv-task";

/// The prefix of a group role, which the service's name follows.
pub(crate) const GROUP_PREFIX: &str = "mxv-db-";

/// The line that PostgreSQL writes to its log once it accepts connections,
/// which the readiness check of [`POSTGRES_APP`] waits for.
pub(crate) const READY_LINE: &str = "database system is ready to accept connections";

/// The prefix of libpq's variables. A process that needs a postgres
/// service receives only the ones that mxv sets, and its manifest may set
/// none.
pub(crate) const PG_PREFIX: &str = "PG";

/// The most bytes of a PostgreSQL name. PostgreSQL cuts a longer name to
/// this length, so a longer role name would not match the URL's user.
pub(crate) const MOST_NAME_BYTES: usize = 63;

/// The prefix of the names that PostgreSQL keeps for its own roles.
pub(crate) const RESERVED_ROLE_PREFIX: &str = "pg_";

/// The role names that PostgreSQL refuses even when they are quoted.
pub(crate) const RESERVED_ROLES: [&str; 2] = ["public", "none"];

/// The databases that `initdb` makes in every cluster. A service of one of
/// these names would reuse a template, which no process may connect to, or
/// the maintenance database `postgres`, where a process of a service with
/// `createdb` may only create and drop databases.
pub(crate) const CLUSTER_DATABASES: [&str; 3] = ["postgres", "template0", "template1"];

/// Returns the group role that owns the database of the service `service`.
#[must_use]
pub(crate) fn group(service: &str) -> String {
    format!("{GROUP_PREFIX}{service}")
}

/// Returns the most bytes of a postgres service's name, so that its group
/// role fits in [`MOST_NAME_BYTES`].
pub(crate) const fn most_service_bytes() -> usize {
    MOST_NAME_BYTES - GROUP_PREFIX.len()
}

/// Returns the URL that the role `role` with the password `password`
/// connects to the database `database` with, on the host port `port`.
#[must_use]
pub(crate) fn url(role: &str, password: &str, port: &str, database: &str) -> String {
    format!(
        "postgres://{role}:{password}@{host}:{port}/{database}",
        host = crate::service::HOST
    )
}

/// The variable that gives `mxv phase postgres` the superuser's password.
pub const PASSWORD_VARIABLE: &str = "MXV_POSTGRES_PASSWORD";

/// The variable that gives `mxv phase provision` the workspace's secret,
/// from which it derives each role's password.
pub const SECRET_VARIABLE: &str = "MXV_SERVICES_SECRET";

/// The setting that keeps the text of a statement that fails out of the
/// server's log, where `ALTER ROLE ... PASSWORD` would put a password.
pub(crate) const NO_STATEMENT_LOG: &str = "log_min_error_statement=panic";

/// How long `initdb` may take.
const INITDB_WAIT: Duration = Duration::from_secs(120);

/// How long the single-user `postgres` that sets the superuser's password
/// may take, which includes the replay of the write-ahead log after a
/// crash.
const SINGLE_WAIT: Duration = Duration::from_secs(300);

/// The settings that every start of the server passes, after the data
/// directory and the port: it listens on 127.0.0.1 alone and makes no Unix
/// socket, so no socket path limit applies and no file grants access.
const SERVER_SETTINGS: [&str; 4] = [
    "-c",
    "listen_addresses=127.0.0.1",
    "-c",
    "unix_socket_directories=",
];

/// The workspace's cluster as `mxv phase postgres` runs it: the host's
/// `postgres` program, with `initdb` beside it, the workspace's service
/// data and the host port.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cluster {
    /// The absolute path of `postgres`.
    pub program: PathBuf,
    /// The major version that the program printed at planning.
    pub major: u32,
    /// The workspace's service data.
    pub data: ServiceData,
    /// The host port the server listens on.
    pub port: u16,
}

/// Why `mxv phase postgres` could not prepare the cluster.
#[derive(Debug)]
#[non_exhaustive]
pub enum ClusterError {
    /// The cluster was made by another major version of PostgreSQL:
    /// `mxv::postgres::cluster_version`.
    Version {
        /// The cluster's directory.
        dir: PathBuf,
        /// The major version that made the cluster.
        cluster: String,
        /// The major version of the host's `postgres`.
        server: u32,
    },
    /// `initdb` failed or did not finish: `mxv::postgres::init`.
    Init {
        /// What `initdb` did, such as `exited with an error`.
        what: &'static str,
    },
    /// The single-user `postgres` that sets the superuser's password
    /// failed: `mxv::postgres::init`.
    Password {
        /// What it did, such as `exited with an error`.
        what: &'static str,
    },
    /// The cluster's `PG_VERSION` could not be read, or the cluster's
    /// directory holds files and no `PG_VERSION`, so mxv cannot tell which
    /// major version made it and runs no `initdb` over it:
    /// `mxv::postgres::cluster_unreadable`.
    Unreadable {
        /// The `PG_VERSION` file.
        file: PathBuf,
        /// The error that reading it gave.
        source: std::io::Error,
    },
    /// A directory of the service data could not be written.
    Unwritable(crate::Error),
}

impl ClusterError {
    /// Returns the code of the failure.
    #[must_use]
    pub const fn code(&self) -> &'static str {
        match self {
            Self::Version { .. } => "mxv::postgres::cluster_version",
            Self::Unreadable { .. } => "mxv::postgres::cluster_unreadable",
            Self::Init { .. } | Self::Password { .. } => "mxv::postgres::init",
            Self::Unwritable(_) => "mxv::file::unwritable",
        }
    }
}

impl fmt::Display for ClusterError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Version {
                dir,
                cluster,
                server,
            } => write!(
                formatter,
                "the cluster {} was made by PostgreSQL {cluster}, and the postgres on PATH is version {server}, which cannot open it, so mxv started no postgres and changed nothing in the cluster",
                path_in_quotes(dir)
            ),
            Self::Unreadable { file, source } => write!(
                formatter,
                "the cluster's version file {} cannot be read ({source}), so mxv cannot tell which PostgreSQL made the cluster, runs no initdb over it and changed nothing in it",
                path_in_quotes(file)
            ),
            Self::Init { what } => write!(
                formatter,
                "initdb {what} while it made the cluster, and its output is above in this log; the next start deletes the unfinished cluster and runs initdb again"
            ),
            Self::Password { what } => write!(
                formatter,
                "the single-user postgres that sets the superuser's password {what}, and its output is above in this log"
            ),
            Self::Unwritable(error) => error.fmt(formatter),
        }
    }
}

impl std::error::Error for ClusterError {}

/// Writes the message of the postgres service `service` of the checkout
/// `checkout`, whose file is `path` and whose merged name leaves no room for
/// the name of its group role.
pub(crate) fn write_name_too_long(
    formatter: &mut fmt::Formatter<'_>,
    path: &Path,
    checkout: &str,
    service: &str,
) -> fmt::Result {
    write!(
        formatter,
        "{} of the checkout {}: the postgres service `{service}` has a merged name of {} bytes, more than the {} that its group role leaves within PostgreSQL's limit of {MOST_NAME_BYTES}",
        path.file_name().map_or(path, Path::new).display(),
        in_quotes(checkout),
        service.len(),
        most_service_bytes()
    )
}

/// Returns what a run of a program did, as an error's message says it.
const fn what(ran: &Ran) -> Option<&'static str> {
    match ran {
        Ran::Exited { success: true, .. } => None,
        Ran::Exited { .. } => Some("exited with an error"),
        Ran::Unstartable => Some("could not be started"),
        Ran::TimedOut => Some("did not finish in time"),
    }
}

/// What the cluster's directory holds, as its `PG_VERSION` file tells.
#[derive(Debug)]
pub(crate) enum ClusterState {
    /// No cluster: the directory is missing or empty.
    Absent,
    /// A cluster that the major version it holds made.
    Major(String),
    /// A cluster whose `PG_VERSION` cannot be read, or a directory that
    /// holds files and no `PG_VERSION`, as [`ClusterError::Unreadable`]
    /// says.
    Unreadable(ClusterError),
}

/// Returns what the cluster's directory `dir` holds. Only a `PG_VERSION`
/// that is missing from a missing or empty directory means no cluster, so
/// `initdb` never runs over a cluster that mxv could not read.
pub(crate) fn cluster_state(dir: &Path) -> ClusterState {
    let file = dir.join("PG_VERSION");
    let unreadable = |source| {
        ClusterState::Unreadable(ClusterError::Unreadable {
            file: file.clone(),
            source,
        })
    };
    match store::read_to_string(&file) {
        Ok(text) => ClusterState::Major(text.trim().to_owned()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            match store::read_dir(dir).map(|mut entries| entries.next().is_none()) {
                Ok(true) => ClusterState::Absent,
                Err(listed) if listed.kind() == std::io::ErrorKind::NotFound => {
                    ClusterState::Absent
                }
                Ok(false) | Err(_) => unreadable(error),
            }
        }
        Err(error) => unreadable(error),
    }
}

/// Prepares the cluster for a start: it checks that the cluster's major
/// version is the server's, refuses a cluster whose version it cannot
/// read, makes the cluster with `initdb` when there is none, and sets the superuser's password to `password` in single-user
/// mode, so a replaced secret takes effect. The single-user run sets
/// `log_min_error_statement` to `panic`, so a statement that fails leaves
/// no password in the log. `initdb` writes into
/// `postgres.init/`, which an earlier `initdb` that stopped partway leaves
/// and this deletes first, and is renamed to `postgres/` once it exits
/// with 0. The password reaches each program on its standard input.
///
/// # Errors
///
/// Returns [`ClusterError`] for the first step that fails.
pub fn prepare(cluster: &Cluster, password: &Redacted) -> Result<(), ClusterError> {
    let dir = cluster.data.postgres();
    match cluster_state(&dir) {
        ClusterState::Major(major) if major != cluster.major.to_string() => {
            return Err(ClusterError::Version {
                dir,
                cluster: major,
                server: cluster.major,
            });
        }
        ClusterState::Major(_) => {}
        ClusterState::Absent => init(cluster, password)?,
        ClusterState::Unreadable(error) => return Err(error),
    }
    let words = [
        cluster.program.display().to_string(),
        "--single".to_owned(),
        "-D".to_owned(),
        dir.display().to_string(),
        "-c".to_owned(),
        "unix_socket_directories=".to_owned(),
        "-c".to_owned(),
        NO_STATEMENT_LOG.to_owned(),
        "postgres".to_owned(),
    ];
    let statement = format!(
        "ALTER ROLE {} PASSWORD {}\n",
        identifier(SUPERUSER),
        literal(password.expose_secret())
    );
    let ran = process::run_logged(
        &words,
        &[],
        &[PASSWORD_VARIABLE],
        statement.into_bytes(),
        SINGLE_WAIT,
    );
    what(&ran).map_or(Ok(()), |what| Err(ClusterError::Password { what }))
}

/// Makes the cluster with `initdb` in `postgres.init/` and renames it.
fn init(cluster: &Cluster, password: &Redacted) -> Result<(), ClusterError> {
    let unwritable = ClusterError::Unwritable;
    store::private_dir(cluster.data.dir()).map_err(unwritable)?;
    let init_dir = cluster.data.postgres_init();
    if init_dir.exists() {
        crate::disk::remove_tree(cluster.data.dir(), POSTGRES_INIT_DIR).map_err(
            |(path, source)| ClusterError::Unwritable(crate::Error::Unwritable { path, source }),
        )?;
    }
    let initdb = cluster
        .program
        .with_file_name("initdb")
        .display()
        .to_string();
    let words = [
        initdb,
        "-D".to_owned(),
        init_dir.display().to_string(),
        "-U".to_owned(),
        SUPERUSER.to_owned(),
        "--pwfile=/dev/stdin".to_owned(),
        "--auth=scram-sha-256".to_owned(),
        "--encoding=UTF8".to_owned(),
        "--no-locale".to_owned(),
    ];
    let input = format!("{}\n", password.expose_secret()).into_bytes();
    let ran = process::run_logged(&words, &[], &[PASSWORD_VARIABLE], input, INITDB_WAIT);
    if let Some(what) = what(&ran) {
        return Err(ClusterError::Init { what });
    }
    store::move_aside(&init_dir, &cluster.data.postgres()).map_err(unwritable)
}

/// Replaces mxv with the server, which phase's keeper supervises and stops
/// with SIGINT, PostgreSQL's fast shutdown. It returns only when the server
/// cannot be started.
#[must_use]
pub fn serve(cluster: &Cluster) -> std::io::Error {
    let mut words = vec![
        cluster.program.display().to_string(),
        "-D".to_owned(),
        cluster.data.postgres().display().to_string(),
        "-p".to_owned(),
        cluster.port.to_string(),
    ];
    words.extend(SERVER_SETTINGS.iter().map(|setting| (*setting).to_owned()));
    process::exec(&words, &[PASSWORD_VARIABLE])
}

/// Returns `name` as a quoted SQL identifier.
pub(crate) fn identifier(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// Returns `text` as a quoted SQL string literal.
pub(crate) fn literal(text: &str) -> String {
    format!("'{}'", text.replace('\'', "''"))
}
