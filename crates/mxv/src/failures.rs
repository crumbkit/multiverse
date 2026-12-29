//! The failures of the workspace verbs, each with a stable code and a next
//! step (KIT-3).
//!
//! This file holds the type. Its codes, its document, its message and its
//! source are in the modules below.

use std::path::{Path, PathBuf};

#[cfg(test)]
use crumbkit::Failure;
use multiverse::{BadName, Error, RepoUrlError};

pub(crate) mod add;
mod codes;
pub(crate) mod committed;
mod fields;
mod library_fields;
mod message;
pub(crate) mod origin;
mod recovery;
pub(crate) mod removal;
mod source;
pub(crate) mod start;
pub(crate) mod steps;
#[cfg(test)]
mod tests;
mod texts;
pub(crate) mod unfinished;

pub(crate) use codes::CODES;
pub use codes::{
    BRANCH_EXISTS, BRANCH_INVALID, BRANCH_IS_DEFAULT, BRANCH_NOT_FOUND, BRANCH_SHARED_NAME,
    CHECKOUT_INCOMPLETE, CHECKOUT_INVALID_NAME, CHECKOUT_LOCKED, CHECKOUT_NAME_TAKEN,
    CHECKOUT_NOT_FOUND, CHECKOUT_RESUME_BLOCKED, CHECKOUT_STASHES, CHECKOUT_UNOWNED,
    CHECKOUT_UNPUSHED_COMMITS, CHECKOUT_UNREACHABLE_COMMITS, CONFIG_INVALID, CONFIG_NO_LIMIT,
    CONFIG_UNREADABLE, DIRECTORY_TAKEN, DOCKER_ADDRESS_POOLS_EXHAUSTED, DOCKER_COMPOSE_MISSING,
    DOCKER_FAILED, DOCKER_FOREIGN_OBJECT, DOCKER_NOT_FOUND, DOCKER_UNAVAILABLE,
    ENVIRONMENT_NO_DIRECTORY, ENVIRONMENT_RELATIVE_ROOT, FILE_UNWRITABLE, GIT_FAILED,
    GIT_NOT_FOUND, GIT_TIMED_OUT, GRANTS_BUSY, KEYCHAIN_REFUSED, MANIFEST_NEEDED,
    MANIFEST_UNTRUSTED, MIRROR_FETCH_FAILED, MIRROR_LOCKED, ORIGIN_NO_DEFAULT_BRANCH,
    ORIGIN_REFUSED, PATH_INACCESSIBLE, PHASE_FAILED, PORT_EXHAUSTED, PROCESS_TABLE_UNREADABLE,
    PROCESS_UNSTARTABLE, PROCESS_UNSUPPORTED_OS, PULL_REQUEST_NO_BRANCH, PULL_REQUEST_NOT_FOUND,
    PULL_REQUEST_SEVERAL_BRANCHES, RECORD_CORRUPT, RECORD_MISMATCHED, RECORD_NEWER,
    RECORD_UNREADABLE, REMOVE_IN_USE, REPAIR_CHANGED, REPAIR_NAMES_TAKEN, REPOSITORY_EMPTY_ORIGIN,
    REPOSITORY_NO_DEFAULT_BRANCH, REPOSITORY_NO_ORIGIN, REPOSITORY_NOT_FOUND,
    REPOSITORY_ORIGIN_REFUSED, RESTORE_CHANGED, RESTORE_STOPPED_HOLDS_OTHER_FILES,
    SSH_AUTHENTICATION_FAILED, SSH_HOST_KEY_CHANGED, SSH_HOST_KEY_UNVERIFIED, TEMPLATE_AMBIGUOUS,
    TEMPLATE_INVALID, WORKSPACE_ARCHIVE_UNFINISHED, WORKSPACE_BAD_NAME, WORKSPACE_BUSY,
    WORKSPACE_CHANGED, WORKSPACE_CREATING, WORKSPACE_DIRTY, WORKSPACE_EXISTS,
    WORKSPACE_HOST_MISMATCH, WORKSPACE_IGNORED_FILES, WORKSPACE_MISMATCHED_CHECKOUT,
    WORKSPACE_NOT_FOUND, WORKSPACE_OTHER_HOST, WORKSPACE_STATE_CHANGED,
    WORKSPACE_TRANSITION_REFUSED, WORKSPACE_WORKTREE_KIND, WORKSPACE_WRONG_LOCK,
};
pub(crate) use recovery::GIT;
pub(crate) use removal::{RemoveFlags, volumes_kept};

/// Returns what `failure` gives its caller: its code and exit code on the
/// first line, then its recovery, each alternative and each field on a line
/// of its own. A table test compares this text for every variant of a
/// failure type with the text that an earlier impl gave.
#[cfg(test)]
pub(crate) fn rendered(failure: &dyn Failure) -> String {
    use std::fmt::Write as _;

    let code = failure.code();
    let mut text = format!(
        "{}::{}::{} exits {}\n  recovery {:?}\n",
        code.component(),
        code.area(),
        code.reason(),
        crate::TOOL.failure_exit(code),
        failure.recovery(),
    );
    for alternative in failure.alternatives() {
        writeln!(text, "  alternative {alternative:?}").unwrap();
    }
    for field in failure.fields() {
        writeln!(text, "  field {} = {:?}", field.name(), field.value()).unwrap();
    }
    text
}

/// A failure of a workspace verb.
#[derive(Debug)]
pub(crate) enum MxvFailure {
    /// No workspace has the name.
    NotFound {
        /// The name.
        name: String,
    },
    /// Another workspace took the name while the command waited for the
    /// lock, such as through `mxv archive` and then `mxv new`.
    Replaced {
        /// The name.
        name: String,
        /// The stable id of the workspace that holds the name now.
        id: String,
    },
    /// `mxv new` did not finish the workspace, so its record names
    /// checkouts that may be missing or partial.
    Creating {
        /// The workspace's name.
        name: String,
    },
    /// Another workspace has the name.
    Exists {
        /// The name.
        name: String,
    },
    /// The name breaks the naming rules.
    BadName {
        /// The name as the caller typed it.
        name: String,
        /// The rule it breaks.
        reason: BadName,
    },
    /// A checkout has uncommitted or untracked changes.
    Dirty {
        /// The workspace's name.
        name: String,
        /// Each change, with its checkout's name in front.
        changes: Vec<String>,
        /// What the caller gave.
        flags: RemoveFlags,
        /// The test output that the offered `mxv archive` deletes; `None` offers none.
        archives: Option<Vec<String>>,
    },
    /// A checkout holds ignored files outside the disposable set.
    IgnoredFiles {
        /// The workspace's name.
        name: String,
        /// Each ignored path, with its checkout's name in front.
        paths: Vec<String>,
        /// Why a checkout's disposable set holds fewer globs than its
        /// `mxv.toml` declares, such as an invalid manifest.
        warnings: Vec<String>,
        /// What the caller gave.
        flags: RemoveFlags,
        /// The test output that the offered `mxv archive` deletes; `None` offers none.
        archives: Option<Vec<String>>,
    },
    /// The removal would delete paths that only the repository's own
    /// `mxv.toml` declares disposable, and `--yes` without `--force` gave
    /// no person a chance to confirm them.
    ManifestDisposable {
        /// The workspace's name.
        name: String,
        /// Each such path, with its checkout's name in front.
        paths: Vec<String>,
        /// What the caller gave.
        flags: RemoveFlags,
    },
    /// The workspace changed while mxv waited for the confirmation, so the
    /// removal would lose more than mxv showed, and mxv removed nothing.
    Changed {
        /// The workspace's name.
        name: String,
    },
    /// A process outside phase works in the workspace, so `remove` refuses
    /// without `--force`.
    RemoveInUse {
        /// The workspace's name.
        name: String,
        /// Which process, in a clause.
        reason: String,
        /// What the caller gave.
        flags: RemoveFlags,
    },
    /// The records of the name changed between the question of `mxv
    /// repair` and the repair, so it would do something other than what
    /// the person confirmed.
    RepairChanged {
        /// The name.
        name: String,
    },
    /// The records of the name changed between the question of `mxv
    /// restore` and the act: another archive of the name replaced the one
    /// that the restore asked about, so mxv built nothing, or the archive
    /// that an earlier restore left changed before its deletion, so mxv
    /// deleted nothing.
    RestoreChanged {
        /// The name.
        name: String,
        /// What the caller gave.
        given: crate::archive::failure::Given,
    },
    /// A checkout's `HEAD` holds commits that no branch holds.
    StrayCommits {
        /// The workspace's name.
        name: String,
        /// The checkout's directory.
        path: PathBuf,
        /// Whether the directory is not there.
        gone: bool,
        /// The number of commits that removing the checkout would lose.
        commits: u32,
        /// What the caller gave.
        flags: RemoveFlags,
    },
    /// A clone holds commits that no remote branch of its `origin` holds.
    Unpushed {
        /// The workspace's name.
        name: String,
        /// The clone's directory.
        path: PathBuf,
        /// The number of commits that deleting the clone would lose.
        commits: u32,
        /// How long ago the clone's mirror last fetched from origin. The
        /// count compares against the heads and tags that the mirror held
        /// then, and against the clone's own remote branches. `None` when
        /// the mirror has never fetched.
        fetched_ago: Option<crumbkit::Age>,
        /// What the caller gave.
        flags: RemoveFlags,
        /// The test output that the offered `mxv archive` deletes; `None` offers none.
        archives: Option<Vec<String>>,
    },
    /// A clone holds stash entries.
    Stashed {
        /// The workspace's name.
        name: String,
        /// The clone's directory.
        path: PathBuf,
        /// The number of stash entries.
        stashes: u32,
        /// What the caller gave.
        flags: RemoveFlags,
        /// The test output that the offered `mxv archive` deletes; `None` offers none.
        archives: Option<Vec<String>>,
    },
    /// A checkout is locked for a reason other than `initializing`.
    Locked {
        /// The workspace's name.
        name: String,
        /// The checkout's repository.
        repository: PathBuf,
        /// The checkout's directory.
        path: PathBuf,
        /// Whether the directory is not there.
        gone: bool,
        /// The lock's reason.
        reason: String,
    },
    /// The workspace's directory already exists.
    DirectoryTaken {
        /// The directory.
        path: PathBuf,
    },
    /// A checkout directory exists, and its repository does not list it.
    Unowned {
        /// The workspace's name.
        name: String,
        /// The directory.
        path: PathBuf,
    },
    /// The repository already has a branch with the workspace's name.
    BranchExists {
        /// The repository's top-level directory.
        repository: PathBuf,
        /// The branch.
        branch: String,
    },
    /// Two checkouts of the workspace would share a folder, or a folder
    /// would take the name of a file that mxv writes.
    FolderTaken {
        /// The repository whose checkout would take the folder.
        repository: PathBuf,
        /// The folder.
        folder: String,
    },
    /// An `--as` folder name breaks the naming rules.
    BadFolder {
        /// The folder name as the caller typed it.
        folder: String,
        /// The rule it breaks.
        reason: String,
    },
    /// A `--repo` value is a URL that can carry a credential or reach git
    /// as an option, which mxv does not take on its command line.
    OriginRefused {
        /// Why the URL is refused. It holds no part of the value.
        refusal: RepoUrlError,
    },
    /// The workspace has no checkout with the folder.
    CheckoutNotFound {
        /// The workspace's name.
        name: String,
        /// The folder.
        checkout: String,
        /// The folders that the workspace has.
        checkouts: Vec<String>,
    },
    /// `mxv add` named a workspace of git worktrees.
    Worktrees {
        /// The workspace's name.
        name: String,
    },
    /// `mxv add` without `--manifest` named a workspace with one checkout
    /// and a workspace manifest.
    ManifestNeeded {
        /// The workspace's name.
        name: String,
        /// The workspace manifest.
        manifest: PathBuf,
        /// The folder of the workspace's one checkout.
        folder: String,
        /// The `mxv add` that the caller ran, which the next step repeats.
        given: Box<add::Given>,
    },
    /// An earlier `mxv add` left a checkout of the workspace unfinished,
    /// and this `mxv add` names another checkout.
    Incomplete {
        /// The workspace's name.
        name: String,
        /// The folder of the unfinished checkout.
        folder: String,
        /// The repository of the unfinished checkout, or the mirror of a
        /// checkout made from an origin.
        repository: PathBuf,
        /// The `mxv add` that resumes the checkout.
        resume: Box<add::Resume>,
    },
    /// `mxv add` would prefix the names of the workspace's one checkout
    /// with its folder, which is not a folder name.
    ExistingFolderInvalid {
        /// The workspace's name.
        name: String,
        /// The folder of the workspace's one checkout.
        folder: String,
        /// The rule it breaks.
        reason: String,
    },
    /// `mxv add` resumes an unfinished checkout whose directory holds
    /// something that mxv does not delete.
    ResumeBlocked {
        /// The workspace's name.
        name: String,
        /// The directory of the unfinished checkout.
        path: PathBuf,
        /// What the directory holds.
        reason: String,
    },
    /// mxv finds no home directory.
    NoHome,
    /// `MXV_ROOT` is a relative path.
    RelativeRoot {
        /// The value of `MXV_ROOT`.
        value: PathBuf,
    },
    /// The config file does not parse, or sets what mxv does not accept.
    BadConfig {
        /// The config file.
        path: PathBuf,
        /// The line at fault, counted from 1, when the parser names one.
        line: Option<usize>,
        /// What is wrong, and whether it is a key that is no setting.
        reason: String,
        unknown_key: bool,
    },
    /// The config file is there but cannot be read.
    ConfigUnreadable {
        /// The config file.
        path: PathBuf,
        /// The error of the read.
        source: std::io::Error,
    },
    /// `mxv clean --over-limit` ran, and the config file sets no
    /// `max_disposable`.
    NoLimit {
        /// The config file.
        path: PathBuf,
        /// The `--idle` that the caller gave.
        idle: Option<std::time::Duration>,
        /// Whether the caller gave `--disposable`.
        disposable: bool,
    },
    /// `mxv clean` could not delete every disposable path of a workspace.
    /// It deleted the others and reports them.
    PartlyCleaned {
        /// The workspace's name.
        name: String,
        /// The first file or directory that could not be deleted.
        path: PathBuf,
        /// Each path that the run deleted, with its checkout's name in
        /// front.
        deleted: Vec<String>,
        /// Each path whose deletion failed, with the entry that failed and
        /// why.
        failed: Vec<String>,
        /// The bytes that the run freed in the workspace.
        freed: u64,
    },
    /// A technical failure of the multiverse library.
    Library(Error),
}

/// Returns `path` as text for a field or a hint.
pub(crate) fn shown(path: &Path) -> String {
    path.display().to_string()
}
