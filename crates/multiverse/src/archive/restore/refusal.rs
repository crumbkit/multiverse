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
    /// The pinned commit is nowhere that mxv can read it.
    CommitMissing {
        /// The checkout's folder.
        folder: String,
        /// The commit.
        commit: String,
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
    /// A legacy archive still holds saved `root/` or
    /// `$XDG_DATA_HOME/mxv/archives/<id>` files on disk that this version of
    /// mxv no longer restores. Without `--force`, restore refuses before
    /// deleting them so the person can copy or extract anything they still
    /// need.
    LegacyFiles {
        /// Each legacy path still present on disk.
        paths: Vec<PathBuf>,
    },
}
