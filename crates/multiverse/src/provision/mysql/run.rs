//! Runs the MySQL client and ends old sessions.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use super::{MysqlSpec, SESSIONS};
use crate::clock;
use crate::printable::in_quotes;
use crate::process::{self, Ran};
use crate::provision::ProvisionError;
use crate::service::native::postgres::SECRET_VARIABLE;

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

/// How long a run waits for the sessions it ended to leave the listing.
const SESSIONS_GONE_WAIT: Duration = Duration::from_secs(2);

/// One run of the client against the server, as the provisioning or `mxv
/// up` makes it, whose caller writes the option file before the run and
/// deletes it after.
pub(super) struct Run<'a> {
    /// The spec.
    pub(super) spec: &'a MysqlSpec,
    /// The option file that gives the client the admin's password.
    pub(super) option_file: PathBuf,
    /// When the run must end.
    pub(super) deadline: Instant,
    /// Whether the client's errors are dropped, as `mxv up` drops them,
    /// rather than written to mxv's standard error, which the log of
    /// `mxv-provision` holds.
    pub(super) quiet: bool,
}

impl Run<'_> {
    /// Runs the client with `sql` on its standard input, and returns its
    /// rows, each split at tabs.
    pub(super) fn call(&self, sql: &str) -> Result<Vec<Vec<String>>, ProvisionError> {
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
            message: format!("{} {failed}", in_quotes(&self.spec.client.display())),
        })
    }

    /// Ends every session that no need names. A session that ended before
    /// its `KILL` makes the client fail, so the run lists the sessions
    /// again and ends each that is still there, one at a time. A session
    /// that is still listed after that, and after [`SESSIONS_GONE_WAIT`],
    /// fails the run, which then creates nothing.
    pub(super) fn end_sessions(&self) -> Result<(), ProvisionError> {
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
                    .map(|(id, user)| format!("{id} ({user})", user = in_quotes(&user)))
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
