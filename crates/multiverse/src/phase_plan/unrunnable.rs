//! Why phase cannot run a manifest: the kinds of problem, and the unit and
//! the sentence that name one.

use std::path::PathBuf;

use super::RefusedBinds;
use crate::needs::CheckFailures;

/// A manifest that phase cannot run, though it parses: what is wrong, in a
/// sentence that names the unit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unrunnable {
    /// What kind of problem it is.
    pub kind: UnrunnableKind,
    /// The process or container, or `None` when the problem is the whole
    /// plan's.
    pub unit: Option<String>,
    /// What is wrong.
    pub message: String,
}

/// A provided variable's bind: the variable, the unit it names and the
/// port it names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProvidedBind {
    /// The variable.
    pub variable: String,
    /// The unit that the bind names.
    pub app: String,
    /// The port that the bind names.
    pub port: String,
}

/// The kind of problem that stops phase from running a manifest.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum UnrunnableKind {
    /// The plan breaks one of phase's rules, such as a process that sets
    /// `PATH`.
    Plan,
    /// A variable of a process's starmap file whose bind is
    /// `multiverse/port` or `multiverse/url` names a unit or a port that
    /// the workspace's manifest does not have, names a unit that listens on
    /// no port, or has a qualifier that the bind does not take. The
    /// failure lists every such bind of every host process that the check
    /// read, each optional one included, but leaves out an optional bind
    /// that names a checkout the workspace does not have, which the plan
    /// leaves unset.
    ProvidedUnknown(Box<RefusedBinds>),
    /// A required variable of a process's starmap file whose bind is
    /// `multiverse/port` or `multiverse/url` names a unit and port of the
    /// workspace's manifest that the workspace holds no host port for yet,
    /// such as before its first `mxv up`.
    ProvidedUnassigned(Box<ProvidedBind>),
    /// A process's starmap file does not parse as a starmap file, cannot
    /// be read, or is a default `<cwd>/starmap.toml` that is a symbolic
    /// link, is not a regular file or reaches outside its checkout.
    StarmapInvalid {
        /// The file, by its path relative to the checkout of its process,
        /// or `None` when it lies outside that checkout. A consumer prints
        /// it only when [`crate::quoted_path`] quotes it.
        file: Option<PathBuf>,
    },
    /// The dependency plan of the start fails one or more of the checks of
    /// [`crate::needs::check`], such as a manifest `env` value for a
    /// variable that the unit's starmap file declares a secret. The failure
    /// lists each check, unit and variable, and quotes no value.
    Check(Box<CheckFailures>),
    /// A server that a native service runs is missing from the PATH that
    /// host processes receive, or older than the oldest version mxv drives.
    HostBinary {
        /// Why: `mxv::service::binary_missing` or `binary_too_old`.
        code: crate::host_binary::BinaryRefusalCode,
        /// The program, such as `postgres` or `initdb`.
        program: &'static str,
    },
    /// The workspace's PostgreSQL cluster was made by another major version
    /// than the `postgres` on PATH, which cannot open it.
    ClusterVersion,
    /// The workspace's PostgreSQL cluster has a `PG_VERSION` that cannot
    /// be read, or its directory holds files and no `PG_VERSION`, so mxv
    /// cannot tell which major version made it.
    ClusterUnreadable,
    /// The `postgres` on PATH lacks an extension that a postgres service
    /// names.
    ExtensionMissing,
    /// The MySQL server's socket would have a path longer than macOS allows.
    MysqlSocketPath,
    /// The MySQL data directory cannot be listed.
    MysqlDataUnreadable,
    /// A task lists a variable that gives no secret with a reference.
    TaskSecret {
        /// The variable.
        variable: String,
        /// The task's starmap file, relative to its checkout.
        file: Option<PathBuf>,
    },
}
