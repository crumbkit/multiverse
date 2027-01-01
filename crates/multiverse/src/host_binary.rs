//! The servers that mxv runs from the host's PATH, and the oldest version
//! of each that mxv drives.
//!
//! mxv downloads no binary, and pins no version other than Floci's.
//! [`find`] looks for a server's program in the directories of the PATH
//! that host processes receive, runs it in the checkout's directory to read
//! its version, so a version manager such as mise picks the checkout's
//! version, and compares the version with the server's floor:
//!
//! | Server | Programs | Version command | Oldest |
//! | --- | --- | --- | --- |
//! | [`HostServer::Postgres`] | `postgres`, with `initdb` and `psql` beside it | `postgres --version` | 15 |
//! | [`HostServer::Redis`] | `redis-server` or `valkey-server` | `--version` | 7.2 |
//! | [`HostServer::Mailpit`] | `mailpit` | `mailpit version --no-release-check` | 1.27.6 |
//! | [`HostServer::Rustack`] | `rustack` | `rustack --version` | 0.12.2 |
//! | [`HostServer::Floci`] | `floci-aws` | none: its file's SHA-256 | 2.7.0 |
//! | [`HostServer::Mysql`] | `mysqld`, with `mysql` beside it | `mysqld --version` | 9.7 |
//!
//! From PostgreSQL 15 the `public` schema belongs to the database's owner
//! and PUBLIC cannot create in it. Valkey forked from Redis 7.2, so both
//! accept the same flags from 7.2. Mailpit's `version` command asks GitHub
//! for the latest release unless `--no-release-check`, which 1.27.6 added,
//! turns that off, and 1.27.0 to 1.27.5 fail when the request fails.
//! Rustack 0.12.2 is the first release whose S3 PutObject checks `If-Match`
//! and `If-None-Match` under the bucket's write lock; 0.12.1 overwrites an
//! object that changed after the client read it. MySQL 9.7 starts the
//! newest long-term support line. MariaDB installs a program named
//! `mysqld` too, and mxv refuses it by the word `MariaDB` in its version.
//! mxv admits Floci by the digests of its 2.7.0 builds, which
//! `host_binary/pinned.rs` lists.

use std::ffi::OsString;
use std::fmt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::printable::in_quotes;
use crate::process::{Ran, run_command_in};

use self::facts::{FLOCI, Facts, MAILPIT, MYSQL, POSTGRES, Program, REDIS, RUSTACK};

mod facts;
mod pinned;
#[cfg(test)]
pub(crate) use self::pinned::digests_of;
#[cfg(test)]
mod tests;

/// How many seconds a program may take to print its version; tests wait 2.
pub(crate) const VERSION_SECS: u64 = if cfg!(test) { 2 } else { 10 };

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
    /// Rustack, the local stand-in for DynamoDB, S3, SQS, KMS, SES and STS: `rustack`.
    Rustack,
    /// Oracle's MySQL: `mysqld`, with `mysql` in its directory.
    Mysql,
    /// Floci 2.7.0, which stands in for DynamoDB, S3, SQS, KMS, SES and STS: `floci-aws`.
    Floci,
}

impl HostServer {
    /// Returns the server's facts.
    const fn facts(self) -> &'static Facts {
        match self {
            Self::Postgres => &POSTGRES,
            Self::Redis => &REDIS,
            Self::Mailpit => &MAILPIT,
            Self::Rustack => &RUSTACK,
            Self::Mysql => &MYSQL,
            Self::Floci => &FLOCI,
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
    /// The program is another server's that has the same name, such as
    /// MariaDB's `mysqld`: `mxv::service::binary_wrong_server`.
    WrongServer,
    /// mxv runs the program only in its sandbox, and this machine offers
    /// none: `mxv::service::sandbox_unavailable`.
    NoSandbox,
}

impl BinaryRefusalCode {
    /// Returns the code as mxv spells it, such as
    /// `mxv::service::binary_missing`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Missing => "mxv::service::binary_missing",
            Self::TooOld => "mxv::service::binary_too_old",
            Self::WrongServer => "mxv::service::binary_wrong_server",
            Self::NoSandbox => "mxv::service::sandbox_unavailable",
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
/// beside it, or it cannot be started, [`BinaryRefusalCode::WrongServer`]
/// when the program is another server's, such as MariaDB's `mysqld`, and
/// [`BinaryRefusalCode::TooOld`] otherwise, with a message that says why.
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
                    "mxv runs `{name}` from the directory of {}, which holds no `{name}`; {}",
                    in_quotes(&path.display()),
                    facts.install
                ),
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    let version = if facts.pins.is_empty() {
        version(server, program, &path, env, cwd)?
    } else {
        pinned::check(&path, facts.pins, facts)?
    };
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
    let facts = server.facts();
    let shown = path.display();
    let did = match &ran {
        Ran::Exited {
            success: true,
            stdout,
        } => {
            let text = String::from_utf8_lossy(stdout);
            if let Some(other) = &facts.lookalike
                && (other.prints)(&text)
            {
                return Err(BinaryRefusal {
                    code: BinaryRefusalCode::WrongServer,
                    program: name,
                    message: format!(
                        "{shown} is {}, and mxv runs only {}, {} or later; {}",
                        other.title,
                        other.wanted,
                        facts.floor,
                        other.install,
                        shown = in_quotes(&shown)
                    ),
                });
            }
            match (program.version_word)(&text).and_then(BinaryVersion::parse) {
                Some(found) if found.at_least(&server.floor()) => return Ok(found),
                Some(found) => format!("is version {found}", found = in_quotes(&found)),
                None => format!("printed no version that mxv reads {run_as}"),
            }
        }
        Ran::Exited { .. } => format!("exited with an error {run_as}{}", program.on_error),
        Ran::Unstartable => format!("could not be started {run_as}"),
        Ran::TimedOut => format!("did not print a version within {VERSION_SECS} seconds {run_as}"),
    };
    let (title, floor, install) = (facts.title, facts.floor, facts.install);
    Err(BinaryRefusal {
        code: if matches!(ran, Ran::Unstartable) {
            BinaryRefusalCode::Missing
        } else {
            BinaryRefusalCode::TooOld
        },
        program: name,
        message: format!(
            "{shown} {did}, and mxv needs {title} {floor} or later; {install}",
            shown = in_quotes(&shown)
        ),
    })
}

/// Returns the first executable file named `program` in an absolute
/// directory of `dirs`, such as the caller's `PATH`, or `None`. A relative
/// directory or an empty element of `PATH` is skipped, because it resolves
/// against the current directory, which can be a repository's, so a
/// repository's own `bin/gh` never runs in place of the person's. The
/// secret sources and the preflight's checks of them both find their
/// program here.
pub(crate) fn find_program(dirs: &[PathBuf], program: &str) -> Option<PathBuf> {
    dirs.iter()
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(program))
        .find(|candidate| is_executable(candidate))
}

/// Returns a `PATH` of the absolute directories of `dirs`, in order, for a
/// program that [`find_program`] found, so that a helper it starts by its
/// bare name, such as an AWS profile's `credential_process`, is not found
/// through a relative directory or an empty element either.
pub(crate) fn absolute_path(dirs: &[PathBuf]) -> OsString {
    std::env::join_paths(dirs.iter().filter(|dir| dir.is_absolute())).unwrap_or_default()
}

/// The directory that `gh` and `aws` run in: the root, which no
/// repository controls, so a helper they start by a relative path finds
/// nothing of a checkout's.
pub(crate) const HOST_PROGRAM_DIR: &str = "/";

/// Reports whether `path` is a file with any execute bit set, for its owner,
/// its group or others; it does not check that the current user may run it.
pub(crate) fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt as _;
    path.metadata()
        .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
}
