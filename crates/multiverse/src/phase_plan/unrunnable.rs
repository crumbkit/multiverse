//! Why phase cannot run a manifest: the kinds of problem, the refused
//! provided-variable binds, and the unit and sentence that name one.

use std::path::PathBuf;

use crate::mirror::RepoOrigin;
use crate::needs::CheckFailures;

/// A manifest that phase cannot run, though it parses: what is wrong, in a
/// sentence that names the unit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unrunnable {
    /// What kind of problem it is.
    pub kind: UnrunnableKind,
    /// The unit, or `None` when the problem is the whole plan's.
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

/// A bind of a provided variable that names no port of the workspace: the
/// process that reads it, the variable, what the bind names, and what is
/// wrong.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RefusedBind {
    /// The process whose starmap file holds the variable.
    pub unit: String,
    /// The variable.
    pub variable: String,
    /// What the bind names: a unit and its port, a need, a deployed
    /// provider, or nothing that mxv could read.
    pub target: BindTarget,
    /// What is wrong, in a clause.
    pub reason: String,
    /// The sentence that names the starmap file, the process, the
    /// variable, the unit and port or the need, and what is wrong.
    pub message: String,
}

/// What a refused bind names.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum BindTarget {
    /// A unit, by `process` or `app`, and its port.
    Unit {
        /// The unit as `process` or `app` gives it, or empty when the bind
        /// gives neither.
        app: String,
        /// The port that the bind names, or `listen` when it names none.
        port: String,
        /// The checkout folder that the bind names as
        /// `<checkout>/<unit>`, or `None` when it names a unit by its bare
        /// name.
        checkout: Option<String>,
    },
    /// A need, by `need`.
    Need(Box<NeedTarget>),
    /// A provider that a `[deployed.<folder>]` table of the workspace
    /// manifest gives, whose URL starmap refused for a reason of its own.
    Deployed {
        /// The folder of the deployed table.
        folder: String,
    },
    /// Nothing that mxv could read, because starmap refused the bind
    /// before mxv read what it names.
    Unread,
}

/// The need that a refused bind names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NeedTarget {
    /// The need's name.
    pub name: String,
    /// The manifest file that declares the needs of the process, which
    /// should hold the need.
    pub file: PathBuf,
    /// The need's repository when the workspace has no checkout of it, or
    /// `None` otherwise.
    pub missing_repo: Option<MissingRepo>,
    /// The folder of the `[deployed.<folder>]` table that gives the
    /// need's provider, or `None` when no deployed table gives it.
    pub deployed: Option<String>,
}

/// The repository of a need that the workspace has no checkout of.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MissingRepo {
    /// The origin of the repository, such as `github.com/acme/dispatcher`,
    /// which prints as the need gave it and holds no credential.
    pub origin: RepoOrigin,
    /// Whether the workspace manifest declares the need, and not the
    /// checkout's own file, whose needs alone `mxv add --needed` reads.
    pub in_workspace_manifest: bool,
}

/// The binds that a check refused, at least one, in the order of their
/// process and then their variable.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RefusedBinds {
    /// The first bind.
    first: RefusedBind,
    /// The binds after the first.
    rest: Vec<RefusedBind>,
}

impl RefusedBinds {
    /// Returns the binds of `binds`, sorted by process and then variable,
    /// or `None` when `binds` is empty. It is public for the tests of a
    /// program that prints them.
    #[doc(hidden)]
    #[must_use]
    pub fn sorted(mut binds: Vec<RefusedBind>) -> Option<Self> {
        binds.sort_by(|left, right| {
            (&left.unit, &left.variable).cmp(&(&right.unit, &right.variable))
        });
        binds.dedup();
        let mut binds = binds.into_iter();
        let first = binds.next()?;
        Some(Self {
            first,
            rest: binds.collect(),
        })
    }

    /// Returns the first bind.
    #[must_use]
    pub fn first(&self) -> &RefusedBind {
        &self.first
    }

    /// Returns every bind, the first one first.
    pub fn iter(&self) -> impl Iterator<Item = &RefusedBind> {
        std::iter::once(&self.first).chain(&self.rest)
    }

    /// Returns how many binds there are, at least one.
    #[must_use]
    pub fn len(&self) -> usize {
        1 + self.rest.len()
    }

    /// Reports whether there are no binds, which is never so.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        false
    }
}
