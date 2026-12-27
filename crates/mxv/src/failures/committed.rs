//! The refusals of `mxv new --from` that are about the table of the
//! repository's committed `mxv.toml`, each with a stable code and a next step
//! (KIT-3). A table that mxv cannot read fails as any manifest does.

use std::fmt;

use crumbkit::{Code, Failure, Field, Recovery};
use multiverse::{CommittedFile, in_quotes};

use super::MxvFailure;
use super::start::GivenNew;
use super::steps::retry_after;

#[cfg(test)]
pub(crate) mod tests;

/// The code of a `--from` repository whose committed `mxv.toml` lists no
/// repository.
pub const NEW_NO_WORKSPACE_TABLE: Code = Code::from_spelling("mxv::new::no_workspace_table");

/// A `--from` repository whose committed `mxv.toml` lists no repository.
#[derive(Debug)]
pub(crate) struct NoTable {
    /// The origin, which holds no password.
    pub(crate) origin: String,
    /// The full id of the commit that mxv read.
    pub(crate) commit: String,
    /// Whether the table is there and lists nothing.
    pub(crate) empty: bool,
    /// The same workspace with a `--repo` of the repository alone.
    pub(crate) given: GivenNew,
}

impl NoTable {
    /// Returns the refusal of `file`, whose table is there when `empty` is
    /// true.
    pub(crate) fn new(file: CommittedFile, empty: bool, given: GivenNew) -> Self {
        Self {
            origin: file.origin,
            commit: file.commit,
            empty,
            given,
        }
    }
}

impl fmt::Display for NoTable {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let lacks = if self.empty {
            "lists no repository in the `[workspace]` table of"
        } else {
            "has no `[workspace]` table in"
        };
        write!(
            formatter,
            "{} {lacks} its mxv.toml at {}, so `--from` has no repositories to add",
            in_quotes(&self.origin),
            self.commit
        )
    }
}

impl std::error::Error for NoTable {}

impl Failure for NoTable {
    fn code(&self) -> Code<'_> {
        NEW_NO_WORKSPACE_TABLE
    }

    fn recovery(&self) -> Recovery {
        Recovery::Run(self.given.again())
    }

    fn alternatives(&self) -> Vec<Recovery> {
        vec![retry_after(format!(
            "push the table to the default branch of {}",
            in_quotes(&self.origin)
        ))]
    }

    fn fields(&self) -> Vec<Field<'_>> {
        vec![
            Field::new("origin", &self.origin),
            Field::new("commit", &self.commit),
        ]
    }
}

/// A repository of a `mxv new --from` that cannot take the folder of its
/// name. The table names no folder and `--from` takes no `--as`, so the next
/// step names each repository with `--repo`.
#[derive(Debug)]
pub(crate) struct ListedFolder {
    /// The refusal that `mxv new` gives for the same `--repo`.
    pub(crate) refused: MxvFailure,
    /// The place of the repository, counted from 0, where the `--from`
    /// repository is the first.
    pub(crate) index: usize,
    /// The same workspace with a `--repo` for each repository.
    pub(crate) given: GivenNew,
}

impl fmt::Display for ListedFolder {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.refused.fmt(formatter)
    }
}

impl std::error::Error for ListedFolder {}

impl Failure for ListedFolder {
    fn code(&self) -> Code<'_> {
        self.refused.code()
    }

    fn recovery(&self) -> Recovery {
        Recovery::Run(self.given.in_another_folder(self.index))
    }

    fn fields(&self) -> Vec<Field<'_>> {
        self.refused.fields()
    }
}
