//! The names of the `mysql` kind: which database names MySQL accepts, the
//! account that each need logs in as, the pattern that grants an account
//! its database alone, and the URL that a process receives.
//!
//! Every mysql service of a workspace is one database of one server. Each
//! need logs in as its own account, [`account`]`(unit, database)`, and
//! every task as [`task_account`]`(database)`. MySQL holds an account name
//! of at most [`MOST_ACCOUNT_BYTES`] bytes, so a longer name keeps its
//! first bytes and ends with 8 hex digits of its SHA-256, which keeps two
//! long names with one start apart.

use std::fmt;

use sha2::{Digest as _, Sha256};

#[cfg(test)]
mod tests;

/// The most bytes of a MySQL database name. MySQL refuses a longer one
/// with error 1059.
pub(crate) const MOST_DATABASE_BYTES: usize = 64;

/// The most bytes of a MySQL account name. MySQL refuses a longer one with
/// error 1470.
pub(crate) const MOST_ACCOUNT_BYTES: usize = 32;

/// How many hex digits of a long account name's SHA-256 end its shortened
/// name.
const DIGEST_DIGITS: usize = 8;

/// The databases that every MySQL server holds for itself. A service of
/// one of these names would open the server's own tables.
pub(crate) const SYSTEM_SCHEMAS: [&str; 4] =
    ["mysql", "information_schema", "performance_schema", "sys"];

/// The unit name that every task's account starts with.
pub(crate) const TASK_UNIT: &str = "mxv-task";

/// Why MySQL cannot hold a database name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum DatabaseProblem {
    /// The name holds more than [`MOST_DATABASE_BYTES`] bytes.
    TooLong {
        /// The database name.
        name: String,
    },
    /// The name is one of [`SYSTEM_SCHEMAS`], in any case.
    System {
        /// The database name.
        name: String,
    },
    /// Two names differ only in case. MySQL on macOS stores each database
    /// as a folder of a case-insensitive file system, so it treats the two
    /// as one database.
    CaseClash {
        /// The later name.
        name: String,
        /// The earlier name it clashes with.
        other: String,
    },
}

impl fmt::Display for DatabaseProblem {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooLong { name } => write!(
                formatter,
                "the database name `{name}` of {} bytes, more than MySQL's limit of {MOST_DATABASE_BYTES}",
                name.len()
            ),
            Self::System { name } => write!(
                formatter,
                "the database name `{name}` is one of MySQL's own schemas, which are {}",
                schema_list()
            ),
            Self::CaseClash { name, other } => write!(
                formatter,
                "the database names `{name}` and `{other}` differ only in case, and MySQL on macOS keeps them as one database"
            ),
        }
    }
}

/// Returns [`SYSTEM_SCHEMAS`] as a sentence writes them, such as `mysql,
/// information_schema, performance_schema and sys`.
fn schema_list() -> String {
    match SYSTEM_SCHEMAS.split_last() {
        Some((last, rest)) => format!("{} and {last}", rest.join(", ")),
        None => String::new(),
    }
}

/// Checks that MySQL can hold a database named `name`.
///
/// # Errors
///
/// Returns [`DatabaseProblem::TooLong`] for a name over
/// [`MOST_DATABASE_BYTES`] bytes and [`DatabaseProblem::System`] for one of
/// [`SYSTEM_SCHEMAS`], compared without case.
pub(crate) fn check_database(name: &str) -> Result<(), DatabaseProblem> {
    if name.len() > MOST_DATABASE_BYTES {
        return Err(DatabaseProblem::TooLong {
            name: name.to_owned(),
        });
    }
    if SYSTEM_SCHEMAS
        .iter()
        .any(|schema| schema.eq_ignore_ascii_case(name))
    {
        return Err(DatabaseProblem::System {
            name: name.to_owned(),
        });
    }
    Ok(())
}

/// Returns the first of `names` that differs from an earlier one only in
/// case, as [`DatabaseProblem::CaseClash`], or `None` when no two do.
pub(crate) fn case_clash<'a>(names: impl IntoIterator<Item = &'a str>) -> Option<DatabaseProblem> {
    let mut seen: Vec<&str> = Vec::new();
    for name in names {
        if let Some(other) = seen
            .iter()
            .find(|other| **other != name && other.eq_ignore_ascii_case(name))
        {
            return Some(DatabaseProblem::CaseClash {
                name: name.to_owned(),
                other: (*other).to_owned(),
            });
        }
        seen.push(name);
    }
    None
}

/// Returns the account that the unit `unit` logs in to the database
/// `database` as, `<unit>.<database>`. A name over [`MOST_ACCOUNT_BYTES`]
/// bytes keeps its first 23 bytes, adds `-` and ends with 8 hex digits of
/// the whole name's SHA-256, so it is always 32 bytes and one need always
/// gets the same account.
pub(crate) fn account(unit: &str, database: &str) -> String {
    let whole = format!("{unit}.{database}");
    if whole.len() <= MOST_ACCOUNT_BYTES {
        return whole;
    }
    let mut kept = MOST_ACCOUNT_BYTES - DIGEST_DIGITS - 1;
    while !whole.is_char_boundary(kept) {
        kept -= 1;
    }
    let digest = Sha256::digest(whole.as_bytes());
    let hex: String = digest
        .iter()
        .take(DIGEST_DIGITS / 2)
        .map(|byte| format!("{byte:02x}"))
        .collect();
    format!("{}-{hex}", whole.get(..kept).unwrap_or_default())
}

/// Returns the account that every task logs in to the database `database`
/// as.
pub(crate) fn task_account(database: &str) -> String {
    account(TASK_UNIT, database)
}

/// Returns the pattern that grants the database `database` and no other.
/// A `GRANT` reads `_` and `%` in a database name as wildcards, so the
/// grant of `api_db` would also open `api-db`; the pattern escapes both,
/// and the backslash that escapes them.
pub(crate) fn grant_pattern(database: &str) -> String {
    let mut pattern = String::with_capacity(database.len());
    for letter in database.chars() {
        if matches!(letter, '_' | '%' | '\\') {
            pattern.push('\\');
        }
        pattern.push(letter);
    }
    pattern
}

/// Returns the URL that the account `account` with the password `password`
/// connects to the database `database` with, on the host port `port`.
pub(crate) fn url(account: &str, password: &str, port: &str, database: &str) -> String {
    format!(
        "mysql://{account}:{password}@{host}:{port}/{database}",
        host = crate::service::HOST
    )
}
