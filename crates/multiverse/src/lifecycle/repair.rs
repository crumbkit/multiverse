//! Repairing the broken records of a name under the lock of each name that
//! the repair touches.

use super::{Lifecycle, RepairDone, Repairing, VolumesAsked};
use crate::error::Error;
use crate::health::Repaired;
use crate::name::WorkspaceName;
use crate::workspaces::Mode;
#[cfg(doc)]
use crate::workspaces::Workspaces;

impl<B: crate::backend::Backend> Lifecycle<'_, B> {
    /// Repairs the records of `name` as `confirmed` planned, which the
    /// caller got from [`Workspaces::repair`] in [`Mode::DryRun`] and asked
    /// about. It takes the locks of every name that the repair touches,
    /// each once and in name order: both names of a rename, so that a repair
    /// of either name excludes the other, and otherwise `name` alone. It
    /// plans the repair again, and changes nothing unless that plan is the
    /// confirmed one, which means the same directory moved aside, the same
    /// rename, a deletion, an undo or an abandon of the same archive. A renamed archive is finished under the lock
    /// of its new name, as [`Lifecycle::finish`] finishes an archive.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Busy`] when another command holds a lock for the
    /// whole lock wait, and the errors of the plan, the repair and the
    /// finish. The steps before a failure stay done.
    pub fn repair(&self, name: &WorkspaceName, confirmed: &Repaired) -> Result<Repairing, Error> {
        let mut locks = Vec::new();
        for held in lock_names(name, confirmed) {
            locks.push(self.runs.lock(&held)?);
        }
        let again = self.workspaces.repair(self.archives, name, Mode::DryRun)?;
        if !same_repair(confirmed, &again) {
            return Ok(Repairing::Changed);
        }
        let repaired = self.workspaces.repair(self.archives, name, Mode::Change)?;
        let Repaired::Renamed { from, mut archive } = repaired else {
            return Ok(Repairing::Done(Box::new(RepairDone {
                repaired,
                finish: None,
            })));
        };
        // The second plan named the dated name, so its lock is held. A
        // repair whose rename chose another name under the locks has
        // renamed the archive and leaves it retired, which `mxv archive -w`
        // of the new name finishes.
        let Some(held) = locks.iter().find(|held| *held.name() == archive.name) else {
            return Ok(Repairing::Changed);
        };
        let finish = self.finish_held(held, &mut archive, &VolumesAsked::default())?;
        Ok(Repairing::Done(Box::new(RepairDone {
            repaired: Repaired::Renamed { from, archive },
            finish,
        })))
    }
}

/// Returns the names whose locks the repair `planned` of `name` takes, in
/// the order it takes them. Two repairs that take the same two locks take
/// them in one order, so neither waits for the other while it holds the
/// first.
fn lock_names(name: &WorkspaceName, planned: &Repaired) -> Vec<WorkspaceName> {
    let mut names = vec![name.clone()];
    if let Repaired::Renamed { from, archive } = planned {
        names = vec![from.clone(), archive.name.clone()];
    }
    names.sort();
    names.dedup();
    names
}

/// Reports whether `again` is the repair that `confirmed` asked about: the
/// same directory moved aside, the same rename, a deletion of the same
/// archive, the same archive's stopped restore undone, or the same
/// archive abandoned. A deletion names its archive by id, because another repair,
/// a new archive and a stopped restore can leave another archive of the
/// name to delete while the question is open. A plan that asks no question
/// ([`Repaired::Unchanged`]) is never confirmed.
fn same_repair(confirmed: &Repaired, again: &Repaired) -> bool {
    match (confirmed, again) {
        (Repaired::MovedAside { kept: asked, .. }, Repaired::MovedAside { kept, .. }) => {
            asked == kept
        }
        (
            Repaired::Renamed {
                from: asked_from,
                archive: asked,
            },
            Repaired::Renamed { from, archive },
        ) => asked_from == from && asked.name == archive.name && asked.id == archive.id,
        (Repaired::Deleted(asked), Repaired::Deleted(deleted)) => {
            asked.archive.id == deleted.archive.id
        }
        (
            Repaired::Undone { archive: asked, .. },
            Repaired::Undone {
                archive: undone, ..
            },
        ) => asked.id == undone.id,
        (Repaired::Abandoned { id: asked, .. }, Repaired::Abandoned { id, .. }) => asked == id,
        (Repaired::Unchanged { .. }, _)
        | (Repaired::MovedAside { .. }, _)
        | (Repaired::Renamed { .. }, _)
        | (Repaired::Deleted(_), _)
        | (Repaired::Undone { .. }, _)
        | (Repaired::Abandoned { .. }, _) => false,
    }
}
