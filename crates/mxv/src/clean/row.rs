//! The rows of `mxv clean` and the words they print for disposable paths.

use crumbkit::{Age, Row};
use multiverse::{DisposablePath, DisposableSource, KeptPath, in_quotes};
use schemars::JsonSchema;
use serde::Serialize;

use crate::units::Size;

/// What `mxv clean` does with one workspace or orphan item.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum CleanState {
    /// The run deleted the workspace's disposable directories.
    Cleaned,
    /// A dry run would delete the workspace's disposable directories.
    WouldClean,
    /// The run archived the workspace.
    Archived,
    /// A dry run would archive the workspace.
    WouldArchive,
    /// The run deleted an orphaned item (`mxv clean orphans`).
    Deleted,
    /// A dry run would delete an orphaned item (`mxv clean orphans`).
    WouldDelete,
    /// The run kept the workspace or orphaned item, for the reason that the
    /// row gives.
    Kept,
}

/// One workspace or orphan item, as `mxv clean` prints it.
#[derive(Debug, Serialize, JsonSchema, Row)]
pub(crate) struct CleanRow {
    /// The workspace's name, or the orphan's path for `mxv clean orphans`.
    // A person copies the name into the next command.
    #[row(column, uncut)]
    pub(crate) name: String,
    /// `cleaned` when it deleted disposable directories, `archived` when it
    /// archived a merged workspace, `deleted` when it deleted an orphan,
    /// `would_clean`, `would_archive` or `would_delete` on a dry run, or
    /// `kept`.
    #[row(column)]
    pub(crate) state: CleanState,
    /// The bytes that the run freed, or would free on a dry run, and 0 for an
    /// item that the run kept.
    #[row(column)]
    pub(crate) freed: Size,
    /// The bytes that the workspace's disposable directories took on disk
    /// before the run (0 for `mxv clean merged` and `mxv clean orphans`).
    #[row(column)]
    pub(super) disposable: Size,
    /// When a file or directory of the workspace's checkouts outside the
    /// disposable directories, or a commit or staged change, last changed,
    /// or null when none exists.
    #[row(column)]
    pub(crate) modified: Option<Age>,
    /// Why the run kept the item, why it archived or deleted it, or null.
    #[row(column)]
    pub(crate) reason: Option<String>,
    /// Warnings from the run (such as invalid manifest globs or failed board
    /// mount updates), or null.
    #[row(column)]
    pub(super) warnings: Option<String>,
    /// Each disposable or orphan path that the run deleted, or would delete.
    #[row(long)]
    pub(super) paths: Vec<String>,
    /// Each path that the disposable set matches and that the run kept,
    /// with the reason, such as a directory that holds a `.git` entry.
    #[row(long)]
    pub(super) skipped: Vec<String>,
    /// The paths of `paths` that only the repository's own `mxv.toml`
    /// declares disposable, which the prompt named.
    #[row(long)]
    pub(super) manifest_paths: Vec<String>,
}

impl CleanRow {
    /// Returns a row for `name` in `state` that freed `freed` bytes, with
    /// optional `reason`.
    pub(super) const fn plain(
        name: String,
        state: CleanState,
        freed: u64,
        reason: Option<String>,
    ) -> Self {
        Self {
            name,
            state,
            freed: Size(freed),
            disposable: Size(0),
            modified: None,
            reason,
            warnings: None,
            paths: Vec::new(),
            skipped: Vec::new(),
            manifest_paths: Vec::new(),
        }
    }
}

/// Returns `found` with its checkout's name in front, such as
/// `app: target/`.
pub(super) fn named(found: &DisposablePath) -> String {
    format!("{}: {}", found.checkout, found.path)
}

/// Returns each path of `paths` that only the repository's own `mxv.toml`
/// makes disposable, with its checkout's name in front.
pub(super) fn from_manifest(paths: &[DisposablePath]) -> Vec<String> {
    paths
        .iter()
        .filter(|found| found.source == DisposableSource::Manifest)
        .map(named)
        .collect()
}

/// Returns `kept` with its checkout's name in front and its reason, such
/// as `app: node_modules/, because it holds the git entry ...`.
pub(super) fn kept_text(kept: &KeptPath) -> String {
    format!(
        "{}: {}, because {}",
        in_quotes(&kept.checkout),
        in_quotes(&kept.path),
        kept.reason
    )
}

/// Returns the reason of a row that kept the paths `kept`, or `None` when
/// it kept none.
pub(super) fn skipped_reason(kept: &[KeptPath]) -> Option<String> {
    (!kept.is_empty()).then(|| {
        let texts: Vec<String> = kept.iter().map(kept_text).collect();
        format!("mxv kept {}", texts.join("; "))
    })
}

/// Returns `count` workspaces as words.
pub(super) fn workspaces_text(count: usize) -> String {
    if count == 1 {
        "1 workspace".to_owned()
    } else {
        format!("{count} workspaces")
    }
}
