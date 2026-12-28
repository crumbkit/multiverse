//! Reads the value of one setting of the config file, or says why it is
//! refused.

use std::net::SocketAddr;
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};

use multiverse::{BadGlob, PathGlob, in_quotes};
use toml::Spanned;
use toml::de::DeValue;

use super::{ArchiveIdle, Retain};
use crate::failures::MxvFailure;
use crate::units::parse_age;

/// Returns the `archive_idle` that `text` names: an age, such as `"14d"`,
/// or zero, such as `"0"`, which turns the idle archive off.
pub(super) fn parse_archive_idle(text: &str) -> Result<ArchiveIdle, String> {
    if text == "0" {
        return Ok(ArchiveIdle::Off);
    }
    let age = parse_age(text)?;
    Ok(if age.is_zero() {
        ArchiveIdle::Off
    } else {
        ArchiveIdle::After(age)
    })
}

/// Returns the `retain` that `text` names: an age, such as `"30d"`, or zero,
/// such as `"0"`, which turns the expiry of archives off.
pub(super) fn parse_retain(text: &str) -> Result<Retain, String> {
    Ok(match parse_archive_idle(text)? {
        ArchiveIdle::Off => Retain::Off,
        ArchiveIdle::After(age) => Retain::After(age),
    })
}

/// The lowest port that `ports_range` may hold. Ports below it are
/// privileged on Unix.
pub(super) const LOWEST_PORT: u16 = 1024;

/// The highest port that `ports_range` may hold. Ports above it fall in the
/// ephemeral range of Linux, which starts at 32768, or of macOS, which
/// starts at 49152, where outgoing connections take their ports.
pub(super) const HIGHEST_PORT: u16 = 32767;

/// Returns the globs of the array `value` of the key `key`, each read with
/// `parse`, or the failure that `bad` builds at the line of the value or
/// of the glob at fault.
pub(super) fn globs(
    key: &str,
    value: &Spanned<DeValue<'_>>,
    parse: fn(&str) -> Result<PathGlob, BadGlob>,
    bad: &impl Fn(Option<usize>, String) -> MxvFailure,
) -> Result<Vec<PathGlob>, MxvFailure> {
    let shape = || {
        bad(
            Some(value.span().start),
            format!("`{key}` must be an array of globs, such as [\"web/test-results/\"]"),
        )
    };
    let items = value.get_ref().as_array().ok_or_else(shape)?;
    items
        .iter()
        .map(|item| {
            let text = item.get_ref().as_str().ok_or_else(shape)?;
            parse(text).map_err(|reason| {
                bad(
                    Some(item.span().start),
                    format!(
                        "the `{key}` glob {text} is refused: {reason}",
                        text = in_quotes(&text)
                    ),
                )
            })
        })
        .collect()
}

/// Returns the value of the key `key`, a string that `parse` reads, or the
/// reason it is not one.
pub(super) fn unit<T>(
    key: &str,
    value: &DeValue<'_>,
    parse: fn(&str) -> Result<T, String>,
) -> Result<T, String> {
    let text = value
        .as_str()
        .ok_or_else(|| format!("`{key}` must be a string, such as \"7d\" or \"50GiB\""))?;
    parse(text).map_err(|reason| format!("`{key}` is refused: {reason}"))
}

/// Returns the loopback socket address that `value` holds for the key
/// `key`, or the reason it is not one.
pub(super) fn loopback(key: &str, value: &DeValue<'_>) -> Result<SocketAddr, String> {
    let text = value
        .as_str()
        .ok_or_else(|| format!("`{key}` must be a string, such as \"127.0.0.1:80\""))?;
    let address: SocketAddr = text.parse().map_err(|_| {
        format!(
            "`{key}` is {text}, and it must be an address with a port, such as \"127.0.0.1:80\"",
            text = in_quotes(&text)
        )
    })?;
    if !address.ip().is_loopback() {
        return Err(format!(
            "`{key}` is {text}, and it must be a loopback address, because the proxy serves only this machine",
            text = in_quotes(&text)
        ));
    }
    Ok(address)
}

/// Returns the `caddy` path that `value` names, with `~` meaning `home`, or
/// the reason it is not an absolute path.
pub(super) fn caddy(value: &DeValue<'_>, home: &Path) -> Result<PathBuf, String> {
    let text = value
        .as_str()
        .ok_or_else(|| "`caddy` must be a string that holds an absolute path".to_owned())?;
    let expanded = expand(text, home).ok_or_else(|| {
        format!(
            "`caddy` is {text}, and only `~` or `~/` may start a path",
            text = in_quotes(&text)
        )
    })?;
    if !expanded.is_absolute() {
        return Err(format!(
            "`caddy` is the relative path {text}, and it must be an absolute path",
            text = in_quotes(&text)
        ));
    }
    Ok(expanded)
}

/// Returns the root that `value` names, with `~` meaning `home`, or the
/// reason it is not an absolute path.
pub(super) fn root(value: &DeValue<'_>, home: &Path) -> Result<PathBuf, String> {
    let Some(written) = value.as_str() else {
        return Err("`root` must be a string that holds an absolute path".to_owned());
    };
    if written.contains('\0') {
        return Err("`root` holds a NUL character, which no path can hold".to_owned());
    }
    let expanded = expand(written, home).ok_or_else(|| {
        format!(
            "`root` is {written}, and only `~` or `~/` may start a path",
            written = in_quotes(&written)
        )
    })?;
    if !expanded.is_absolute() {
        return Err(format!(
            "`root` is the relative path {written}, and it must be an absolute path",
            written = in_quotes(&written)
        ));
    }
    Ok(expanded)
}

/// Returns the range that `value` holds, or the reason it is not two
/// ports in order from [`LOWEST_PORT`] to [`HIGHEST_PORT`].
pub(super) fn ports_range(value: &DeValue<'_>) -> Result<RangeInclusive<u16>, String> {
    let shape = || {
        format!(
            "`ports_range` must be an array of two ports, the first and the last, such as [20000, 29999], from {LOWEST_PORT} to {HIGHEST_PORT}"
        )
    };
    let ports: Vec<u16> = value
        .as_array()
        .ok_or_else(shape)?
        .iter()
        .map(|item| {
            item.get_ref()
                .as_integer()
                .and_then(|integer| u16::from_str_radix(integer.as_str(), integer.radix()).ok())
                .ok_or_else(shape)
        })
        .collect::<Result<_, _>>()?;
    let [first, last] = ports.as_slice() else {
        return Err(shape());
    };
    if first > last {
        return Err(format!(
            "`ports_range` starts at {first}, after its last port {last}"
        ));
    }
    if *first < LOWEST_PORT || *last > HIGHEST_PORT {
        return Err(format!(
            "`ports_range` is {first} to {last}, and it must lie from {LOWEST_PORT} to {HIGHEST_PORT}, below the ephemeral ports that outgoing connections take"
        ));
    }
    Ok(*first..=*last)
}

/// Returns `written` with a leading `~` or `~/` replaced by `home`, or
/// `None` for `~user`, which mxv does not look up.
fn expand(written: &str, home: &Path) -> Option<PathBuf> {
    if written == "~" {
        return Some(home.to_path_buf());
    }
    if let Some(rest) = written.strip_prefix("~/") {
        return Some(home.join(rest));
    }
    if written.starts_with('~') {
        return None;
    }
    Some(PathBuf::from(written))
}

/// Returns the line number, counted from 1, of the byte `offset` of
/// `text`.
pub(super) fn line(text: &str, offset: usize) -> usize {
    text.get(..offset)
        .map_or(1, |before| before.matches('\n').count() + 1)
}
