//! The provisioning of a workspace's mysql services: one database for each
//! service and one account for each need, as
//! `crate::service::native::mysql` names them.
//!
//! `mxv-provision` runs the host's `mysql` client as the admin over the
//! server's socket. The admin's password reaches it through an option
//! file, mode 0600, in `mysql.run/`, which the run deletes when it ends and
//! the next run writes again. The client still reads `~/.mylogin.cnf` after
//! that file, and reads `MYSQL_HOST`, `MYSQL_TCP_PORT`, `MYSQL_UNIX_PORT`
//! and `MYSQL_PWD`, any of which could send the admin's password to another
//! server. So every call names `--host=localhost` and the socket on its
//! command line, which win over both, sets `MYSQL_TEST_LOGIN_FILE` to a
//! path in `mysql.run/` that mxv never creates, and removes those
//! variables. Statements and passwords reach the client on its standard
//! input, so no password is on a command line.
//!
//! Each run first takes away every account that no need names: it locks
//! each, ends its sessions, drops the ones that define no view, trigger,
//! routine or event, and ends every session of an account that no need
//! names again. An account that defines such an object stays locked,
//! because MySQL runs the object with that account's rights and dropping
//! it would break the object for every other unit; a later run drops it
//! once it defines nothing. The run logs each such account with its
//! objects, and `mxv up` names them too, as the `kept` module describes.
//! Only then does the run create each database and account, set every
//! password from the secret, unlock the account and grant it its database
//! alone. It never drops a database.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use secrecy::ExposeSecret;
use serde::{Deserialize, Serialize};

use super::ProvisionError;
use crate::clock;
use crate::disk::service_data::{ServiceData, ServiceSecret};
use crate::manifest::Manifest;
use crate::process::{self, Ran};
use crate::service::native::mysql::server::{self, ADMIN};
use crate::service::native::mysql::{
    self, account, grant_pattern, identifier, literal, task_account,
};
use crate::service::native::postgres::SECRET_VARIABLE;
use crate::service::{HOST, ServiceKind};
use crate::store;

mod kept;
#[cfg(test)]
mod tests;

pub(crate) use kept::kept_accounts;

/// The option file in `mysql.run/` that gives the client the admin's
/// password.
const OPTION_FILE: &str = "client.cnf";

/// The login file in `mysql.run/` that `MYSQL_TEST_LOGIN_FILE` names, which
/// mxv never creates, so the client reads no login file.
const NO_LOGIN_FILE: &str = "no-login-file";

/// The client variables that could move the client's connection or give
/// it another password, which every call removes.
pub(crate) const CLIENT_VARIABLES: [&str; 4] = [
    "MYSQL_HOST",
    "MYSQL_TCP_PORT",
    "MYSQL_UNIX_PORT",
    "MYSQL_PWD",
];

/// How many seconds the client may wait to connect.
const CONNECT_SECONDS: &str = "10";

/// The accounts that MySQL keeps for itself, which no run locks or drops.
const SYSTEM_ACCOUNTS: [&str; 3] = ["mysql.sys", "mysql.session", "mysql.infoschema"];

/// The query that lists every account.
const ACCOUNTS: &str = "SELECT user, host FROM mysql.user;";

/// The query that lists every client connection other than the run's own,
/// with its account's user name, or `NULL` while it is still logging in.
/// MySQL's own foreground threads, such as the event scheduler, are no
/// client connections, and `KILL` refuses them with ERROR 1094.
const SESSIONS: &str = "SELECT PROCESSLIST_ID, IFNULL(PROCESSLIST_USER, '') FROM performance_schema.threads WHERE NAME = 'thread/sql/one_connection' AND PROCESSLIST_ID IS NOT NULL AND PROCESSLIST_ID <> CONNECTION_ID();";

/// How long a run waits for the sessions it ended to leave the listing.
const SESSIONS_GONE_WAIT: Duration = Duration::from_secs(2);

/// The query that lists the account of each view, trigger, routine and
/// event, as `user@host`.
const DEFINERS: &str = "SELECT DEFINER FROM information_schema.VIEWS UNION SELECT DEFINER FROM information_schema.TRIGGERS UNION SELECT DEFINER FROM information_schema.ROUTINES UNION SELECT DEFINER FROM information_schema.EVENTS;";

/// The databases and accounts of a workspace's mysql services, and how
/// `mxv-provision` reaches the server.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct MysqlSpec {
    /// The absolute path of the host's `mysql` client.
    pub client: PathBuf,
    /// The server's run directory, `mysql.run/` of the service data, which
    /// holds its socket.
    pub run: PathBuf,
    /// The server's socket.
    pub socket: PathBuf,
    /// The databases, one for each mysql service.
    pub databases: BTreeSet<String>,
    /// The accounts, each with the database it may use.
    pub accounts: BTreeMap<String, String>,
}

impl MysqlSpec {
    /// Returns the spec of the mysql services of `manifest`, with the
    /// client `client` and the service data `data`, or `None` when the
    /// manifest has no mysql service. Each need logs in as
    /// [`account`]`(unit, database)`, where the unit takes the manifest's
    /// [`Manifest::mysql_prefix`], and every task as
    /// [`task_account`]`(database)`.
    pub(crate) fn of(
        manifest: &Manifest,
        client: &Path,
        data: Option<&ServiceData>,
    ) -> Option<Self> {
        let prefix = manifest.mysql_prefix.as_deref();
        let database = |name: &str| mysql::database(prefix, name);
        let databases: BTreeSet<String> = manifest
            .services
            .iter()
            .filter(|(_, service)| service.kind == ServiceKind::Mysql)
            .map(|(name, _)| database(name))
            .collect();
        if databases.is_empty() {
            return None;
        }
        let mut accounts = BTreeMap::new();
        for (name, process) in &manifest.processes {
            let unit = database(name);
            for (service, _) in manifest
                .needed(process)
                .filter(|(_, service)| service.kind == ServiceKind::Mysql)
            {
                let database = database(service);
                accounts.insert(account(&unit, &database), database);
            }
        }
        for database in &databases {
            accounts.insert(task_account(database), database.clone());
        }
        let data = data
            .cloned()
            .unwrap_or_else(|| ServiceData::at(PathBuf::from("/services")));
        Some(Self {
            client: client.to_path_buf(),
            run: data.mysql_run(),
            socket: server::socket(&data),
            databases,
            accounts,
        })
    }

    /// Returns the command line of every call of the client: the option
    /// file `option_file` first, as the client requires, then the host and
    /// the socket, which win over a login file and the client variables.
    pub(crate) fn words(&self, option_file: &Path) -> Vec<String> {
        vec![
            self.client.display().to_string(),
            format!("--defaults-file={}", option_file.display()),
            "--host=localhost".to_owned(),
            format!("--socket={}", self.socket.display()),
            "--protocol=SOCKET".to_owned(),
            format!("--connect-timeout={CONNECT_SECONDS}"),
            "--batch".to_owned(),
            "--skip-column-names".to_owned(),
        ]
    }

    /// Reports whether the account `user`@`host` stays as it is: the
    /// admin, one of MySQL's own, or an account that a need names.
    fn kept(&self, user: &str, host: &str) -> bool {
        (user == ADMIN && host == "localhost")
            || (SYSTEM_ACCOUNTS.contains(&user) && host == "localhost")
            || (host == HOST && self.accounts.contains_key(user))
    }

    /// Reports whether a session of the user `user` stays: the admin's,
    /// one of MySQL's own, or one of an account that a need names. A
    /// session that is still logging in has no user yet and ends too.
    fn session_kept(&self, user: &str) -> bool {
        user == ADMIN || SYSTEM_ACCOUNTS.contains(&user) || self.accounts.contains_key(user)
    }

    /// Returns the statements that end each session of `rows`, as
    /// [`SESSIONS`] lists them, whose user [`Self::session_kept`] does not
    /// keep.
    pub(crate) fn kills(&self, rows: &[Vec<String>]) -> String {
        self.ending(rows)
            .iter()
            .fold(String::new(), |mut sql, (id, _)| {
                let _ = writeln!(sql, "KILL CONNECTION {id};");
                sql
            })
    }

    /// Returns the id and user of each session of `rows`, as [`SESSIONS`]
    /// lists them, whose user [`Self::session_kept`] does not keep.
    fn ending<'r>(&self, rows: &'r [Vec<String>]) -> Vec<(&'r str, &'r str)> {
        rows.iter()
            .filter_map(|row| match row.as_slice() {
                [id, user]
                    if !self.session_kept(user) && id.bytes().all(|byte| byte.is_ascii_digit()) =>
                {
                    Some((id.as_str(), user.as_str()))
                }
                _ => None,
            })
            .collect()
    }

    /// Returns the accounts of `rows`, as [`ACCOUNTS`] lists them, that
    /// [`Self::kept`] does not keep.
    pub(crate) fn stale(&self, rows: &[Vec<String>]) -> Vec<(String, String)> {
        rows.iter()
            .filter_map(|row| match row.as_slice() {
                [user, host] if !self.kept(user, host) => Some((user.clone(), host.clone())),
                _ => None,
            })
            .collect()
    }

    /// Returns the statements that create each database and account, set
    /// each account's password from `secret`, unlock it and grant it its
    /// database alone.
    pub(crate) fn creates(&self, secret: &ServiceSecret) -> String {
        let mut sql = String::new();
        for database in &self.databases {
            let _ = writeln!(
                sql,
                "CREATE DATABASE IF NOT EXISTS {};",
                identifier(database)
            );
        }
        for (name, database) in &self.accounts {
            let user = user(name, HOST);
            let password = literal(secret.password(name).expose_secret());
            let _ = writeln!(
                sql,
                "CREATE USER IF NOT EXISTS {user} IDENTIFIED BY {password};"
            );
            let _ = writeln!(
                sql,
                "ALTER USER {user} IDENTIFIED BY {password} ACCOUNT UNLOCK;"
            );
            let _ = writeln!(
                sql,
                "GRANT ALL ON {}.* TO {user};",
                identifier(&grant_pattern(database))
            );
        }
        sql
    }
}

/// Returns the account `name`@`host` as a statement writes it.
fn user(name: &str, host: &str) -> String {
    format!("{}@{}", literal(name), literal(host))
}

/// Returns the statements that lock each account of `stale`.
pub(crate) fn locks(stale: &[(String, String)]) -> String {
    stale.iter().fold(String::new(), |mut sql, (name, host)| {
        let _ = writeln!(
            sql,
            "ALTER USER IF EXISTS {} ACCOUNT LOCK;",
            user(name, host)
        );
        sql
    })
}

/// Returns the statements that drop each account of `stale` that defines
/// none of the objects that `definers` lists, as [`DEFINERS`] does.
pub(crate) fn drops(stale: &[(String, String)], definers: &BTreeSet<String>) -> String {
    stale
        .iter()
        .filter(|(name, host)| !definers.contains(&format!("{name}@{host}")))
        .fold(String::new(), |mut sql, (name, host)| {
            let _ = writeln!(sql, "DROP USER IF EXISTS {};", user(name, host));
            sql
        })
}

/// One run of the client against the server, as the provisioning or `mxv
/// up` makes it, whose caller writes the option file before the run and
/// deletes it after.
struct Run<'a> {
    /// The spec.
    spec: &'a MysqlSpec,
    /// The option file that gives the client the admin's password.
    option_file: PathBuf,
    /// When the run must end.
    deadline: Instant,
    /// Whether the client's errors are dropped, as `mxv up` drops them,
    /// rather than written to mxv's standard error, which the log of
    /// `mxv-provision` holds.
    quiet: bool,
}

impl Run<'_> {
    /// Runs the client with `sql` on its standard input, and returns its
    /// rows, each split at tabs.
    fn call(&self, sql: &str) -> Result<Vec<Vec<String>>, ProvisionError> {
        let login = self.spec.run.join(NO_LOGIN_FILE).display().to_string();
        let mut unset = CLIENT_VARIABLES.to_vec();
        unset.push(SECRET_VARIABLE);
        let wait = self
            .deadline
            .saturating_duration_since(clock::now())
            .max(Duration::from_secs(1));
        let ran = process::run_queried(
            &self.spec.words(&self.option_file),
            &[("MYSQL_TEST_LOGIN_FILE", login.as_str())],
            &unset,
            sql.as_bytes().to_vec(),
            wait,
            self.quiet,
        );
        let failed = match ran {
            Ran::Exited {
                success: true,
                stdout,
            } => {
                return Ok(String::from_utf8_lossy(&stdout)
                    .lines()
                    .map(|line| line.split('\t').map(str::to_owned).collect())
                    .collect());
            }
            Ran::Exited { .. } => "exited with an error, which it wrote above",
            Ran::Unstartable => "could not be started",
            Ran::TimedOut => "did not finish before the deadline",
        };
        Err(ProvisionError::Mysql {
            message: format!("{} {failed}", self.spec.client.display()),
        })
    }

    /// Ends every session that no need names. A session that ended before
    /// its `KILL` makes the client fail, so the run lists the sessions
    /// again and ends each that is still there, one at a time. A session
    /// that is still listed after that, and after [`SESSIONS_GONE_WAIT`],
    /// fails the run, which then creates nothing.
    fn end_sessions(&self) -> Result<(), ProvisionError> {
        let kills = self.spec.kills(&self.call(SESSIONS)?);
        if kills.is_empty() || self.call(&kills).is_ok() {
            return Ok(());
        }
        for kill in self.spec.kills(&self.call(SESSIONS)?).lines() {
            // A session may end between the listing and its kill, so the
            // listing below decides whether the run failed.
            let _ = self.call(kill);
        }
        let until = clock::now() + SESSIONS_GONE_WAIT;
        loop {
            let rows = self.call(SESSIONS)?;
            let left = self.spec.ending(&rows);
            if left.is_empty() {
                return Ok(());
            }
            if clock::now() >= until {
                let named: Vec<String> = left
                    .iter()
                    .map(|(id, user)| format!("{id} ({user})"))
                    .collect();
                return Err(ProvisionError::Mysql {
                    message: format!(
                        "the sessions {} of accounts that no need names are still open after mxv ended them, so the run created nothing",
                        named.join(", ")
                    ),
                });
            }
            clock::pause(Duration::from_millis(100));
        }
    }
}

/// Creates the databases and accounts of `spec` with the client, whose
/// errors land in the log of `mxv-provision`, after taking away every
/// account that no need names, and logs one line.
///
/// # Errors
///
/// Returns [`ProvisionError::NoSecret`] without a secret, and
/// [`ProvisionError::Mysql`] when the option file cannot be written, a
/// call of the client fails or the deadline passes.
pub(crate) fn provision(
    spec: &MysqlSpec,
    secret: Option<&ServiceSecret>,
    deadline: Instant,
    log: &mut dyn FnMut(&str),
) -> Result<(), ProvisionError> {
    let secret = secret.ok_or(ProvisionError::NoSecret)?;
    let option_file = spec.run.join(OPTION_FILE);
    let unwritable = |error: crate::Error| ProvisionError::Mysql {
        message: error.to_string(),
    };
    store::write_file_with(&option_file, 0o600, |file| {
        use std::io::Write as _;
        let text = format!(
            "[client]\nuser={ADMIN}\npassword={}\n",
            secret.password(ADMIN).expose_secret()
        );
        file.write_all(text.as_bytes())
            .map_err(|source| crate::Error::Unwritable {
                path: option_file.clone(),
                source,
            })
    })
    .map_err(unwritable)?;
    let run = Run {
        spec,
        option_file: option_file.clone(),
        deadline,
        quiet: false,
    };
    let result = provision_with(&run, secret);
    let _ = std::fs::remove_file(&option_file);
    for kept in &result? {
        log(&kept::kept_line(kept));
    }
    log(&format!(
        "mysql databases {} and their accounts exist",
        spec.databases
            .iter()
            .cloned()
            .collect::<Vec<_>>()
            .join(", ")
    ));
    Ok(())
}

/// Takes away every account that no need names, then creates what `run`'s
/// spec names, as [`provision`] describes, and returns each account that
/// stays locked because it defines objects, with them.
fn provision_with(
    run: &Run<'_>,
    secret: &ServiceSecret,
) -> Result<Vec<kept::Kept>, ProvisionError> {
    let stale = run.spec.stale(&run.call(ACCOUNTS)?);
    let mut kept = Vec::new();
    if !stale.is_empty() {
        run.call(&locks(&stale))?;
        run.end_sessions()?;
        let definers: BTreeSet<String> = run
            .call(DEFINERS)?
            .into_iter()
            .filter_map(|row| row.into_iter().next())
            .collect();
        let dropped = drops(&stale, &definers);
        if !dropped.is_empty() {
            run.call(&dropped)?;
        }
        // DEFINERS lists each account once, so it stays short and decides
        // the drops; OBJECTS names at most ten objects of each account and
        // only reports, so it runs only when an account was kept.
        if stale
            .iter()
            .any(|(name, host)| definers.contains(&format!("{name}@{host}")))
        {
            kept = kept::kept(&stale, &run.call(kept::OBJECTS)?);
        }
    }
    run.end_sessions()?;
    run.call(&run.spec.creates(secret))?;
    Ok(kept)
}
