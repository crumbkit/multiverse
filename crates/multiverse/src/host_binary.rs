//! The servers that mxv runs from the host's PATH, and the oldest version
//! of each that mxv drives.
//!
//! mxv pins no version and downloads no binary. [`find`] looks for a
//! server's program in the directories of the PATH that host processes
//! receive, runs it in the checkout's directory to read its version, so a
//! version manager such as mise picks the checkout's version, and compares
//! the version with the server's floor:
//!
//! | Server | Programs | Version command | Oldest |
//! | --- | --- | --- | --- |
//! | [`HostServer::Postgres`] | `postgres`, with `initdb` and `psql` beside it | `postgres --version` | 15 |
//! | [`HostServer::Redis`] | `redis-server` or `valkey-server` | `--version` | 7.2 |
//! | [`HostServer::Mailpit`] | `mailpit` | `mailpit version --no-release-check` | 1.27.6 |
//!
//! From PostgreSQL 15 the `public` schema belongs to the database's owner
//! and PUBLIC cannot create in it. Valkey forked from Redis 7.2, so both
//! accept the same flags from 7.2. Mailpit's `version` command asks GitHub
//! for the latest release unless `--no-release-check`, which 1.27.6 added,
//! turns that off, and 1.27.0 to 1.27.5 fail when the request fails.

use std::fmt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::process::{Ran, run_command_in};

#[cfg(test)]
mod tests;

/// How many seconds a program may take to print its version; tests wait 2.
const VERSION_SECS: u64 = if cfg!(test) { 2 } else { 10 };

/// A server that mxv runs from the host's PATH.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum HostServer {
    /// PostgreSQL: `postgres`, with `initdb` and `psql` in its directory.
    Postgres,
    /// Redis or Valkey: `redis-server` or `valkey-server`.
    Redis,
    /// Mailpit, the SMTP inbox: `mailpit`.
    Mailpit,
}

/// A program that serves a [`HostServer`], and how mxv reads its version.
struct Program {
    /// The program's file name.
    name: &'static str,
    /// The arguments that make it print its version and exit.
    version_args: &'static [&'static str],
    /// Returns the version word of what the program printed.
    version_word: fn(&str) -> Option<&str>,
    /// What a refusal adds when the version command exits with an error.
    on_error: &'static str,
}

/// The facts of one server.
struct Facts {
    /// The server's name, as messages write it.
    title: &'static str,
    /// The programs that serve it, in the order mxv tries them.
    programs: &'static [Program],
    /// The programs that must sit in the directory of the program found.
    companions: &'static [&'static str],
    /// The oldest version mxv drives, as messages write it.
    floor: &'static str,
    /// The numbers of [`Facts::floor`].
    floor_numbers: [u32; 3],
    /// How to install it.
    install: &'static str,
}

/// The word after `(PostgreSQL)`, as in `postgres (PostgreSQL) 18.6`.
fn postgres_word(text: &str) -> Option<&str> {
    let mut words = text.split_whitespace();
    words.find(|word| *word == "(PostgreSQL)")?;
    words.next()
}

/// The program `name` of Redis or Valkey, whose version starts `v=`, as in
/// `Redis server v=7.2.4`, as Redis and each Valkey start the line apart.
const fn redis(name: &'static str) -> Program {
    Program {
        name,
        version_args: &["--version"],
        version_word: |text| {
            text.split_whitespace()
                .find_map(|word| word.strip_prefix("v="))
        },
        on_error: "",
    }
}

/// The word before `compiled`, without its `v`, as in `/usr/bin/mailpit
/// v1.27.6 compiled with go1.24.5`, whose path can hold spaces.
fn mailpit_word(text: &str) -> Option<&str> {
    let (before, _) = text.split_once(" compiled ")?;
    let word = before.split_whitespace().next_back()?;
    Some(word.strip_prefix('v').unwrap_or(word))
}

/// The facts of PostgreSQL.
const POSTGRES: Facts = Facts {
    title: "PostgreSQL",
    programs: &[Program {
        name: "postgres",
        version_args: &["--version"],
        version_word: postgres_word,
        on_error: "",
    }],
    companions: &["initdb", "psql"],
    floor: "15",
    floor_numbers: [15, 0, 0],
    install: "install PostgreSQL 15 or later with `brew install postgresql@18` followed by `brew link --force postgresql@18`, because that formula is keg-only and puts nothing on PATH until it is linked, or with any tool that puts `postgres`, `initdb` and `psql` in one directory of PATH",
};

/// The facts of Redis and Valkey.
const REDIS: Facts = Facts {
    title: "Redis or Valkey",
    programs: &[redis("redis-server"), redis("valkey-server")],
    companions: &[],
    floor: "7.2",
    floor_numbers: [7, 2, 0],
    install: "install Redis or Valkey 7.2 or later with `brew install redis` or `brew install valkey`, or with any tool that puts `redis-server` or `valkey-server` on PATH",
};

/// The facts of Mailpit.
const MAILPIT: Facts = Facts {
    title: "Mailpit",
    programs: &[Program {
        name: "mailpit",
        version_args: &["version", "--no-release-check"],
        version_word: mailpit_word,
        on_error: ", so this Mailpit is older than 1.27.6, which added that flag",
    }],
    companions: &[],
    floor: "1.27.6",
    floor_numbers: [1, 27, 6],
    install: "install Mailpit 1.27.6 or later with `brew install mailpit`, or with any tool that puts `mailpit` on PATH",
};

impl HostServer {
    /// Returns the server's facts.
    const fn facts(self) -> &'static Facts {
        match self {
            Self::Postgres => &POSTGRES,
            Self::Redis => &REDIS,
            Self::Mailpit => &MAILPIT,
        }
    }

    /// Returns the program that mxv tries first, such as `redis-server`.
    #[must_use]
    pub fn program(self) -> &'static str {
        self.facts()
            .programs
            .first()
            .map_or("", |program| program.name)
    }

    /// Returns the oldest version that mxv drives, such as `7.2`.
    #[must_use]
    pub fn floor(self) -> BinaryVersion {
        let (numbers, text) = (self.facts().floor_numbers, self.facts().floor.to_owned());
        BinaryVersion { numbers, text }
    }
}

/// A program's version: up to three numbers, and the word it printed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BinaryVersion {
    /// The major, minor and patch numbers, with 0 for a missing one.
    numbers: [u32; 3],
    /// The version as the program printed it, such as `16beta1`.
    text: String,
}

impl BinaryVersion {
    /// Parses `text`, such as `15.10`, `7.2.4` or `16beta1`, or returns
    /// `None` when it does not start with a number. Each of the first three
    /// parts between dots counts by its leading digits, so `16beta1` is 16
    /// and `7.2.4-rc1` is 7.2.4.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        if !text.starts_with(|letter: char| letter.is_ascii_digit()) {
            return None;
        }
        let mut numbers = [0; 3];
        for (slot, part) in numbers.iter_mut().zip(text.split('.')) {
            let end = part
                .find(|letter: char| !letter.is_ascii_digit())
                .unwrap_or(part.len());
            let (digits, rest) = part.split_at(end);
            let Ok(number) = digits.parse() else { break };
            *slot = number;
            if !rest.is_empty() {
                break;
            }
        }
        Some(Self {
            numbers,
            text: text.to_owned(),
        })
    }

    /// Reports whether this version is `floor` or later.
    #[must_use]
    pub fn at_least(&self, floor: &Self) -> bool {
        self.numbers >= floor.numbers
    }
}

impl fmt::Display for BinaryVersion {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.text)
    }
}

/// A server's program that [`find`] admitted.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct FoundBinary {
    /// The server it serves.
    pub server: HostServer,
    /// The program's file name, such as `valkey-server`.
    pub program: &'static str,
    /// The program's absolute path, in a directory of PATH.
    pub path: PathBuf,
    /// The version it printed.
    pub version: BinaryVersion,
    /// The programs beside it that mxv runs, `initdb` then `psql` for PostgreSQL.
    pub companions: Vec<PathBuf>,
}

/// Why [`find`] refused a server's program, with a stable code.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum BinaryRefusalCode {
    /// No directory of PATH holds the program or one that must sit beside
    /// it, or it cannot be started: `mxv::service::binary_missing`.
    Missing,
    /// The program is older than its floor, or did not print a version
    /// that mxv reads: `mxv::service::binary_too_old`.
    TooOld,
}

impl BinaryRefusalCode {
    /// Returns the code as mxv spells it, such as
    /// `mxv::service::binary_missing`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Missing => "mxv::service::binary_missing",
            Self::TooOld => "mxv::service::binary_too_old",
        }
    }
}

/// A refusal of [`find`], whose message names the program and its install.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct BinaryRefusal {
    /// Why it was refused.
    pub code: BinaryRefusalCode,
    /// The program the refusal is about, such as `postgres` or `initdb`.
    pub program: &'static str,
    /// What is wrong and how to fix it, in a sentence.
    pub message: String,
}

/// Returns the program of `server` that mxv runs, found in `dirs`, the
/// directories of the PATH that host processes receive, after reading its
/// version in `cwd`, the checkout's directory, with mxv's own environment.
///
/// mxv tries each directory in order, and in each directory each program of
/// the server in order, `redis-server` before `valkey-server`. The first
/// executable file wins, as a shell would choose it. A directory that is
/// not absolute is passed over, because a host process resolves it against
/// another directory than mxv does.
///
/// # Errors
///
/// Returns [`BinaryRefusalCode::Missing`] when no directory holds an
/// executable program of the server, a companion such as `initdb` is not
/// beside it, or it cannot be started, and [`BinaryRefusalCode::TooOld`]
/// otherwise, with a message that says why.
pub fn find(
    server: HostServer,
    dirs: &[PathBuf],
    cwd: &Path,
) -> Result<FoundBinary, BinaryRefusal> {
    find_in(server, dirs, None, cwd)
}

/// Returns what [`find`] does, reading the version in `env` when it is set.
pub(crate) fn find_in(
    server: HostServer,
    dirs: &[PathBuf],
    env: Option<&[(String, String)]>,
    cwd: &Path,
) -> Result<FoundBinary, BinaryRefusal> {
    let facts = server.facts();
    let (program, path) = dirs
        .iter()
        .filter(|dir| dir.is_absolute())
        .find_map(|dir| {
            facts
                .programs
                .iter()
                .map(|program| (program, dir.join(program.name)))
                .find(|(_, path)| is_executable(path))
        })
        .ok_or_else(|| missing(facts))?;
    let dir = path.parent().unwrap_or(&path);
    let companions = facts
        .companions
        .iter()
        .map(|name| {
            let companion = dir.join(name);
            let present = is_executable(&companion);
            present.then_some(companion).ok_or_else(|| BinaryRefusal {
                code: BinaryRefusalCode::Missing,
                program: name,
                message: format!(
                    "mxv runs `{name}` from the directory of `{}`, which holds no `{name}`; {}",
                    path.display(),
                    facts.install
                ),
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    let version = version(server, program, &path, env, cwd)?;
    Ok(FoundBinary {
        server,
        program: program.name,
        path,
        version,
        companions,
    })
}

/// Returns the refusal of a server that no directory of PATH holds.
fn missing(facts: &Facts) -> BinaryRefusal {
    let names: Vec<String> = facts
        .programs
        .iter()
        .map(|program| format!("`{}`", program.name))
        .collect();
    BinaryRefusal {
        code: BinaryRefusalCode::Missing,
        program: facts.programs.first().map_or("", |program| program.name),
        message: format!(
            "mxv runs {} from PATH, and no directory of PATH holds it; {}",
            names.join(" or "),
            facts.install
        ),
    }
}

/// Returns the version `path` prints in `cwd` and `env`, if not below the floor.
fn version(
    server: HostServer,
    program: &Program,
    path: &Path,
    env: Option<&[(String, String)]>,
    cwd: &Path,
) -> Result<BinaryVersion, BinaryRefusal> {
    let mut words = vec![path.display().to_string()];
    words.extend(program.version_args.iter().map(|arg| (*arg).to_owned()));
    let (name, args) = (program.name, program.version_args.join(" "));
    let run_as = format!("when run as `{name} {args}`");
    let ran = run_command_in(&words, cwd, env, Duration::from_secs(VERSION_SECS), true);
    let did = match &ran {
        Ran::Exited {
            success: true,
            stdout,
        } => match (program.version_word)(&String::from_utf8_lossy(stdout))
            .and_then(BinaryVersion::parse)
        {
            Some(found) if found.at_least(&server.floor()) => return Ok(found),
            Some(found) => format!("is version {found}"),
            None => format!("printed no version that mxv reads {run_as}"),
        },
        Ran::Exited { .. } => format!("exited with an error {run_as}{}", program.on_error),
        Ran::Unstartable => format!("could not be started {run_as}"),
        Ran::TimedOut => format!("did not print a version within {VERSION_SECS} seconds {run_as}"),
    };
    let facts = server.facts();
    let (title, floor, install) = (facts.title, facts.floor, facts.install);
    let shown = path.display();
    Err(BinaryRefusal {
        code: if matches!(ran, Ran::Unstartable) {
            BinaryRefusalCode::Missing
        } else {
            BinaryRefusalCode::TooOld
        },
        program: name,
        message: format!("`{shown}` {did}, and mxv needs {title} {floor} or later; {install}"),
    })
}

/// Reports whether `path` is a file with any execute bit set, for its owner,
/// its group or others; it does not check that the current user may run it.
pub(crate) fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt as _;
    path.metadata()
        .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
}
