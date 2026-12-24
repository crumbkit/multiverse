//! The names of the `mysql` kind: which database names MySQL accepts, the
//! account that each need logs in as, the pattern that grants an account
//! its database alone, and the URL that a process receives.
//!
//! Every mysql service of a workspace is one database of one server. Each
//! need logs in as its own account, [`account`]`(unit, database)`, and
//! every task as the account of the unit [`TASK_UNIT`]. MySQL holds an
//! account name of at most [`MOST_ACCOUNT_BYTES`] bytes, so a longer name
//! keeps its first bytes and ends with 8 hex digits of its SHA-256, which
//! keeps two long names with one start apart. [`needs`] lists every account
//! of a manifest, and [`account_clash`] finds two names that get one
//! account all the same.

use std::collections::BTreeMap;
use std::fmt;
use std::path::Path;

use sha2::{Digest as _, Sha256};

use crate::manifest::Manifest;
use crate::printable::in_quotes;
use crate::service::ServiceKind;

pub(crate) mod server;
#[cfg(test)]
mod tests;

/// The host app that runs the workspace's MySQL server.
pub const MYSQL_APP: &str = "mxv-mysql";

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
#[non_exhaustive]
pub enum DatabaseProblem {
    /// The name holds more than 64 bytes, MySQL's limit.
    TooLong {
        /// The database name.
        name: String,
    },
    /// The name is one of MySQL's own schemas, `mysql`,
    /// `information_schema`, `performance_schema` and `sys`, in any case.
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
    /// Two different account names, each `<unit>.<database>`, get one
    /// account, because mxv shortens a name of more than 32 bytes, MySQL's
    /// limit. A task's name has the unit `mxv-task`.
    AccountClash {
        /// The earlier name, before it is shortened.
        name: String,
        /// The later name, before it is shortened.
        other: String,
        /// The account of both.
        account: String,
    },
}

impl fmt::Display for DatabaseProblem {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooLong { name } => write!(
                formatter,
                "the database name {} of {} bytes, more than MySQL's limit of {MOST_DATABASE_BYTES}",
                in_quotes(name),
                name.len()
            ),
            Self::System { name } => write!(
                formatter,
                "the database name {}, which is one of MySQL's own schemas: {}",
                in_quotes(name),
                schema_list()
            ),
            Self::CaseClash { name, other } => write!(
                formatter,
                "the database name {}, which differs only in case from {}, and MySQL on macOS keeps the two as one database",
                in_quotes(name),
                in_quotes(other)
            ),
            Self::AccountClash {
                name,
                other,
                account,
            } => write!(
                formatter,
                "the MySQL accounts {} and {} would both be named {}, because mxv shortens an account name longer than {MOST_ACCOUNT_BYTES} bytes, MySQL's limit",
                in_quotes(name),
                in_quotes(other),
                in_quotes(account)
            ),
        }
    }
}

/// Writes the message of a mysql service `service` whose database MySQL
/// cannot hold: the file of the checkout `checkout` with the checkout's
/// folder, or the manifest `path` itself, then what is wrong. An
/// [`DatabaseProblem::AccountClash`] can concern two services, so its
/// message names the two accounts in place of `service`.
pub(crate) fn write_problem(
    formatter: &mut fmt::Formatter<'_>,
    path: &Path,
    checkout: Option<&str>,
    service: &str,
    problem: &DatabaseProblem,
) -> fmt::Result {
    match checkout {
        Some(checkout) => write!(
            formatter,
            "{} of the checkout {}",
            path.file_name().map_or(path, Path::new).display(),
            in_quotes(checkout)
        )?,
        None => write!(formatter, "{}", in_quotes(&path.display()))?,
    }
    match problem {
        DatabaseProblem::AccountClash { .. } => write!(formatter, ": {problem}"),
        DatabaseProblem::TooLong { .. }
        | DatabaseProblem::System { .. }
        | DatabaseProblem::CaseClash { .. } => {
            write!(
                formatter,
                ": the mysql service {} has {problem}",
                in_quotes(service)
            )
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

/// Returns the database of the mysql service `name`: `<prefix>-<name>`
/// with a prefix, as a checkout's own `mxv.toml` gives it in a workspace
/// with one checkout, or `name` itself.
pub(crate) fn database(prefix: Option<&str>, name: &str) -> String {
    prefix.map_or_else(|| name.to_owned(), |prefix| format!("{prefix}-{name}"))
}

/// One account of a manifest's mysql services: a process's for a database
/// that it needs, or the tasks' for a database.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Need {
    /// The mysql service, as the manifest names it.
    pub(crate) service: String,
    /// The service's database.
    pub(crate) database: String,
    /// The account's name before it is shortened, `<unit>.<database>`.
    pub(crate) name: String,
    /// The account.
    pub(crate) account: String,
}

impl Need {
    /// Returns the need of the unit `unit` for the database `database` of
    /// the mysql service `service`.
    fn of(unit: &str, service: &str, database: String) -> Self {
        Self {
            service: service.to_owned(),
            name: account_name(unit, &database),
            account: account(unit, &database),
            database,
        }
    }
}

/// Returns every account of the mysql services of `manifest`: one for each
/// need of each process, where the unit and the database take the
/// manifest's [`Manifest::mysql_prefix`], and then the tasks' account of
/// each database.
pub(crate) fn needs(manifest: &Manifest) -> Vec<Need> {
    let prefix = manifest.mysql_prefix.as_deref();
    needs_of_units(manifest, &|unit| database(prefix, unit))
}

/// Returns the accounts as [`needs`] does, where each unit has the name
/// that `named` gives it.
pub(crate) fn needs_of_units(manifest: &Manifest, named: &dyn Fn(&str) -> String) -> Vec<Need> {
    let prefixed = |name: &str| database(manifest.mysql_prefix.as_deref(), name);
    let processes = manifest.processes.iter().flat_map(|(unit, process)| {
        manifest
            .needed(process)
            .filter(|(_, service)| service.kind == ServiceKind::Mysql)
            .map(move |(service, _)| Need::of(&named(unit.as_str()), service, prefixed(service)))
    });
    let tasks = manifest
        .services
        .iter()
        .filter(|(_, service)| service.kind == ServiceKind::Mysql)
        .map(|(service, _)| Need::of(TASK_UNIT, service, prefixed(service)));
    processes.chain(tasks).collect()
}

/// Returns the first of `needs` whose account an earlier one with another
/// name has too, with the [`DatabaseProblem::AccountClash`] of the two, or
/// `None` when every name has an account of its own. Two needs with one
/// name, as a unit called `mxv-task` and the tasks have, are no clash of
/// shortened names, so this check passes them.
pub(crate) fn account_clash(needs: &[Need]) -> Option<(&Need, DatabaseProblem)> {
    let mut seen: BTreeMap<&str, &str> = BTreeMap::new();
    needs.iter().find_map(|need| {
        let earlier = *seen.entry(&need.account).or_insert(&need.name);
        (earlier != need.name).then(|| {
            let problem = DatabaseProblem::AccountClash {
                name: earlier.to_owned(),
                other: need.name.clone(),
                account: need.account.clone(),
            };
            (need, problem)
        })
    })
}

/// Returns the name of the account of the unit `unit` for the database
/// `database` before it is shortened, `<unit>.<database>`.
fn account_name(unit: &str, database: &str) -> String {
    format!("{unit}.{database}")
}

/// Returns the account that the unit `unit` logs in to the database
/// `database` as, `<unit>.<database>`. A name over [`MOST_ACCOUNT_BYTES`]
/// bytes keeps its first 23 bytes, adds `-` and ends with 8 hex digits of
/// the whole name's SHA-256, so it is always 32 bytes and one need always
/// gets the same account.
pub(crate) fn account(unit: &str, database: &str) -> String {
    let whole = account_name(unit, database);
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

/// Returns `text` as a quoted SQL string literal, with `'` and `\`
/// escaped, as MySQL reads a literal unless `NO_BACKSLASH_ESCAPES` is on.
pub(crate) fn literal(text: &str) -> String {
    format!("'{}'", text.replace('\\', "\\\\").replace('\'', "''"))
}

/// Returns `name` as a quoted SQL identifier.
pub(crate) fn identifier(name: &str) -> String {
    format!("`{}`", name.replace('`', "``"))
}
