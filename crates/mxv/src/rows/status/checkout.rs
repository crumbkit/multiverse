//! The state of one checkout, as `mxv status` reports it.

use std::fmt;

use multiverse::{Backend, Checkout, Unread, in_quotes};
use schemars::JsonSchema;
use serde::Serialize;

use crate::rows::bare_or_quoted;

/// One checkout of a workspace, as `mxv status` reports it.
#[derive(Debug, Serialize, JsonSchema)]
pub(crate) struct CheckoutStateRow {
    /// The checkout's folder, which `mxv cd <NAME> <CHECKOUT>` takes.
    pub(super) name: String,
    /// The checkout's directory.
    pub(super) path: String,
    /// The branch that the checkout has checked out, or null for a
    /// detached `HEAD` or a checkout that git cannot read.
    pub(super) branch: Option<String>,
    /// The commit that the checkout's `HEAD` names, or null.
    pub(super) commit: Option<String>,
    /// How many entries of the checkout are uncommitted changes or
    /// untracked paths, as `git status --porcelain` counts them, or null
    /// when git cannot read the checkout.
    pub(super) changes: Option<usize>,
    /// Why git cannot read the checkout, such as a directory that is
    /// gone, or null.
    pub(super) problem: Option<String>,
    /// Each submodule whose changes `changes` leaves out, because mxv does not
    /// read them. The field is absent when there is none, and when `changes` is
    /// null.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) uncounted_submodules: Vec<UncountedSubmodule>,
}

/// A submodule whose changes `mxv status` does not count.
#[derive(Debug, Serialize, JsonSchema)]
pub(crate) struct UncountedSubmodule {
    /// The submodule's path in the checkout.
    pub(super) path: String,
    /// Why mxv does not read its changes.
    pub(super) reason: String,
}

impl UncountedSubmodule {
    /// Returns the submodule that `unread` is, or `None` when it is none.
    fn of(unread: &Unread) -> Option<Self> {
        Some(Self {
            path: unread.submodule_path()?.clone(),
            reason: unread.uncounted()?,
        })
    }
}

impl CheckoutStateRow {
    /// Returns the state of `checkout` that `backend` reads.
    pub(crate) fn read(backend: &impl Backend, checkout: &Checkout) -> Self {
        let mut row = Self {
            name: checkout.name.clone(),
            path: checkout.path.display().to_string(),
            branch: None,
            commit: None,
            changes: None,
            problem: None,
            uncounted_submodules: Vec::new(),
        };
        if !checkout.path.is_dir() {
            row.problem = Some("its directory is gone".to_owned());
            return row;
        }
        let head = match backend.head(&checkout.path) {
            Ok(head) => head,
            Err(error) => {
                row.problem = Some(error.to_string());
                return row;
            }
        };
        let own = head.toplevel.as_deref().is_some_and(|toplevel| {
            toplevel.canonicalize().ok() == checkout.path.canonicalize().ok()
        });
        if !own {
            row.problem = Some(match &head.toplevel {
                Some(toplevel) => format!(
                    "it has no .git of its own, so git reads the repository at {}",
                    in_quotes(&toplevel.display())
                ),
                None => "it is not a git checkout".to_owned(),
            });
            return row;
        }
        match backend.changes(&checkout.path) {
            Ok(changes) => {
                row.branch = head.branch;
                row.commit = head.commit;
                row.changes = Some(changes.changed.len());
                let unread = changes.unread.iter();
                row.uncounted_submodules = unread.filter_map(UncountedSubmodule::of).collect();
            }
            Err(error) => row.problem = Some(error.to_string()),
        }
        row
    }
}

impl CheckoutStateRow {
    /// Returns the sentence of the default text, such as `app is on triage,
    /// with 3 uncommitted or untracked entries.` A checkout that git cannot
    /// read keeps its whole sentence, with its path.
    pub(super) fn brief(&self) -> String {
        if self.problem.is_some() {
            return self.to_string();
        }
        let name = bare_or_quoted(&self.name);
        let head = match (&self.branch, &self.commit) {
            (Some(branch), _) => format!("is on {}", bare_or_quoted(branch)),
            (None, Some(commit)) => {
                format!(
                    "has a detached HEAD at {}",
                    commit.get(..12).unwrap_or(commit)
                )
            }
            (None, None) => "has a detached HEAD at no commit".to_owned(),
        };
        let entries = match self.changes.unwrap_or_default() {
            0 => "no uncommitted or untracked entries".to_owned(),
            1 => "1 uncommitted or untracked entry".to_owned(),
            changes => format!("{changes} uncommitted or untracked entries"),
        };
        format!("{name} {head}, with {entries}.{}", self.uncounted())
    }

    /// Returns a sentence for each submodule whose changes the count leaves out,
    /// each with a space before it.
    fn uncounted(&self) -> String {
        let submodules = self.uncounted_submodules.iter();
        let sentences = submodules.map(|submodule| {
            format!(
                " The changes of the submodule {} are not counted, because {}.",
                in_quotes(&submodule.path),
                submodule.reason
            )
        });
        sentences.collect()
    }
}

impl fmt::Display for CheckoutStateRow {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(problem) = &self.problem {
            return write!(
                formatter,
                "The checkout {} at {} cannot be read: {problem}.",
                in_quotes(&self.name),
                in_quotes(&self.path)
            );
        }
        let commit = self
            .commit
            .as_deref()
            .map_or("no commit", |commit| commit.get(..12).unwrap_or(commit));
        let changes = self.changes.unwrap_or_default();
        match &self.branch {
            Some(branch) => write!(
                formatter,
                "The checkout {} at {} is on {branch} at {commit}, with {changes} uncommitted or untracked entries.{}",
                in_quotes(&self.name),
                in_quotes(&self.path),
                self.uncounted(),
                branch = in_quotes(&branch)
            ),
            None => write!(
                formatter,
                "The checkout {} at {} has a detached HEAD at {commit}, with {changes} uncommitted or untracked entries.{}",
                in_quotes(&self.name),
                in_quotes(&self.path),
                self.uncounted()
            ),
        }
    }
}
