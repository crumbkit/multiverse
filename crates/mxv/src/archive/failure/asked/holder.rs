//! Finds in mxv's records what holds a name, a directory or a pin, and the
//! command that finishes an archive.

use std::path::PathBuf;

use multiverse::health::{self, Rebuilt};
use multiverse::{Archive, ArchiveRecords, ArchiveState, Records, Workspace};

use super::super::{Finisher, Holder, Occupant, PinHolder};
use super::Asked;
use crate::archive::archives;
use crate::failures::MxvFailure;

impl Asked<'_> {
    /// Returns each repository and mirror that held a pin of the archive and
    /// is not there.
    pub(crate) fn lost(&self) -> Vec<PathBuf> {
        self.archived().as_ref().map(lost).unwrap_or_default()
    }

    /// Returns the command that finishes the unfinished archive of the name.
    /// Records that cannot be read give `mxv archive -w`, which then names
    /// what is wrong with them.
    pub(crate) fn finisher(&self) -> Finisher {
        let read = || -> Result<(Records, ArchiveRecords), MxvFailure> {
            let live = multiverse::Store::new(self.environment.records()?).list()?;
            Ok((live, archives(self.environment)?.list()?))
        };
        read().map_or(Finisher::Archive, |(live, archives)| {
            Finisher::of(&live, &archives, self.name)
        })
    }

    /// Returns the workspace of the name, or `None` when mxv finds none or
    /// cannot read its record.
    pub(super) fn live(&self) -> Option<Workspace> {
        let records = self.environment.records().ok()?;
        multiverse::Store::new(records).read(self.name).ok()?
    }

    /// Returns the archive of the name, or `None` when mxv finds none or
    /// cannot read its record.
    pub(super) fn archived(&self) -> Option<Archive> {
        archives(self.environment).ok()?.read(self.name).ok()?
    }

    /// Returns the workspace that holds the name of the archive that a
    /// restore refuses.
    pub(super) fn occupant(&self) -> Occupant {
        self.archived()
            .zip(self.live())
            .and_then(|(archive, workspace)| gone_since(&archive, &workspace))
            .map_or(Occupant::Workspace, Occupant::Partly)
    }

    /// Returns what holds the pins of the archived checkout `folder`.
    pub(super) fn pin_holder(&self, folder: &str) -> PinHolder {
        let archive = self.archived();
        let checkout = archive
            .iter()
            .flat_map(|archive| &archive.checkouts)
            .find(|checkout| checkout.folder == folder);
        match checkout.map(|checkout| (&checkout.mirror, &checkout.source)) {
            Some((Some(mirror), _)) => PinHolder::Mirror(mirror.clone()),
            Some((None, source)) => PinHolder::Repository(source.clone()),
            None => PinHolder::Repository(PathBuf::new()),
        }
    }
}

/// Returns each repository and mirror that held a pin of `archive` and is
/// not there, so putting it back brings the pins back.
pub(crate) fn lost(archive: &Archive) -> Vec<PathBuf> {
    let mut lost: Vec<PathBuf> = archive
        .checkouts
        .iter()
        .map(|checkout| checkout.pin_repository().to_path_buf())
        .filter(|holder| !holder.is_dir())
        .collect();
    lost.dedup();
    lost
}

/// Returns what `archive`, which holds the name of `live`, is to it.
pub(super) fn holder(archive: &Archive, live: Option<&Workspace>) -> Holder {
    if archive.state != ArchiveState::Archived {
        return if archive.counts_as_retired() {
            Holder::Retired(lost(archive))
        } else {
            Holder::Retiring
        };
    }
    let Some(live) = live else {
        return Holder::Older;
    };
    match health::rebuilt(archive, live) {
        Rebuilt::Whole => Holder::Rebuilt,
        Rebuilt::Partly => Holder::Partly(gone(live)),
        Rebuilt::Unrelated => Holder::Older,
    }
}

/// Returns the directory of `workspace` that is gone since a restore rebuilt
/// the workspace from `archive`, or `None` for another workspace and for one
/// that is whole.
fn gone_since(archive: &Archive, workspace: &Workspace) -> Option<PathBuf> {
    (health::rebuilt(archive, workspace) == Rebuilt::Partly).then(|| gone(workspace))
}

/// Returns the first directory of `workspace`, which is partly gone, that is
/// gone: its own, or a checkout's.
fn gone(workspace: &Workspace) -> PathBuf {
    let checkouts = workspace.checkouts.iter().map(|checkout| &checkout.path);
    std::iter::once(&workspace.path)
        .chain(checkouts)
        .find(|path| !path.is_dir())
        .unwrap_or(&workspace.path)
        .clone()
}
