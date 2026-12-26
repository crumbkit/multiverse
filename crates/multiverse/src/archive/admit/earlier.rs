//! The finished archive of an earlier workspace that holds the name of the
//! workspace to archive, and the dated name that it takes.

use crate::archive::{Archive, ArchiveRefusal, ArchiveState, Archives};
use crate::backend::Backend;
use crate::error::Error;
use crate::health::{ArchiveReading, Rebuilt, rebuilt};
use crate::name::WorkspaceName;
use crate::record::Workspace;
use crate::workspaces::Workspaces;

/// The finished archive of an earlier workspace, which holds the name of the
/// workspace that an archive retires, and the name that it takes first.
/// [`Lifecycle::archive`](crate::Lifecycle::archive) moves it, so the
/// archive of the newer workspace takes the name and overwrites nothing.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct EarlierArchive {
    /// The earlier archive under the name that it has now.
    pub archive: Archive,
    /// The name that it takes: `NAME-YYYY-MM-DD`, from the day it was
    /// archived, or the first free name with `-2` to `-99` after the date.
    pub to: WorkspaceName,
}

impl EarlierArchive {
    /// Reports whether `other` gives the same archive the same name.
    pub(crate) fn is_same_move(&self, other: &Self) -> bool {
        self.archive.id == other.archive.id && self.to == other.to
    }
}

/// The archive that has the name of a workspace to archive.
pub(super) enum Beside {
    /// None has.
    Nothing,
    /// The record of an earlier run, which this run resumes.
    Resumed(Box<Archive>),
    /// The finished archive of an earlier workspace, which moves first.
    Earlier(Box<EarlierArchive>),
}

impl Beside {
    /// Returns the record that this run resumes, and the archive that moves
    /// first.
    pub(super) fn parts(self) -> (Option<Archive>, Option<EarlierArchive>) {
        match self {
            Self::Nothing => (None, None),
            Self::Resumed(archive) => (Some(*archive), None),
            Self::Earlier(earlier) => (None, Some(*earlier)),
        }
    }
}

/// Returns the refusal of the finished `archive` when it is one record of a
/// move to a dated name that stopped, and `reading` is what the records say
/// about it: of either record while no workspace has its name, and of the
/// dated one always. An archive of the workspace that holds the old name
/// finishes the move, so the old one is not refused beside a workspace.
pub(super) fn half_moved(
    archive: &Archive,
    live: Option<&Workspace>,
    reading: &ArchiveReading<'_>,
) -> Option<ArchiveRefusal> {
    let (old, dated) = reading.rename?;
    let is_dated = dated.name == archive.name;
    (archive.state == ArchiveState::Archived && (is_dated || live.is_none())).then(|| {
        let other = if is_dated { old } else { dated };
        ArchiveRefusal::RenameUnfinished(Box::new(other.clone()))
    })
}

impl<B: Backend> Workspaces<B> {
    /// Returns the move of the finished `archive` that holds the name of the
    /// workspace `live`, or `None` when it stays and the archive of `live`
    /// refuses: a restore rebuilt `live` from it, one of the two records
    /// lacks the stable id that would tell, or every dated name is taken.
    /// `rename` holds the two records of a move that stopped, older name
    /// first, whose dated name this one keeps.
    pub(super) fn earlier(
        &self,
        archives: &Archives,
        archive: &Archive,
        live: &Workspace,
        rename: Option<(&Archive, &Archive)>,
    ) -> Result<Option<EarlierArchive>, Error> {
        if archive.workspace_id.is_none()
            || live.id.is_none()
            || rebuilt(archive, live) != Rebuilt::Unrelated
        {
            return Ok(None);
        }
        let to = match rename {
            Some((_, dated)) => dated.name.clone(),
            None => match self.dated_name(archives, archive) {
                Ok(to) => to,
                Err(Error::DatedNamesTaken { .. }) => return Ok(None),
                Err(error) => return Err(error),
            },
        };
        Ok(Some(EarlierArchive {
            archive: archive.clone(),
            to,
        }))
    }
}
