//! The person's config file, `$XDG_CONFIG_HOME/mxv/config.toml`, which can
//! name the workspace root, the range of host ports that `mxv up`
//! allocates from, and how mxv treats the disk that build output takes.
//!
//! The file is TOML with these optional keys.
//!
//! - `root` is a string that is an absolute path, or a path that starts
//!   with `~/`, which starts at the home directory.
//! - `ports_range` is an array of two ports, the first and the last, such
//!   as `[20000, 29999]`, from 1024 to 32767 with the first no greater than
//!   the last.
//! - `disposable` is an array of globs relative to a repository's root,
//!   such as `[".venv/"]`, which extend the built-in disposable directories
//!   in every workspace.
//! - `clone_on_new` is an array of globs of the ignored directories that
//!   `mxv new` clones from the repository into the new checkout. It
//!   replaces the default `["node_modules/"]`, so `[]` clones nothing.
//! - `clean_idle` is how long a checkout must go unmodified before
//!   `mxv clean` treats it as idle, such as `"7d"`.
//! - `max_disposable` is the size that `mxv clean --over-limit` keeps the
//!   disposable directories of every workspace under, such as `"50GiB"`.
//! - `archive_idle` is how long a workspace must go unmodified before
//!   `mxv clean --all` archives it, such as `"14d"`, which is the default.
//!   `"0"` turns the idle archive off.
//! - `retain` is the age from which `mxv clean --expire` deletes a finished
//!   archive, such as `"30d"`, which is the default. `"0"` turns expiry off.
//! - `stop_idle` is how long a running workspace must go unused before
//!   `mxv reclaim` may stop it, such as `"2h"`.
//! - `archive_max_file` is the largest file of a checkout's uncommitted
//!   work that `mxv archive` keeps, such as `"1GiB"`. A larger file
//!   refuses the archive. It defaults to `"100MiB"`.
//! - `proxy_http` and `proxy_https` are the loopback addresses, such as
//!   `"127.0.0.1:80"`, where the proxy serves the routes of workspaces. They
//!   default to ports 80 and 443 on `127.0.0.1`.
//! - `caddy` is the absolute path, or a path that starts with `~/`, of the
//!   `caddy` program. Without it mxv uses the first `caddy` on `PATH`.
//!
//! `mxv schemas show mxv/config/v1` prints the file's JSON Schema, which
//! the `format` module holds.
//!
//! mxv parses the file strictly: any other key, a value of another type, a
//! relative path, a glob that is absolute or holds `..`, a `clone_on_new`
//! glob that names `target`, or text that is not TOML fails with
//! `mxv::config::invalid`, which names the file and the line.
//!
//! This module is also mxv's file-system owner (BASE-5): every production
//! read of a file in mxv goes through [`read_to_string`].

use std::io;
use std::net::SocketAddr;
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};
use std::time::Duration;

use multiverse::{PathGlob, in_quotes};
use toml::de::DeTable;

use crate::failures::MxvFailure;
use crate::units::{parse_age, parse_size};

mod format;
#[cfg(test)]
mod tests;
mod values;

pub(crate) use self::format::ConfigFile;
use self::values::{
    caddy, globs, line, loopback, parse_archive_idle, parse_retain, ports_range, root, unit,
};

/// The settings that the config file holds.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Config {
    /// The workspace root that the file names, with a leading `~`
    /// expanded, or `None` when the file names none.
    pub(crate) root: Option<PathBuf>,
    /// The host ports that `mxv up` allocates from, or `None` when the file
    /// sets no range.
    pub(crate) ports_range: Option<RangeInclusive<u16>>,
    /// The person's globs of disposable paths, which extend the built-in
    /// set in every workspace.
    pub(crate) disposable: Vec<PathGlob>,
    /// The globs of the ignored directories that `mxv new` clones, or
    /// `None` when the file names none and the default applies.
    pub(crate) clone_on_new: Option<Vec<PathGlob>>,
    /// How long a checkout must go unmodified before `mxv clean` treats it
    /// as idle, or `None` for the default.
    pub(crate) clean_idle: Option<Duration>,
    /// The bytes that `mxv clean --over-limit` keeps the disposable
    /// directories of every workspace under, or `None` when the file sets
    /// no limit.
    pub(crate) max_disposable: Option<u64>,
    /// How long a workspace must go unmodified before `mxv clean --all`
    /// archives it, or `None` for the default.
    pub(crate) archive_idle: Option<ArchiveIdle>,
    /// The age from which `mxv clean --expire` deletes a finished archive, or
    /// `None` for the default.
    pub(crate) retain: Option<Retain>,
    /// How long a running workspace must go unused before `mxv reclaim`
    /// may stop it, or `None` for the default.
    pub(crate) stop_idle: Option<Duration>,
    /// The largest file of a checkout's uncommitted work that `mxv archive`
    /// keeps, in bytes, or `None` for the default.
    pub(crate) archive_max_file: Option<u64>,
    /// The loopback address where the proxy serves HTTP, or `None` for the
    /// default.
    pub(crate) proxy_http: Option<SocketAddr>,
    /// The loopback address where the proxy serves HTTPS, or `None` for
    /// the default.
    pub(crate) proxy_https: Option<SocketAddr>,
    /// The path of the `caddy` program, or `None` to search `PATH`.
    pub(crate) caddy: Option<PathBuf>,
}

/// Whether `mxv clean --all` archives idle workspaces, as the config file's
/// `archive_idle` says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ArchiveIdle {
    /// The file sets `archive_idle` to zero, such as `"0"`, so no
    /// workspace is archived for being idle.
    Off,
    /// A workspace unmodified for longer than this is archived.
    After(Duration),
}

/// Whether `mxv clean --expire` deletes old archives, as the config file's
/// `retain` says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Retain {
    /// The file sets `retain` to zero, such as `"0"`, so no archive expires.
    Off,
    /// An archive older than this expires.
    After(Duration),
}

/// Reads the config file at `path`, with `~` meaning `home`. A missing
/// file holds no settings.
///
/// # Errors
///
/// Returns [`MxvFailure::ConfigUnreadable`] when the file is there but
/// cannot be read, and the errors of [`parse`].
pub(crate) fn read(path: &Path, home: &Path) -> Result<Config, MxvFailure> {
    match read_to_string(path) {
        Ok(text) => parse(path, &text, home),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Config::default()),
        Err(source) => Err(MxvFailure::ConfigUnreadable {
            path: path.to_path_buf(),
            source,
        }),
    }
}

/// Reads the whole file at `path` as UTF-8 text, with the result and error
/// of [`std::fs::read_to_string`]. This module is mxv's file-system owner
/// (BASE-5), so every production read or open of a file in mxv calls a
/// function here.
///
/// # Errors
///
/// Returns the error of [`std::fs::read_to_string`], such as one of kind
/// [`io::ErrorKind::NotFound`] for a missing file.
#[expect(
    clippy::disallowed_methods,
    reason = "crates/mxv/src/config.rs is the file-system owner, and it reads files (BASE-5)"
)]
pub(crate) fn read_to_string(path: &Path) -> io::Result<String> {
    std::fs::read_to_string(path)
}

/// Parses `text`, the config file at `path`, with `~` meaning `home`.
///
/// # Errors
///
/// Returns [`MxvFailure::BadConfig`] for text that is not TOML, a key that
/// [`SETTINGS`] lacks, a `root` that is not a string, a `root`
/// that is not an absolute path once `~` is expanded, and a `ports_range`
/// that is not two ports in order from 1024 to 32767.
pub(crate) fn parse(path: &Path, text: &str, home: &Path) -> Result<Config, MxvFailure> {
    let bad = |at: Option<usize>, reason: String| MxvFailure::BadConfig {
        path: path.to_path_buf(),
        line: at.map(|offset| line(text, offset)),
        unknown_key: false,
        reason,
    };
    let table = DeTable::parse(text).map_err(|error| {
        bad(
            error.span().map(|span| span.start),
            in_quotes(error.message()),
        )
    })?;
    let unknown = |name: &str, at: usize| MxvFailure::BadConfig {
        path: path.to_path_buf(),
        line: Some(line(text, at)),
        unknown_key: true,
        reason: format!(
            "the key {name} is not a setting; the settings are {}",
            settings().join(", "),
            name = in_quotes(&name)
        ),
    };
    let mut config = Config::default();
    for (key, value) in table.get_ref() {
        let at = Some(key.span().start);
        let name: &str = key.get_ref().as_ref();
        // The list decides what is a setting, so no key has an arm below and
        // is missing from the list, or from the schema that a test holds to
        // it.
        if !SETTINGS.contains(&name) {
            return Err(unknown(name, key.span().start));
        }
        match name {
            "root" => {
                config.root = Some(root(value.get_ref(), home).map_err(|reason| bad(at, reason))?);
            }
            "ports_range" => {
                config.ports_range =
                    Some(ports_range(value.get_ref()).map_err(|reason| bad(at, reason))?);
            }
            "disposable" => {
                config.disposable = globs(name, value, PathGlob::parse, &bad)?;
            }
            "clone_on_new" => {
                config.clone_on_new = Some(globs(name, value, PathGlob::parse_clone, &bad)?);
            }
            "clean_idle" => {
                config.clean_idle =
                    Some(unit(name, value.get_ref(), parse_age).map_err(|reason| bad(at, reason))?);
            }
            "max_disposable" => {
                config.max_disposable = Some(
                    unit(name, value.get_ref(), parse_size).map_err(|reason| bad(at, reason))?,
                );
            }
            "archive_idle" => {
                config.archive_idle = Some(
                    unit(name, value.get_ref(), parse_archive_idle)
                        .map_err(|reason| bad(at, reason))?,
                );
            }
            "retain" => {
                config.retain = Some(
                    unit(name, value.get_ref(), parse_retain).map_err(|reason| bad(at, reason))?,
                );
            }
            "stop_idle" => {
                config.stop_idle =
                    Some(unit(name, value.get_ref(), parse_age).map_err(|reason| bad(at, reason))?);
            }
            "archive_max_file" => {
                config.archive_max_file = Some(
                    unit(name, value.get_ref(), parse_size).map_err(|reason| bad(at, reason))?,
                );
            }
            "proxy_http" | "proxy_https" => {
                let address = loopback(name, value.get_ref()).map_err(|reason| bad(at, reason))?;
                if [config.proxy_http, config.proxy_https].contains(&Some(address)) {
                    return Err(bad(
                        at,
                        format!(
                            "`{name}` is {address}, which `proxy_http` and `proxy_https` cannot share; give each its own address or port"
                        ),
                    ));
                }
                if name == "proxy_http" {
                    config.proxy_http = Some(address);
                } else {
                    config.proxy_https = Some(address);
                }
            }
            "caddy" => {
                config.caddy =
                    Some(caddy(value.get_ref(), home).map_err(|reason| bad(at, reason))?);
            }
            _ => return Err(unknown(name, key.span().start)),
        }
    }
    Ok(config)
}

/// The keys that the config file may set.
const SETTINGS: &[&str] = &[
    "root",
    "ports_range",
    "disposable",
    "clone_on_new",
    "clean_idle",
    "max_disposable",
    "archive_idle",
    "retain",
    "stop_idle",
    "archive_max_file",
    "proxy_http",
    "proxy_https",
    "caddy",
];

/// Returns each key that the config file may set, as a failure names it.
pub(crate) fn settings() -> Vec<String> {
    SETTINGS.iter().map(|name| format!("`{name}`")).collect()
}
