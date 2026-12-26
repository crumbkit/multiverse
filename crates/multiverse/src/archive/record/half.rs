//! The two records that a stopped move of an archive to a dated name leaves.

use super::{Archive, ArchiveRecords, Archives};
use crate::error::Error;
use crate::health::{archive_name, could_be_half, record_path, rename_pair};
use crate::name::WorkspaceName;

/// Reports whether `problem`, the error of a record that cannot be read,
/// could be of the other half of `archive`. A record of another host is
/// readable and names its owner, and a move keeps the owner, so it is none.
fn suspect(archive: &Archive, problem: &Error) -> bool {
    if let Error::OtherHost { .. } = problem {
        return false;
    }
    let Some(name) = record_path(problem).and_then(archive_name) else {
        return true;
    };
    name.to_str()
        .and_then(|name| name.parse::<WorkspaceName>().ok())
        .is_some_and(|name| could_be_half(archive, &name))
}

impl ArchiveRecords {
    /// Returns the other record of `archive`, as [`Archives::other_half`]
    /// does, from these records.
    ///
    /// # Errors
    ///
    /// Returns the error of a record that cannot be read and that could be
    /// the other half.
    pub fn other_half<'a>(
        &'a self,
        archive: &'a Archive,
    ) -> Result<Option<&'a Archive>, &'a Error> {
        if let Some((old, dated)) = rename_pair(archive, &self.archives) {
            return Ok(Some(if old.name == archive.name { dated } else { old }));
        }
        match self
            .problems
            .iter()
            .find(|problem| suspect(archive, problem))
        {
            Some(problem) => Err(problem),
            None => Ok(None),
        }
    }
}

impl Archives {
    /// Returns the other record of `archive` when its move to a dated name
    /// stopped. Both records name the same pins and the same private tar, so
    /// until [`Workspaces::repair`](crate::Workspaces::repair) finishes the
    /// move, neither archive is restored or deleted.
    ///
    /// # Errors
    ///
    /// Returns [`Error::StateUnreadable`] when the directory cannot be read,
    /// and the error of a record that cannot be read when its name says that
    /// it could be the other half, because nothing then says whether the two
    /// share their pins and their tar.
    pub fn other_half(&self, archive: &Archive) -> Result<Option<Archive>, Error> {
        let records = self.list()?;
        if let Ok(found) = records.other_half(archive) {
            return Ok(found.cloned());
        }
        match records
            .problems
            .into_iter()
            .find(|problem| suspect(archive, problem))
        {
            Some(problem) => Err(problem),
            None => Ok(None),
        }
    }
}
