//! The failures of the proxy, with their codes. [`super::recovery`] holds
//! the next steps of each one.

use std::fmt;

use crumbkit::{Code, Failure, Field, Recovery};
use multiverse::{Error, ProxyError};

use super::recovery::steps;
use crate::failures::MxvFailure;

/// The code of a proxy that cannot listen, because another process holds
/// the address.
pub const PROXY_PORT_HELD: Code = Code::from_spelling("mxv::proxy::port_held");
/// The code of a proxy that the system does not let the person listen
/// with on the address.
pub const PROXY_PORT_DENIED: Code = Code::from_spelling("mxv::proxy::port_denied");
/// The code of a machine without a working `caddy` program.
pub const PROXY_CADDY_MISSING: Code = Code::from_spelling("mxv::proxy::caddy_missing");
/// The code of a `caddy` program older than mxv drives.
pub const PROXY_CADDY_TOO_OLD: Code = Code::from_spelling("mxv::proxy::caddy_too_old");
/// The code of a Caddy that did not start.
pub const PROXY_START_FAILED: Code = Code::from_spelling("mxv::proxy::start_failed");
/// The code of a Caddy that refused the configuration.
pub const PROXY_LOAD_FAILED: Code = Code::from_spelling("mxv::proxy::load_failed");
/// The code of a state directory whose admin socket path is too long.
pub const PROXY_SOCKET_PATH_TOO_LONG: Code =
    Code::from_spelling("mxv::proxy::socket_path_too_long");
/// The code of `mxv proxy trust` or `mxv proxy install` when no person can
/// answer: without a terminal, with `--no-input` or by a coding agent.
pub const PROXY_TRUST_NEEDS_PERSON: Code = Code::from_spelling("mxv::proxy::trust_needs_person");
/// The code of a `caddy trust` that ended with a failure.
pub const PROXY_TRUST_FAILED: Code = Code::from_spelling("mxv::proxy::trust_failed");
/// The code of `mxv proxy check` when a row is missing or failed.
pub const PROXY_CHECK_FAILED: Code = Code::from_spelling("mxv::proxy::check_failed");
/// The code of `mxv proxy forward` when no person can type the password.
pub const PROXY_FORWARD_NEEDS_PERSON: Code =
    Code::from_spelling("mxv::proxy::forward_needs_person");
/// The code of `mxv proxy forward` on a system other than macOS.
pub const PROXY_FORWARD_UNSUPPORTED: Code = Code::from_spelling("mxv::proxy::forward_unsupported");
/// The code of `mxv proxy forward` when `mxv-forward` is not beside `mxv`.
pub const PROXY_FORWARD_HELPER_MISSING: Code =
    Code::from_spelling("mxv::proxy::forward_helper_missing");
/// The code of `mxv proxy forward` when sudo or `mxv-forward` failed.
pub const PROXY_FORWARD_FAILED: Code = Code::from_spelling("mxv::proxy::forward_failed");

/// Every code that a [`ProxyFailure`] returns.
pub(crate) const CODES: &[Code<'static>] = &[
    PROXY_PORT_HELD,
    PROXY_PORT_DENIED,
    PROXY_CADDY_MISSING,
    PROXY_CADDY_TOO_OLD,
    PROXY_START_FAILED,
    PROXY_LOAD_FAILED,
    PROXY_SOCKET_PATH_TOO_LONG,
    PROXY_TRUST_NEEDS_PERSON,
    PROXY_TRUST_FAILED,
    PROXY_CHECK_FAILED,
    PROXY_FORWARD_NEEDS_PERSON,
    PROXY_FORWARD_UNSUPPORTED,
    PROXY_FORWARD_HELPER_MISSING,
    PROXY_FORWARD_FAILED,
];

/// Why a proxy command could not do what it was asked.
#[derive(Debug)]
pub(crate) enum ProxyFailure {
    /// The library could not start Caddy or load the routes. It holds the
    /// words of the command that the steps run again.
    Library(ProxyError, &'static [&'static str]),
    /// `mxv proxy trust` found no running Caddy, whose authority it trusts.
    NotRunning,
    /// `mxv proxy trust` or `mxv proxy install` ran without a terminal,
    /// with `--no-input` or by a coding agent. It holds the words of the
    /// command that the person runs.
    TrustNeedsPerson(&'static [&'static str]),
    /// `mxv proxy check` found rows that are missing or failed.
    CheckFailed {
        /// The number of rows that are missing or failed.
        failing: usize,
        /// The number of rows.
        total: usize,
    },
    /// `caddy trust` ended with a failure.
    TrustFailed {
        /// How `caddy trust` ended, in a phrase.
        ended: String,
    },
    /// `mxv proxy forward` ran without a terminal, with `--no-input` or by
    /// a coding agent. It holds the words of the command.
    ForwardNeedsPerson(&'static [&'static str]),
    /// `mxv proxy forward` ran on a system other than macOS.
    ForwardUnsupported,
    /// `mxv-forward` is not beside `mxv`. It holds the words of the command.
    ForwardHelperMissing(&'static [&'static str]),
    /// sudo or `mxv-forward` ended with a failure.
    ForwardFailed {
        /// How it ended, in a phrase.
        ended: String,
        /// The words of the command.
        words: &'static [&'static str],
    },
}

/// Turns the error of the library into the failure that prints, or into
/// the failure of the record store when a file failed. The steps end in
/// `mxv proxy start`.
pub(crate) fn fail(error: ProxyError) -> crumbkit::Error {
    fail_in(&["proxy", "start"])(error)
}

/// Returns [`fail`] for the command `words`, in which the steps end.
pub(super) fn fail_in(
    words: &'static [&'static str],
) -> impl Fn(ProxyError) -> crumbkit::Error + Copy {
    move |error| {
        if let ProxyError::Store(inner) = error {
            MxvFailure::from(inner).into()
        } else {
            ProxyFailure::Library(error, words).into()
        }
    }
}

/// Returns the code of `error`, which the warning of a lifecycle verb and
/// the failure of a proxy command both print.
pub(super) fn code_of(error: &ProxyError) -> Code<'static> {
    match error {
        ProxyError::PortHeld { .. } | ProxyError::OwnCaddySilent { .. } => PROXY_PORT_HELD,
        ProxyError::PortDenied { .. } => PROXY_PORT_DENIED,
        ProxyError::CaddyMissing { .. } => PROXY_CADDY_MISSING,
        ProxyError::CaddyTooOld { .. } => PROXY_CADDY_TOO_OLD,
        ProxyError::LoadFailed { .. } => PROXY_LOAD_FAILED,
        ProxyError::SocketPathTooLong { .. } => PROXY_SOCKET_PATH_TOO_LONG,
        ProxyError::StartFailed { .. } | ProxyError::Store(_) => PROXY_START_FAILED,
        _ => PROXY_START_FAILED,
    }
}

impl Failure for ProxyFailure {
    fn code(&self) -> Code<'_> {
        match self {
            Self::Library(error, _) => code_of(error),
            Self::NotRunning => PROXY_START_FAILED,
            Self::TrustNeedsPerson(_) => PROXY_TRUST_NEEDS_PERSON,
            Self::CheckFailed { .. } => PROXY_CHECK_FAILED,
            Self::TrustFailed { .. } => PROXY_TRUST_FAILED,
            Self::ForwardNeedsPerson(_) => PROXY_FORWARD_NEEDS_PERSON,
            Self::ForwardUnsupported => PROXY_FORWARD_UNSUPPORTED,
            Self::ForwardHelperMissing(_) => PROXY_FORWARD_HELPER_MISSING,
            Self::ForwardFailed { .. } => PROXY_FORWARD_FAILED,
        }
    }

    fn recovery(&self) -> Recovery {
        steps(self).recovery
    }

    fn alternatives(&self) -> Vec<Recovery> {
        steps(self).alternatives
    }

    fn fields(&self) -> Vec<Field<'_>> {
        match self {
            Self::Library(ProxyError::PortHeld { address, key, .. }, _)
            | Self::Library(ProxyError::PortDenied { address, key, .. }, _) => vec![
                Field::new("address", address.to_string()),
                Field::new("key", *key),
            ],
            Self::Library(ProxyError::CaddyTooOld { path, found, .. }, _) => vec![
                Field::new("path", path.display().to_string()),
                Field::new("version", found),
            ],
            Self::Library(..)
            | Self::NotRunning
            | Self::TrustNeedsPerson(_)
            | Self::ForwardNeedsPerson(_)
            | Self::ForwardUnsupported
            | Self::ForwardHelperMissing(_) => Vec::new(),
            Self::ForwardFailed { ended, .. } => vec![Field::new("ended", ended)],
            Self::CheckFailed { failing, total } => vec![
                Field::new("failing", failing.to_string()),
                Field::new("total", total.to_string()),
            ],
            Self::TrustFailed { ended } => vec![Field::new("ended", ended)],
        }
    }
}

impl fmt::Display for ProxyFailure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Library(error, _) => write!(formatter, "mxv could not run the proxy: {error}"),
            Self::NotRunning => formatter.write_str(
                "the proxy does not run, so it has no authority to trust",
            ),
            Self::TrustNeedsPerson(_) => formatter.write_str(
                "mxv refuses to trust the certificate authority unless a person runs it at a terminal, because the system asks that person for a password",
            ),
            Self::CheckFailed { failing, total } => {
                write!(formatter, "{failing} of {total} proxy checks failed")
            }
            Self::TrustFailed { ended } => {
                write!(formatter, "caddy trust ended with {ended}, so this machine does not trust the authority")
            }
            Self::ForwardNeedsPerson(_) => formatter.write_str(
                "mxv runs mxv-forward with sudo only when a person runs it at a terminal, because sudo asks that person for a password",
            ),
            Self::ForwardUnsupported => formatter.write_str(
                "the forwarder runs only on macOS, where launchd binds ports 80 and 443 for it",
            ),
            Self::ForwardHelperMissing(_) => formatter.write_str(
                "mxv found no mxv-forward program beside itself, which the forwarder needs",
            ),
            Self::ForwardFailed { ended, .. } => {
                write!(formatter, "sudo and mxv-forward ended with {ended}, so mxv left the proxy as it was")
            }
        }
    }
}

impl std::error::Error for ProxyFailure {}

impl From<Error> for ProxyFailure {
    fn from(error: Error) -> Self {
        Self::Library(ProxyError::Store(error), &["proxy", "start"])
    }
}
