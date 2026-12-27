//! The binds of provided variables that a check refused, and what each
//! one names.

use std::path::PathBuf;

use crate::mirror::RepoOrigin;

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
