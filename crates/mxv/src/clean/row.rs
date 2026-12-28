//! The rows of a clean, the words that they say of a path, and the summary
//! of a run that cleans down to a limit.

use std::fmt;

use crumbkit::{Age, Row};
use multiverse::{DisposablePath, DisposableSource, KeptPath, in_quotes};
use schemars::JsonSchema;
use serde::Serialize;

use crate::units::Size;

/// What `mxv clean` does with one workspace.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum CleanState {
    /// The run deleted the workspace's disposable directories.
    Cleaned,
    /// A dry run would delete the workspace's disposable directories.
    WouldClean,
    /// The run finished an archive that an earlier run had stopped
    /// partway, as `mxv archive -w NAME` finishes it.
    Finished,
    /// A dry run would finish an archive that stopped partway.
    WouldFinish,
    /// The run archived the workspace.
    Archived,
    /// A dry run would archive the workspace.
    WouldArchive,
    /// The run deleted the archive for good, because it had expired.
    Deleted,
    /// A dry run would delete the archive for good.
    WouldDelete,
    /// The run keeps the workspace's disposable directories, or an archive
    /// that is older than `retain` or that the caller named, for the reason
    /// that the row gives.
    Kept,
}

/// One workspace, as `mxv clean` prints it.
#[derive(Debug, Serialize, JsonSchema, Row)]
pub(crate) struct CleanRow {
    /// The workspace's name.
    // A person copies the name into the next command.
    #[row(column, uncut)]
    pub(crate) name: String,
    /// `finished` when the run finished an archive that stopped partway,
    /// `cleaned` when it deleted the workspace's disposable directories,
    /// `archived` when it archived the workspace, `deleted` when it deleted an
    /// expired archive for good, `would_finish`, `would_clean`,
    /// `would_archive` or `would_delete` on a dry run, or `kept`.
    #[row(column)]
    pub(crate) state: CleanState,
    /// The bytes that the run freed, measured before and after each
    /// deletion, or the bytes that the disposable directories take on a dry
    /// run, which is 0 for a workspace that the run kept. For an archived
    /// workspace it is the bytes that its directory took, and for a deleted
    /// archive the bytes that its files and its service data took, without its
    /// docker volumes. A file with a hard link outside the deleted directory
    /// frees nothing.
    #[row(column)]
    pub(crate) freed: Size,
    /// The bytes that the workspace's disposable directories took on disk
    /// before the run.
    #[row(column)]
    pub(super) disposable: Size,
    /// When a file or directory of the workspace's checkouts outside the
    /// disposable directories, or a commit or staged change, last changed,
    /// or null when none exists.
    #[row(column)]
    pub(crate) modified: Option<Age>,
    /// Why the run kept the workspace's disposable directories, or some of
    /// them, or why it archived the workspace or deleted or kept the archive,
    /// or null.
    #[row(column)]
    pub(crate) reason: Option<String>,
    /// Why a checkout's disposable set holds fewer globs than its
    /// `mxv.toml` declares, such as an invalid manifest, or null.
    #[row(column)]
    pub(super) warnings: Option<String>,
    /// Each disposable path that the run deleted, or would delete, with its
    /// checkout's name in front, such as `app: target/`.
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
    /// The docker volumes that the run deleted with an expired archive, or
    /// would delete.
    #[row(long)]
    pub(super) volumes: Vec<String>,
    /// The directory of the workspace's service data, such as its local
    /// databases, that the run deleted with an expired archive, or would
    /// delete, or null when it has none.
    #[row(long)]
    pub(super) services: Option<String>,
    /// How many Keychain items the run deleted with an expired archive, which
    /// is 0 on a dry run, because mxv reads no Keychain before it deletes.
    #[row(long)]
    pub(super) secrets: usize,
    /// The ignored files, such as `app/.env`, that the run deleted with an
    /// expired archive, or would delete.
    #[row(long)]
    pub(super) ignored: Vec<String>,
}

impl CleanRow {
    /// Returns the row of the archive `name` in `state`, with `reason`, which
    /// frees nothing.
    pub(super) const fn of_archive(name: String, state: CleanState, reason: String) -> Self {
        Self {
            name,
            state,
            freed: Size(0),
            disposable: Size(0),
            modified: None,
            reason: Some(reason),
            warnings: None,
            paths: Vec::new(),
            skipped: Vec::new(),
            manifest_paths: Vec::new(),
            volumes: Vec::new(),
            services: None,
            secrets: 0,
            ignored: Vec::new(),
        }
    }
}

/// The note that `mxv clean` prints after its rows: the bytes freed and
/// how the total compares with the limit.
pub(super) struct CleanSummary {
    /// The bytes that the run freed, or would free on a dry run.
    pub(super) freed: Size,
    /// The bytes that the disposable directories of the workspaces that the
    /// run considered took before it.
    pub(super) disposable: Size,
    /// The config file's `max_disposable`, which `--over-limit` cleans
    /// down to, or `None` without `--over-limit`.
    pub(super) limit: Option<Size>,
    /// Whether the run is a dry run, which deleted nothing.
    pub(super) planned: bool,
}

/// Prints how many bytes the run freed, and how the total compares with
/// the limit.
impl fmt::Display for CleanSummary {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (frees, deletes) = if self.planned {
            ("would free", "would delete")
        } else {
            ("freed", "deleted")
        };
        write!(
            formatter,
            "mxv {frees} {}. The disposable directories took {} before the run",
            self.freed, self.disposable
        )?;
        match self.limit {
            Some(limit) if self.disposable > limit => {
                write!(formatter, ", over the limit of {limit}.")
            }
            Some(limit) => write!(
                formatter,
                ", within the limit of {limit}, so mxv {deletes} nothing."
            ),
            None => formatter.write_str("."),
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
