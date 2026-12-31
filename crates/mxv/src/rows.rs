//! The rows and results that the workspace verbs print. This file holds the
//! row of a workspace in `list`; each other row has a module below.

use std::collections::BTreeMap;

use crumbkit::{Age, Row, Style};
use multiverse::health::{Broken, Problem, Repair};
use multiverse::{Checkout, DiskUsage, IgnoredEntry, Workspace, in_quotes};
use schemars::JsonSchema;
use serde::Serialize;

use crate::calls;
use crate::units::Size;

mod archived;
mod expires;
mod new;
mod placed;
mod process;
mod removal;
mod removal_result;
mod show;
mod status;
#[cfg(test)]
pub(crate) mod tests;
mod text;
mod unit;

pub(crate) use archived::{deleted_branches, left_directory};
pub(crate) use expires::Expires;
pub(crate) use new::NewRow;
use placed::{KindRow, ManifestRow, PlacedRow};
pub(crate) use process::{LogLine, PortRow, ProcessRow};
pub(crate) use removal_result::{LifecycleState, RemovalResult, lost_commits, stashes};
pub(crate) use show::ShowRow;
pub(crate) use status::{CheckoutStateRow, StatusSummary};
pub(crate) use text::bare_or_quoted;
pub(crate) use unit::UnitRow;

/// One workspace, as `list` prints it.
#[derive(Debug, Serialize, JsonSchema)]
pub(crate) struct WorkspaceRow {
    /// The workspace's name, which is also the name of its directory.
    pub(crate) name: String,
    /// The branch of the workspace's first checkout; `checkouts` gives the
    /// branch of each.
    pub(crate) branch: String,
    /// The workspace's directory, which `mxv cd` prints.
    pub(crate) path: String,
    /// The workspace's stable id: 32 lowercase hex digits that mxv mints
    /// when it creates the workspace and never changes. Null for a record
    /// that an mxv before stable ids wrote and no mxv has written since, for
    /// a record that mxv cannot read, and for an archive that holds no id.
    /// Reading a record never mints its id.
    id: Option<String>,
    /// The top-level directory of each repository that the workspace checks
    /// out.
    repositories: Vec<String>,
    /// How the workspace's checkouts are made: `clone` for a clone with a
    /// `.git` of its own, or `worktree` for a git worktree of the
    /// repository, which mxv made before clones. Null in a row whose record
    /// mxv cannot read.
    kind: Option<KindRow>,
    /// Which manifest the workspace's commands read: `workspace` for the
    /// workspace manifest above the checkout, `repository` for the
    /// checkout's own `mxv.toml`, `merged` for the files of a workspace
    /// with several checkouts, or `none` for a bare workspace. Null in a
    /// row whose record mxv cannot read.
    manifest: Option<ManifestRow>,
    /// The path of the manifest that the workspace's commands read, or
    /// null when they read none. For a merged manifest, it is the
    /// workspace manifest when it exists, or else the first checkout's
    /// `mxv.toml`.
    manifest_path: Option<String>,
    /// Every file that the workspace's commands read: the one manifest of
    /// a workspace with one checkout, or the workspace manifest and each
    /// checkout's `mxv.toml` that exist in a workspace with several.
    manifest_paths: Vec<String>,
    /// The workspace's checkouts, one for each repository.
    checkouts: Vec<CheckoutRow>,
    /// What is wrong with the workspace or its archive, or empty when
    /// nothing is: a record that mxv cannot read, such as one that is not
    /// JSON or that a newer mxv wrote, an archive that stopped before it
    /// deleted any checkout, which `mxv repair` abandons, an archive that
    /// stopped before it finished, one that stopped and whose pins are
    /// gone, an older archive beside a newer workspace of the same name,
    /// which only the archive listing shows, a restore that stopped before
    /// it deleted the archive, a restore that stopped before it finished
    /// the workspace, a workspace whose checkout directories are all gone,
    /// a workspace that mxv new did not finish, or a size that mxv cannot
    /// measure. A row of a record that mxv cannot read names the record in
    /// `name`, a workspace record without `.json` and an archive record by
    /// its directory, and leaves the other fields empty.
    problem: String,
    /// The command that repairs the problem, such as
    /// `mxv archive --workspace old-api` or `mxv repair old-api`, what the person
    /// does by hand when no command can, or empty when no repair is known.
    repair: String,
    /// The host port that the workspace holds for each named port of its
    /// manifest, which the first `mxv up` allocates.
    ports: BTreeMap<String, u16>,
    /// The bytes that the workspace's directory takes on disk, with each
    /// file that has several hard links counted once and no symbolic link
    /// followed, or null when `--sizes` was not given.
    size: Option<Size>,
    /// How long ago the workspace was archived, or null in a row of a
    /// workspace that is not archived.
    archived: Option<Age>,
    /// The date from which `mxv clean --expire` deletes the archive, or never
    /// with the reason, or null in a row of a workspace that is not archived
    /// and of an archive that has not finished, and when mxv cannot read the
    /// config file.
    expires: Option<Expires>,
    /// The number of commits of an archived workspace that exist only on
    /// this machine, or null in a row of a workspace that is not archived.
    local_only: Option<u32>,
    /// The number of ignored files and links, such as `.env`, that the
    /// archive keeps in its private tar, or null in a row of a workspace
    /// that is not archived.
    ignored: Option<u32>,
    /// The bytes that the ignored files and links in the archive's private
    /// tar take, or null in a row of a workspace that is not archived.
    ignored_bytes: Option<Size>,
    /// The bytes that the workspace's disposable directories take on disk,
    /// such as `target/` and `node_modules/`, which `mxv clean` deletes, or
    /// null when `--sizes` was not given.
    disposable: Option<Size>,
}

/// One checkout of a workspace.
#[derive(Debug, Serialize, JsonSchema)]
pub(crate) struct CheckoutRow {
    /// The repository's name, which names the checkout's directory.
    name: String,
    /// The version-control system that made the checkout, which is `git`.
    backend: String,
    /// The repository's top-level directory.
    source: String,
    /// The checkout's directory.
    path: String,
    /// The branch that the checkout was created on.
    branch: String,
    /// The remote branch that the branch started from, such as
    /// `refs/remotes/origin/main`.
    base: String,
    /// The commit that the branch started at, or null in a dry run, which
    /// does not fetch.
    commit: Option<String>,
    /// The bare mirror whose objects a clone borrows, or null for a
    /// worktree.
    mirror: Option<String>,
}

impl Row for WorkspaceRow {
    const COLUMNS: &'static [&'static str] = &[
        "name",
        "branch",
        "path",
        "size",
        "disposable",
        "archived",
        "expires",
        "local_only",
        "ignored",
        "ignored_bytes",
        "ports",
        "problem",
        "repair",
    ];
    // The step after the table names the command that repairs a problem.
    const TEXT_COLUMNS: &'static [&'static str] = &[
        "name",
        "branch",
        "path",
        "size",
        "disposable",
        "archived",
        "expires",
        "local_only",
        "ignored",
        "ignored_bytes",
        "problem",
    ];
    const PROBLEM: Option<crumbkit::Problem<Self>> = Some(crumbkit::Problem::field("problem"));
    const LONG_COLUMNS: &'static [&'static str] =
        &["id", "kind", "manifest", "manifest_path", "repositories"];
    // A person copies the name and the repair into the next command.
    const UNCUT_COLUMNS: &'static [&'static str] = &["name", "repair"];

    fn cell_style(&self, column: &str) -> Option<Style> {
        match column {
            "name" => Some(Style::Emphasis),
            "branch" if self.branch == self.name => Some(Style::Dim),
            _ => None,
        }
    }
}

/// Returns the stable id of `workspace` as text, or `None` when its record
/// holds none.
fn stable_id(workspace: &Workspace) -> Option<String> {
    workspace.id.as_ref().map(|id| id.as_str().to_owned())
}

/// Returns the text of the problem of `broken`.
fn problem_text(broken: &Broken) -> String {
    text_of_problem(&broken.problem, &broken.name)
}

/// Returns the text of `problem` in the record of `name`.
pub(crate) fn text_of_problem(problem: &Problem, name: &str) -> String {
    match problem {
        Problem::Unreadable { reason } => reason.clone(),
        Problem::ArchiveUnfinished => "the archive stopped before it finished".to_owned(),
        Problem::ArchiveNotStarted => format!(
            "the archive stopped before it deleted any checkout; {} carries it on instead",
            calls::ticked(&calls::archive(name))
        ),
        Problem::ArchiveWorkspaceRemoved => {
            "the archive stopped before it finished, and its workspace was removed".to_owned()
        }
        Problem::ArchivePinsGone => {
            "the archive stopped before it finished, and its pins are gone".to_owned()
        }
        Problem::ArchiveBesideNewerWorkspace => {
            format!("an older archive beside a newer workspace {name}")
        }
        Problem::RenameUnfinished => {
            "mxv stopped while it moved the archive to its dated name".to_owned()
        }
        Problem::RestoreUnfinished => {
            "the restore stopped before it deleted the archive".to_owned()
        }
        Problem::RestoreStopped => {
            "the restore stopped before it finished, and left what it made".to_owned()
        }
        Problem::CheckoutsGone => "every checkout directory is gone".to_owned(),
        Problem::CreateUnfinished => "mxv new did not finish it".to_owned(),
    }
}

/// Returns the command of `repair`, or what the person does by hand.
pub(crate) fn repair_text(repair: &Repair) -> String {
    match repair {
        Repair::Archive(name) => calls::line(&calls::archive(name.as_str())),
        Repair::Remove(name) => calls::line(&calls::remove(name.as_str())),
        Repair::Repair(name) => calls::line(&calls::repair(name.as_str())),
        Repair::MoveAside(path) => format!(
            "move {} aside by hand; mxv never deletes a record it cannot read",
            in_quotes(&path.display())
        ),
    }
}

impl From<&Checkout> for CheckoutRow {
    fn from(checkout: &Checkout) -> Self {
        Self {
            name: checkout.name.clone(),
            backend: "git".to_owned(),
            source: checkout.source.display().to_string(),
            path: checkout.path.display().to_string(),
            branch: checkout.branch.clone(),
            base: checkout.base.clone(),
            commit: checkout.commit.clone(),
            mirror: checkout.mirror().map(|mirror| mirror.display().to_string()),
        }
    }
}

impl From<&Workspace> for WorkspaceRow {
    fn from(workspace: &Workspace) -> Self {
        let inputs = workspace.manifest_inputs();
        Self {
            name: workspace.name.to_string(),
            branch: workspace.checkouts.first().map_or_else(
                || workspace.name.to_string(),
                |checkout| checkout.branch.clone(),
            ),
            path: workspace.path.display().to_string(),
            id: stable_id(workspace),
            repositories: workspace
                .checkouts
                .iter()
                .map(|checkout| checkout.source.display().to_string())
                .collect(),
            kind: Some(workspace.kind.into()),
            manifest: Some(inputs.source().into()),
            manifest_path: inputs.chosen().map(|path| path.display().to_string()),
            manifest_paths: inputs
                .files()
                .iter()
                .map(|path| path.display().to_string())
                .collect(),
            checkouts: workspace.checkouts.iter().map(CheckoutRow::from).collect(),
            problem: String::new(),
            repair: String::new(),
            ports: workspace.ports.clone(),
            size: None,
            archived: None,
            expires: None,
            local_only: None,
            ignored: None,
            ignored_bytes: None,
            disposable: None,
        }
    }
}

impl WorkspaceRow {
    /// Returns the row of `broken` alone, such as a record that mxv cannot
    /// read, with every field but the name, the problem and the repair
    /// empty.
    pub(crate) fn broken(broken: &Broken) -> Self {
        Self {
            name: broken.name.clone(),
            branch: String::new(),
            path: String::new(),
            id: None,
            repositories: Vec::new(),
            kind: None,
            manifest: None,
            manifest_path: None,
            manifest_paths: Vec::new(),
            checkouts: Vec::new(),
            problem: String::new(),
            repair: String::new(),
            ports: BTreeMap::new(),
            size: None,
            archived: None,
            expires: None,
            local_only: None,
            ignored: None,
            ignored_bytes: None,
            disposable: None,
        }
        .with_broken(broken)
    }

    /// Returns the row with the problem and the repair of `broken`.
    pub(crate) fn with_broken(mut self, broken: &Broken) -> Self {
        self.problem = problem_text(broken);
        self.repair = broken.repair.as_ref().map(repair_text).unwrap_or_default();
        self
    }

    /// Returns the row with the sizes of `usage`.
    pub(crate) const fn with_usage(mut self, usage: &DiskUsage) -> Self {
        self.size = Some(Size(usage.bytes));
        self.disposable = Some(Size(usage.disposable_bytes));
        self
    }

    /// Returns the row of an archived workspace, archived `age` ago, with
    /// `local_only` commits that exist only on this machine and the
    /// `ignored` files and links in the archive's private tar.
    pub(crate) fn archived(
        mut self,
        age: Age,
        local_only: usize,
        ignored: &[IgnoredEntry],
    ) -> Self {
        self.archived = Some(age);
        self.local_only = Some(u32::try_from(local_only).unwrap_or(u32::MAX));
        self.ignored = Some(u32::try_from(ignored.len()).unwrap_or(u32::MAX));
        self.ignored_bytes = Some(Size(ignored.iter().map(|entry| entry.size).sum()));
        self
    }

    /// Returns the row of an archive that expires as `expires` says.
    pub(crate) fn expiring(mut self, expires: Expires) -> Self {
        self.expires = Some(expires);
        self
    }

    /// Returns whether the row has a problem.
    pub(crate) const fn has_problem(&self) -> bool {
        !self.problem.is_empty()
    }

    /// Returns the row with `problem`, such as a measurement that failed.
    pub(crate) fn with_problem(mut self, problem: String) -> Self {
        self.problem = problem;
        self
    }
}

/// Returns `texts` joined with `; `, or `None` when there are none, so an
/// empty list prints as an empty cell.
pub(crate) fn joined(texts: &[String]) -> Option<String> {
    (!texts.is_empty()).then(|| texts.join("; "))
}
