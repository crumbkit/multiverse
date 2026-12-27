//! Why phase cannot build or apply a process's sandbox.

use std::fmt;
use std::path::PathBuf;

use crate::printable::in_quotes;

/// Why phase cannot build a process's sandbox. It names paths, never an
/// environment value.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub(crate) enum SandboxError {
    /// The app runs from a release, which has no sandbox yet.
    Release,
    /// The app is a server that the host program itself plans, which runs
    /// only under the sandbox, and it would run without one for this reason.
    Required(String),
    /// The app's checkout is the workspace's own directory, which holds
    /// the workspace manifest and every other checkout.
    WorkspaceRoot(PathBuf),
    /// An allowed path covers or lies inside a path that the sandbox always
    /// denies.
    Protected {
        /// The allowed path.
        allowed: PathBuf,
        /// The protected path.
        protected: PathBuf,
    },
    /// A writable path covers or lies inside a path that the app may only
    /// read.
    ReadOnly {
        /// The writable path.
        allowed: PathBuf,
        /// The path that the app may only read.
        read_only: PathBuf,
    },
    /// A path resolves somewhere else than when phase built the sandbox,
    /// because a symbolic link changed.
    Moved {
        /// The path as phase built the sandbox.
        path: PathBuf,
        /// Where it resolves now.
        now: PathBuf,
    },
    /// A writable path lies inside a sticky, group-writable or
    /// world-writable directory, such as `/tmp`, where another process
    /// could replace a name in it with a symbolic link.
    SharedDirectory {
        /// The writable path.
        path: PathBuf,
        /// The shared directory.
        dir: PathBuf,
    },
    /// A writable path resolves outside the app's checkout and its own
    /// directories, for example through a symbolic link in the checkout.
    /// Writes of two workspaces cannot be compared yet, so the first stage
    /// allows no write elsewhere.
    OutsideCheckout {
        /// The writable path.
        path: PathBuf,
        /// The app's checkout.
        checkout: PathBuf,
    },
    /// A symbolic link below the checkout leads an entry of `write` to
    /// another place than the entry names.
    Linked {
        /// The entry, as the app's permissions spell it.
        entry: String,
        /// Where the link leads it.
        now: PathBuf,
    },
    /// A path that the sandbox needs cannot be read or created.
    Unusable {
        /// The path.
        path: PathBuf,
        /// Why.
        reason: String,
    },
    /// A path holds a quote, a backslash or a control character, which a
    /// Seatbelt profile cannot hold, or is not UTF-8.
    Unwritable(PathBuf),
    /// The keeper program cannot be named as the launcher.
    Launcher(String),
}

impl fmt::Display for SandboxError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Release => formatter.write_str(
                "the app runs from a release, and phase sandboxes only an app that runs from its checkout",
            ),
            Self::Required(reason) => write!(
                formatter,
                "the app runs only under the sandbox, and it would run without one, because {reason}"
            ),
            Self::WorkspaceRoot(path) => write!(
                formatter,
                "the app runs in {}, the workspace's own directory, which holds the workspace manifest and every checkout, so phase sandboxes only an app that runs in one checkout", in_quotes(&path.display())
            ),
            Self::Protected { allowed, protected } => write!(
                formatter,
                "the sandbox would allow {}, which overlaps {}, a path that the sandbox always denies", in_quotes(&allowed.display()), in_quotes(&protected.display())
            ),
            Self::ReadOnly { allowed, read_only } => write!(
                formatter,
                "the sandbox would let the app write {}, which overlaps {}, a path that the app may only read", in_quotes(&allowed.display()), in_quotes(&read_only.display())
            ),
            Self::Moved { path, now } => write!(
                formatter,
                "the sandbox allows {}, which now resolves to {}",
                in_quotes(&path.display()),
                in_quotes(&now.display())
            ),
            Self::SharedDirectory { path, dir } => write!(
                formatter,
                "the sandbox would let the app write {}, which lies inside {}, a directory that other users or processes may write",
                in_quotes(&path.display()),
                in_quotes(&dir.display())
            ),
            Self::OutsideCheckout { path, checkout } => write!(
                formatter,
                "the sandbox would let the app write {}, which lies outside its checkout {} and its own state and temporary directories",
                in_quotes(&path.display()),
                in_quotes(&checkout.display())
            ),
            Self::Linked { entry, now } => write!(
                formatter,
                "the sandbox cannot let the app write {}, because a symbolic link leads it to {}; remove the link, or name the real path in `write`",
                in_quotes(entry),
                in_quotes(&now.display())
            ),
            Self::Unusable { path, reason } => write!(
                formatter,
                "the sandbox needs {}, which phase cannot use: {reason}",
                in_quotes(&path.display())
            ),
            Self::Unwritable(path) => write!(
                formatter,
                "the path {} holds a character that a sandbox profile cannot hold",
                in_quotes(&path.display())
            ),
            Self::Launcher(reason) => write!(
                formatter,
                "the keeper program cannot launch the sandbox: {reason}"
            ),
        }
    }
}

impl std::error::Error for SandboxError {}
