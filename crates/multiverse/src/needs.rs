//! The `[needs.*]` and `[provides.*]` tables of `mxv.toml`, which say what
//! an app needs from other repositories and what it provides to them, and
//! the dependency plan of one start with the checks that it must pass.
//!
//! This module holds the schema and the one parser of both tables. A need
//! names only its provider: the repository that provides it, as an origin
//! such as `github.com/acme/dispatcher`, or a contract, and `from`, the
//! port, route, unit or socket provide of that provider that it uses.
//!
//! ```toml
//! [needs.dispatcher-http]
//! repo = "github.com/acme/dispatcher"
//! from = "http"
//!
//! [provides.deadband-socket]
//! kind = "socket"
//! unit = "daemon"
//! path = "run/deadband.sock"
//! ```
//!
//! The variable that receives the need, and whether the process can start
//! without it, belong to the entry of the process's `starmap.toml` whose
//! bind names the need, so a need takes neither `as` nor `optional`. A
//! table with either is refused with [`RefusalCode::Moved`]. The old
//! spellings `[wants]` and `[offers]` are refused with
//! [`RefusalCode::Renamed`]. A need with neither `repo` nor `contract`,
//! such as `[needs.db] kind = "postgres"`, describes a shared service, and
//! is refused with [`RefusalCode::ServiceKeys`], because a process lists
//! a shared service that it uses in its own `needs` key.
//!
//! [`parse`] reads the text that the manifest passes it. It starts no
//! process and reads no file. A refused table leaves the other tables of
//! the file, and the manifest reports each refusal as a warning.
//!
//! [`need_variables`] reads the provided variables of a manifest's
//! starmap files whose bind names a need.
//!
//! [`Plan`] is the dependency plan of one start, and [`check`] runs its
//! checks.

use std::path::PathBuf;

use crate::mirror::RepoOrigin;

mod binds;
mod check;
pub mod follow;
mod format;
mod names;
mod plan;
mod read;
#[cfg(test)]
mod tests;

pub(crate) use binds::need_variables_read;
pub use binds::{NeedVariable, need_variables};
pub use check::{Check, CheckFailure, CheckFailures, check};
pub(crate) use format::{NeedTable, ProvideTable};
pub use plan::{Known, Met, Plan, ProvidedVariable, SecretKind, SecretVariable, UnitPlan};
pub use read::parse;

/// Why a table of `[needs.*]`, `[provides.*]`, `[wants]` or `[offers]` was
/// refused. Each has a stable code, which [`RefusalCode::as_str`] spells.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum RefusalCode {
    /// A need holds `as` or `optional`, which moved to the starmap entry
    /// whose bind names the need: `mxv::needs::moved`.
    Moved,
    /// The file declares `[wants]` or `[offers]`, the spellings that
    /// `[needs.<name>]` and `[provides.<name>]` replaced:
    /// `mxv::needs::renamed`.
    Renamed,
    /// A need names no provider, as a table that describes a shared
    /// service does: `mxv::needs::service_keys`.
    ServiceKeys,
    /// A need is not a table, holds an unknown key, names both a
    /// repository and a contract, or holds a key whose value is refused:
    /// `mxv::needs::invalid`.
    Invalid,
    /// A provide is not a socket of a unit that the file declares, at a
    /// path inside the checkout: `mxv::provides::invalid`.
    ProvideInvalid,
}

impl RefusalCode {
    /// Returns the code as mxv spells it, such as `mxv::needs::moved`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Moved => "mxv::needs::moved",
            Self::Renamed => "mxv::needs::renamed",
            Self::ServiceKeys => "mxv::needs::service_keys",
            Self::Invalid => "mxv::needs::invalid",
            Self::ProvideInvalid => "mxv::provides::invalid",
        }
    }
}

/// One table that [`parse`] refused, with the line of its name. The
/// message never quotes a value of the file, and quotes a table's name or
/// a key only when it is a name of 1 to 64 lowercase letters, digits, '-'
/// and '_', because a name or a key can be a secret written by mistake.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Refusal {
    /// Why it was refused.
    pub code: RefusalCode,
    /// The line, counted from 1, of the table's name.
    pub line: Option<usize>,
    /// What is wrong and how to fix it, in a sentence.
    pub message: String,
}

/// Who provides a need.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Provider {
    /// The repository whose origin this is, such as
    /// `github.com/acme/dispatcher`.
    Repo(RepoOrigin),
    /// A contract, which a catalogue resolves to a repository.
    Contract(String),
}

/// One `[needs.<name>]` table.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Need {
    /// The need's name, the table's key.
    pub name: String,
    /// Who provides it.
    pub provider: Provider,
    /// The port, route, unit or socket provide of the provider that it
    /// uses.
    pub from: String,
    /// The line, counted from 1, of the table's name.
    pub line: usize,
}

/// One `[provides.<name>]` table: a socket that a unit of the app serves.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Provide {
    /// The provide's name, the table's key.
    pub name: String,
    /// The process or container of the file that serves the socket.
    pub unit: String,
    /// The socket's path, relative to the top of the checkout.
    pub path: PathBuf,
    /// The line, counted from 1, of the table's name.
    pub line: usize,
}

/// The needs and provides that one file declares.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Declared {
    /// The needs, in name order.
    pub needs: Vec<Need>,
    /// The provides, in name order.
    pub provides: Vec<Provide>,
}

impl Declared {
    /// Reports whether the file declares no need and no provide.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.needs.is_empty() && self.provides.is_empty()
    }
}

/// The file that declares a set of needs and provides, in a workspace.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum Holder {
    /// The workspace manifest, or the one file that a manifest read on
    /// its own holds.
    Workspace,
    /// The `mxv.toml` of the checkout in this folder of the workspace.
    Checkout(String),
}

/// What [`parse`] read from one file: the tables it accepted and those it
/// refused.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Parsed {
    /// The needs and provides that it accepted.
    pub declared: Declared,
    /// The tables that it refused, in the order of their lines.
    pub refusals: Vec<Refusal>,
}

/// The keys of a need.
pub(crate) const NEED_KEYS: &[&str] = &["repo", "contract", "from"];

/// The keys that a need held before the starmap entry took them.
const MOVED_KEYS: &[&str] = &["as", "optional"];

/// The keys of a provide.
pub(crate) const PROVIDE_KEYS: &[&str] = &["kind", "unit", "path"];
