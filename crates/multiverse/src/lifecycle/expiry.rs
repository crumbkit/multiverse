//! The deletion of an archive that has expired: nobody named it, so mxv
//! deletes it only when nothing in it is found nowhere else and nothing else
//! uses its data.

use super::{ArchiveDeleted, Lifecycle, VolumesAsked};
use crate::archive::{Archive, ArchiveRecords, Held, held};
use crate::backend::{Backend, KnowsOrigin};
use crate::disk::freeable;
use crate::error::Error;
use crate::health::{Rebuilt, rebuilt};
use crate::name::WorkspaceName;
use crate::store::Records;

/// Every workspace record and every archive record, as one reading found
/// them, which decide whether an archive may expire.
#[derive(Debug)]
#[non_exhaustive]
pub struct ExpiryRecords {
    /// The workspaces.
    pub workspaces: Records,
    /// The archives.
    pub archives: ArchiveRecords,
}

/// Why a finished archive does not expire, however old it is. The enum is
/// exhaustive, so a caller that prints each reason must handle a new one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Unexpired {
    /// The move of the archive to a dated name stopped, and this other name
    /// holds the other record of it.
    HalfMoved(WorkspaceName),
    /// The archive holds these things that are found nowhere else. There is
    /// at least one.
    Holds(Vec<Held>),
    /// The live workspace of this name has the archive's stable id, so the
    /// docker volumes, the service data and the secrets are its own.
    UsedByWorkspace(WorkspaceName),
    /// The archive of this name has the same stable id, so the docker
    /// volumes, the service data and the secrets are its too.
    UsedByArchive(WorkspaceName),
    /// A record cannot be read, and it could be of a workspace or an archive
    /// that shares something with the archive.
    Unreadable {
        /// The error of the record, which names its file.
        reason: String,
    },
}

/// How [`Lifecycle::expire_archive`] ended without an error.
#[derive(Debug)]
pub enum Expired {
    /// The deletion ran, and ended so.
    Ended(ArchiveDeleted),
    /// The archive does not expire any more, and nothing was deleted.
    Kept(Unexpired),
}

impl<B: Backend + KnowsOrigin> Lifecycle<'_, B> {
    /// Reads every workspace record and every archive record.
    ///
    /// # Errors
    ///
    /// Returns [`Error::HostMismatch`] when the archives belong to another
    /// host than the workspaces, and [`Error::StateUnreadable`] when a
    /// directory of records cannot be read.
    pub fn expiry_records(&self) -> Result<ExpiryRecords, Error> {
        self.workspaces.same_host(self.archives)?;
        Ok(ExpiryRecords {
            workspaces: self.workspaces.store.list()?,
            archives: self.archives.list()?,
        })
    }

    /// Returns why `archive`, a finished one, does not expire, or `None` when
    /// its age alone decides. It contacts no remote: what `origin` holds is
    /// what the mirror last fetched, or for a worktree what its repository
    /// last fetched.
    ///
    /// # Errors
    ///
    /// Returns the failure of a lookup of what `origin` holds, such as in a
    /// mirror that is gone. The archive then stays.
    pub fn unexpired(
        &self,
        records: &ExpiryRecords,
        archive: &Archive,
    ) -> Result<Option<Unexpired>, Error> {
        let unreadable = |problem: &Error| {
            Some(Unexpired::Unreadable {
                reason: problem.to_string(),
            })
        };
        match records.archives.other_half(archive) {
            Ok(None) => {}
            Ok(Some(other)) => return Ok(Some(Unexpired::HalfMoved(other.name.clone()))),
            Err(problem) => return Ok(unreadable(problem)),
        }
        if let Some(workspace) = records
            .workspaces
            .workspaces
            .iter()
            .find(|workspace| rebuilt(archive, workspace) != Rebuilt::Unrelated)
        {
            return Ok(Some(Unexpired::UsedByWorkspace(workspace.name.clone())));
        }
        // The record of a live workspace that cannot be read could hold the
        // archive's stable id.
        if let Some(problem) = records.workspaces.problems.first() {
            return Ok(unreadable(problem));
        }
        if let Some(other) = records.archives.archives.iter().find(|other| {
            other.name != archive.name
                && archive.workspace_id.is_some()
                && other.workspace_id == archive.workspace_id
        }) {
            return Ok(Some(Unexpired::UsedByArchive(other.name.clone())));
        }
        let held = held(&self.workspaces.backend, archive)?;
        Ok((!held.is_empty()).then_some(Unexpired::Holds(held)))
    }

    /// Returns the bytes on disk that the expiry of `archive` frees: its
    /// record with the copies of files in it, its private tar and its service
    /// data. The docker volumes are docker's to measure, and a pin frees
    /// nothing, because a mirror keeps every object.
    #[must_use]
    pub fn archive_bytes(&self, archive: &Archive) -> u64 {
        let services = archive
            .workspace_id
            .as_ref()
            .and_then(|id| self.runs.service_data(id))
            .map_or(0, |data| freeable(data.dir()));
        freeable(&self.archives.dir_of(&archive.name))
            .saturating_add(freeable(&self.archives.data_of(&archive.id)))
            .saturating_add(services)
    }

    /// Deletes `confirmed`, an archive that a question named as expired, as
    /// [`Lifecycle::delete_archive`] deletes one. Under the lock of its name
    /// it reads every record again, and deletes nothing when the archive's
    /// record differs in any way from `confirmed`, or when
    /// [`Lifecycle::unexpired`] now gives a reason to keep it. The caller
    /// decides the age.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Lifecycle::expiry_records`],
    /// [`Lifecycle::unexpired`] and [`Lifecycle::delete_archive`].
    pub fn expire_archive(
        &self,
        confirmed: &Archive,
        asked: &VolumesAsked,
    ) -> Result<Expired, Error> {
        self.workspaces.same_host(self.archives)?;
        let lock = self.runs.lock(&confirmed.name)?;
        let Some(archive) = self.archives.read(&confirmed.name)? else {
            return Ok(Expired::Ended(ArchiveDeleted::Unchanged));
        };
        if archive != *confirmed {
            return Ok(Expired::Ended(ArchiveDeleted::Changed));
        }
        if let Some(why) = self.unexpired(&self.expiry_records()?, &archive)? {
            return Ok(Expired::Kept(why));
        }
        self.delete_archive_held(&lock, &archive, asked)
            .map(Expired::Ended)
    }
}
