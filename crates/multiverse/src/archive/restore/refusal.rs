//! Why a restore built nothing, and what a lost mirror took with it.

use std::path::PathBuf;

use crate::archive::Archive;
use crate::repo_url::RepoUrlError;

/// What a clone's lost mirror took with it, for one checkout.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct MirrorLoss {
    /// The checkout's folder.
    pub folder: String,
    /// The mirror that is gone.
    pub mirror: PathBuf,
    /// What only that mirror held, one phrase for each kind, such as
    /// `1 stash`. The commit of `HEAD` is not listed, because the origin may
    /// hold it, but the commits of `HEAD` that origin did not hold when the
    /// workspace was archived are.
    pub items: Vec<String>,
}

/// Something a restore from origin could not put back, because only the
/// lost mirror held it.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct LostPin {
    /// The checkout's folder.
    pub folder: String,
    /// What was lost, in a phrase.
    pub what: String,
}

/// Why `mxv restore` built nothing.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum RestoreRefusal {
    /// A clone's mirror is gone, and the restore may not ask the origin.
    /// `--from-origin` makes the mirror again and restores what the origin
    /// holds.
    MirrorMissing {
        /// Each checkout whose mirror is gone, with what it would lose.
        checkouts: Vec<MirrorLoss>,
    },
    /// No archive has the name.
    NotFound,
    /// The archive has not finished, and `mxv archive` finishes it, or its
    /// move to a dated name has not, and `mxv repair` finishes that.
    Unfinished(Box<Archive>),
    /// A workspace holds the name, or something exists at the recorded
    /// path.
    NameTaken {
        /// The workspace's recorded directory.
        path: PathBuf,
        /// Whether a workspace record holds the name.
        record: bool,
    },
    /// A worktree's branch points at another commit than the pin.
    BranchMoved {
        /// The checkout's folder.
        folder: String,
        /// The branch.
        branch: String,
        /// The commit that the archive pinned.
        pinned: String,
        /// The commit that the branch points at now.
        tip: String,
    },
    /// The pinned commit is nowhere that mxv can read it.
    CommitMissing {
        /// The checkout's folder.
        folder: String,
        /// The commit.
        commit: String,
    },
    /// A file of the archive differs from its recorded digest.
    RootFileChanged {
        /// The file, relative to the workspace's directory.
        path: String,
    },
    /// An entry of the archive's tar of ignored files is missing or differs
    /// from its digest; `--force` restores without it.
    IgnoredDamaged {
        /// Each archived path, as `<folder>/<path>`.
        paths: Vec<String>,
    },
    /// The rebuilt workspace already holds something at an ignored entry's
    /// path.
    IgnoredTaken {
        /// Each archived path, as `<folder>/<path>`.
        paths: Vec<String>,
    },
    /// The archive holds files that a host's [`ArchiveHook`](crate::ArchiveHook)
    /// kept, and the [`Archives`](crate::archive::Archives) have no hook to
    /// check them, so a restore would drop them. Nothing was written. The
    /// host that made the archive restores it.
    HostHookMissing {
        /// The name of the host profile that owned the workspace, or
        /// `None` when the record names none.
        owner: Option<crate::host::HostName>,
    },
    /// A host file of the archive is missing or differs from its recorded
    /// digest. The restore was undone and the archive is whole.
    HostFilesDamaged {
        /// Each file, relative to the host's directory.
        paths: Vec<String>,
    },
    /// The archive records an origin that [`RepoUrl::parse`](crate::RepoUrl::parse)
    /// refuses, such as one with a query, which only an archive written
    /// before mxv read origins as a [`RepoUrl`](crate::RepoUrl) can hold.
    /// The restore made nothing, and the archive is whole.
    OriginRefused {
        /// The folder of the checkout whose origin it is.
        folder: String,
        /// Why the origin is refused.
        refusal: RepoUrlError,
    },
    /// The host's [`ArchiveHook::check`](crate::ArchiveHook::check) refused
    /// the files that the restore put back. The restore was undone and the
    /// archive is whole.
    HostCheckFailed {
        /// The hook's message.
        message: String,
    },
}
