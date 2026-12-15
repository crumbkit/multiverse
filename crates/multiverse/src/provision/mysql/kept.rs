//! The accounts that a provisioning run keeps locked because they define a
//! view, trigger, routine or event, which MySQL keeps running with their
//! rights. `mxv-provision` logs a line for each such account, and `mxv up`
//! prints a warning for each once it has started the workspace.
//!
//! `mxv up` asks the running server as the admin, as `mxv-provision` does,
//! with the same host, socket, login file and variables. It never touches
//! `mysql.run/client.cnf`, which `mxv-provision` writes and deletes outside
//! `up`'s lock. It writes its own option file, mode 0600, in a fresh
//! directory `mysql.run/up-<random>/`, mode 0700, and removes both when its
//! queries end, whether they succeed or fail. A directory that an `up`
//! left when it died is removed by the next `up`, which holds the
//! workspace's lock.

use std::fmt::Write as _;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::time::Duration;

use super::{ACCOUNTS, MysqlSpec, OPTION_FILE, Run};
use crate::clock;
use crate::disk::service_data::ServiceSecret;
use crate::service::HOST;
use crate::service::native::mysql::server::ADMIN;
use crate::store;

/// The query that lists, for each account that defines a view, trigger,
/// routine or event, at most [`MOST_NAMED`] of those objects in order,
/// each with the account as `user@host`, its schema, its kind, its name
/// and how many objects the account defines in all.
pub(crate) const OBJECTS: &str = "SELECT DEFINER, s, k, n, total FROM (SELECT DEFINER, s, k, n, ROW_NUMBER() OVER (PARTITION BY DEFINER ORDER BY s, k, n) AS r, COUNT(*) OVER (PARTITION BY DEFINER) AS total FROM (SELECT DEFINER, TABLE_SCHEMA AS s, 'view' AS k, TABLE_NAME AS n FROM information_schema.VIEWS UNION ALL SELECT DEFINER, TRIGGER_SCHEMA, 'trigger', TRIGGER_NAME FROM information_schema.TRIGGERS UNION ALL SELECT DEFINER, ROUTINE_SCHEMA, 'routine', ROUTINE_NAME FROM information_schema.ROUTINES UNION ALL SELECT DEFINER, EVENT_SCHEMA, 'event', EVENT_NAME FROM information_schema.EVENTS) AS o) AS ranked WHERE r <= 10 ORDER BY DEFINER, s, k, n;";

/// The most objects that a line names. It counts the rest.
pub(crate) const MOST_NAMED: usize = 10;

/// The prefix of each directory that `mxv up` makes in `mysql.run/` for
/// its option file.
const UP_DIR_PREFIX: &str = "up-";

/// How long `mxv up`'s queries may take in all.
const UP_WAIT: Duration = Duration::from_secs(10);

/// A view, trigger, routine or event, as [`OBJECTS`] lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Object {
    /// The schema that holds it.
    pub(crate) schema: String,
    /// `view`, `trigger`, `routine` or `event`.
    pub(crate) kind: String,
    /// Its name.
    pub(crate) name: String,
}

/// An account that no need names and that a run keeps locked, because it
/// defines objects that MySQL runs with its rights.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Kept {
    /// The account's user name.
    pub(crate) user: String,
    /// The account's host.
    pub(crate) host: String,
    /// The first objects it defines, at most [`MOST_NAMED`].
    pub(crate) objects: Vec<Object>,
    /// How many objects it defines in all.
    pub(crate) total: usize,
}

/// Returns each account of `stale`, as [`MysqlSpec::stale`] returns them,
/// that defines an object of `rows`, as [`OBJECTS`] lists them, with its
/// objects. An account that a need names, the admin and MySQL's own
/// accounts are never stale, so they never appear.
pub(crate) fn kept(stale: &[(String, String)], rows: &[Vec<String>]) -> Vec<Kept> {
    stale
        .iter()
        .filter_map(|(user, host)| {
            let definer = format!("{user}@{host}");
            let mut objects = Vec::new();
            let mut total = 0;
            for row in rows {
                if let [found, schema, kind, name, count] = row.as_slice()
                    && *found == definer
                {
                    total = total.max(count.parse().unwrap_or(0));
                    if objects.len() < MOST_NAMED {
                        objects.push(Object {
                            schema: unescaped(schema),
                            kind: unescaped(kind),
                            name: unescaped(name),
                        });
                    }
                }
            }
            (!objects.is_empty()).then(|| Kept {
                user: unescaped(user),
                host: unescaped(host),
                total: total.max(objects.len()),
                objects,
            })
        })
        .collect()
}

/// How a line quotes a name: the log writes it bare, and `mxv up`'s
/// warning in backticks.
#[derive(Clone, Copy)]
enum Quote {
    /// The log of `mxv-provision`.
    Bare,
    /// The warning of `mxv up`.
    Backticks,
}

impl Quote {
    /// Returns `text` with each control character escaped, quoted.
    fn quoted(self, text: &str) -> String {
        let escaped = escaped(text);
        match self {
            Self::Bare => escaped,
            Self::Backticks => format!("`{escaped}`"),
        }
    }
}

/// Returns the line of the log of `mxv-provision` for `kept`.
pub(crate) fn kept_line(kept: &Kept) -> String {
    line(kept, Quote::Bare, "mysql account", "mxv-provision")
}

/// Returns the warning of `mxv up` for `kept`, without the `warning: ` and
/// the full stop that `mxv up` adds.
pub(crate) fn kept_warning(kept: &Kept) -> String {
    line(
        kept,
        Quote::Backticks,
        "the MySQL account",
        "`mxv-provision`",
    )
}

/// Returns the line for `kept` that starts with `account`, quotes each name
/// as `quote` says and names the program `provision`.
fn line(kept: &Kept, quote: Quote, account: &str, provision: &str) -> String {
    let user = if kept.host == HOST {
        quote.quoted(&kept.user)
    } else {
        quote.quoted(&format!("{}@{}", kept.user, kept.host))
    };
    let mut named: Vec<String> = kept
        .objects
        .iter()
        .map(|object| {
            format!(
                "the {} {}.{}",
                escaped(&object.kind),
                quote.quoted(&object.schema),
                quote.quoted(&object.name)
            )
        })
        .collect();
    let rest = kept.total.saturating_sub(kept.objects.len());
    if rest > 0 {
        named.push(format!(
            "{rest} more {}",
            if rest == 1 { "object" } else { "objects" }
        ));
    }
    let (runs, them) = if kept.total == 1 {
        ("runs", "it")
    } else {
        ("run", "them")
    };
    format!(
        "{account} {user} is no longer used but stays locked, because it owns {}, which still {runs} with its rights; drop {them} and the next {provision} run removes the account",
        listed(&named)
    )
}

/// Returns `items` joined with commas and a last `and`.
fn listed(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [one] => one.clone(),
        [first @ .., last] => format!("{} and {last}", first.join(", ")),
    }
}

/// Returns `text` with each control character written as `\u{..}`. Object
/// names come from a unit, and the line reaches a terminal.
fn escaped(text: &str) -> String {
    text.chars().fold(String::new(), |mut out, c| {
        if c.is_control() {
            let _ = write!(out, "\\u{{{:x}}}", u32::from(c));
        } else {
            out.push(c);
        }
        out
    })
}

/// Returns `text` as the server holds it: the client's `--batch` mode
/// writes a backslash, a tab, a new line and a NUL as `\\`, `\t`, `\n` and
/// `\0`.
fn unescaped(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('t') => out.push('\t'),
            Some('n') => out.push('\n'),
            Some('0') => out.push('\0'),
            Some(other) => out.push(other),
            None => out.push('\\'),
        }
    }
    out
}

/// Returns a warning for each account that the server of `spec` keeps
/// locked because it defines objects, as [`kept_warning`] writes it. It
/// asks the server as the admin, whose password derives from `secret`,
/// with an option file of its own, as the module describes, and first
/// removes the directories that an earlier `up` left. It returns none when
/// the server's socket is missing, the directory or the file cannot be
/// made, or a query fails or does not finish within [`UP_WAIT`].
pub(crate) fn kept_accounts(spec: &MysqlSpec, secret: &ServiceSecret) -> Vec<String> {
    remove_left_dirs(&spec.run);
    if !spec.socket.exists() {
        return Vec::new();
    }
    // The umask would otherwise widen the directory beyond its owner.
    let Ok(dir) = tempfile::Builder::new()
        .prefix(UP_DIR_PREFIX)
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir_in(&spec.run)
    else {
        return Vec::new();
    };
    let option_file = dir.path().join(OPTION_FILE);
    let written = store::write_file_with(&option_file, 0o600, |file| {
        use std::io::Write as _;
        let text = format!(
            "[client]\nuser={ADMIN}\npassword={}\n",
            secret.password(ADMIN).reveal()
        );
        file.write_all(text.as_bytes())
            .map_err(|source| crate::Error::Unwritable {
                path: option_file.clone(),
                source,
            })
    });
    let warnings = written.ok().map_or_else(Vec::new, |()| {
        let run = Run {
            spec,
            option_file: option_file.clone(),
            deadline: clock::now() + UP_WAIT,
            quiet: true,
        };
        query(&run)
    });
    // The directory and its option file go when `dir` drops; removing the
    // file first keeps the password from outliving a failed removal of the
    // directory.
    let _ = std::fs::remove_file(&option_file);
    drop(dir);
    warnings
}

/// Lists the accounts and the objects with `run`, and returns a warning for
/// each kept account, or none when a call fails.
fn query(run: &Run<'_>) -> Vec<String> {
    let Ok(accounts) = run.call(ACCOUNTS) else {
        return Vec::new();
    };
    let stale = run.spec.stale(&accounts);
    if stale.is_empty() {
        return Vec::new();
    }
    let Ok(objects) = run.call(OBJECTS) else {
        return Vec::new();
    };
    kept(&stale, &objects).iter().map(kept_warning).collect()
}

/// Removes each directory `up-*` in `run`, which an `up` left when it died
/// during its queries. A link or a file of that name stays.
fn remove_left_dirs(run: &Path) {
    let Ok(entries) = store::read_dir(run) else {
        return;
    };
    for entry in entries.flatten() {
        let is_dir = entry.file_type().is_ok_and(|kind| kind.is_dir());
        if is_dir
            && entry
                .file_name()
                .to_string_lossy()
                .starts_with(UP_DIR_PREFIX)
        {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}
