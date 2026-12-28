//! Carrying out an archive in its fixed order: writing the record,
//! committing the uncommitted work, pinning what the archive keeps, keeping
//! the ignored files, copying the root files, and retiring each checkout.

use std::path::Path;

use crate::archive::admit::{ArchivePlan, ArchivePlanned, ArchiveRefusal, NotRestored};
use crate::archive::root::Owner;
use crate::archive::{
    Archive, ArchiveState, ArchivedCheckout, Archives, KeptWip, NO_HOST_ARCHIVE_VERSION,
};
use crate::archive::{IgnoredEntry, host_files, ignored, root};
use crate::backend::Backend;
use crate::disk::DisposablePath;
use crate::error::Error;
use crate::printable::in_quotes;
use crate::record::WorkspaceState;
use crate::workspaces::{
    BranchFate, CheckoutRemoval, Fate, Mode, Removal, RemovalOutcome, Workspaces, delete_directory,
};

mod checkout;
mod snapshot;

use checkout::Retiring;

/// The outcome of [`Workspaces::archive`].
#[derive(Debug)]
pub enum ArchiveOutcome {
    /// The workspace is gone, and the record says
    /// [`ArchiveState::Retired`] until [`Lifecycle::archive`](crate::Lifecycle::archive)
    /// or `mxv archive -w` marks it archived.
    Retired {
        /// The record.
        archive: Box<Archive>,
        /// What the removal of the workspace did.
        removal: Box<Removal>,
        /// Each disposable directory that the archive deleted, with its
        /// size measured before the checkouts moved.
        disposable: Vec<DisposablePath>,
        /// Each entry that appeared at the top level of a disposable
        /// directory after the measurement and that the archive deleted
        /// with the directory, with the checkout's folder in front, such as
        /// `app: target/late.o`.
        late: Vec<String>,
    },
    /// The archive stopped, and the workspace's remaining checkouts are in
    /// their places.
    Refused(ArchiveRefusal),
}

/// Returns the refusal of `plan` when an earlier archive still holds the
/// name, because the record of this one would replace it.
/// [`Lifecycle::archive`](crate::Lifecycle::archive) moves that archive and
/// takes it out of the plan first.
fn overwrites(plan: &ArchivePlan) -> Option<ArchiveOutcome> {
    let earlier = plan.earlier.as_ref()?;
    let refusal = ArchiveRefusal::NameTaken(Box::new(earlier.archive.clone()));
    Some(ArchiveOutcome::Refused(refusal))
}

/// Returns each checkout that `plan` retires, with its entry in `archive`,
/// whose checkouts are in the plan's order.
fn retiring_in<'a>(
    plan: &'a ArchivePlan,
    archive: &'a Archive,
) -> impl Iterator<Item = (&'a CheckoutRemoval, &'a ArchivedCheckout)> {
    plan.removal
        .checkouts
        .iter()
        .zip(&archive.checkouts)
        .filter(|(planned, _)| planned.directory == Fate::Removed)
}

impl<B: Backend> Workspaces<B> {
    /// Carries out `confirmed`, which [`Workspaces::plan_archive`] returned
    /// and the caller confirmed. The caller holds the workspace's lock and
    /// has stopped its processes.
    ///
    /// # Errors
    ///
    /// Returns [`Error::HostMismatch`] when `archives` belongs to another
    /// host than the workspaces, before it reads or writes anything.
    /// Returns the failures of the backend's commands and of the writes.
    /// The record stays, so the same command finishes the archive.
    pub fn archive(
        &self,
        archives: &Archives,
        confirmed: ArchivePlan,
    ) -> Result<ArchiveOutcome, Error> {
        self.same_host(archives)?;
        let name = confirmed.removal.workspace.name.clone();
        if let Some(refused) = overwrites(&confirmed) {
            return Ok(refused);
        }
        let index = archives.wip_index(&name)?;
        // What counts is what the checkouts hold from here on: anything that
        // appears later, even between the pin and the rename, refuses.
        let admitted = self.baselines(&confirmed, &index)?;
        // The workspace may have changed while the caller confirmed, and
        // the processes that the caller stopped may have written files, so
        // what counts is what is there now.
        let mut plan = match self.admit(
            archives,
            &name,
            confirmed.options,
            Mode::Change,
            Some(confirmed.id.clone()),
            false,
        )? {
            ArchivePlanned::Ready(plan) => match overwrites(&plan) {
                Some(refused) => return Ok(refused),
                None => *plan,
            },
            ArchivePlanned::Refused(refusal) => return Ok(ArchiveOutcome::Refused(refusal)),
            ArchivePlanned::Finish(_) | ArchivePlanned::Unchanged(_) => {
                return Ok(ArchiveOutcome::Refused(ArchiveRefusal::NotFound));
            }
        };
        if let Some(new) = plan.lost.iter().find(|item| !confirmed.lost.contains(item)) {
            return Ok(ArchiveOutcome::Refused(ArchiveRefusal::SourceChanged {
                folder: name.to_string(),
                differences: vec![format!(
                    "--force would lose more than mxv showed: {}",
                    in_quotes(new)
                )],
            }));
        }
        let retiring = || {
            plan.removal
                .checkouts
                .iter()
                .zip(&plan.checkouts)
                .filter(|(planned, _)| planned.directory == Fate::Removed)
        };
        for (_, archived) in retiring() {
            let baseline = admitted
                .get(&archived.folder)
                .and_then(|snapshot| snapshot.head.commit.as_deref());
            if baseline != Some(archived.commit.as_str()) {
                return Ok(ArchiveOutcome::Refused(ArchiveRefusal::SourceChanged {
                    folder: archived.folder.clone(),
                    differences: vec![format!(
                        "HEAD moved from {baseline:?} to {} while mxv admitted it",
                        archived.commit
                    )],
                }));
            }
        }
        // The workspace's state names the archive before the archive
        // record exists, so a workspace removed after this point leaves a
        // record that says the removal came before every checkout retired.
        // A record that an earlier run wrote under another id than the
        // state names wins, because its pins carry its id.
        let workspace = &mut plan.removal.workspace;
        let names_other = workspace
            .state()
            .archive()
            .is_some_and(|archive| *archive != plan.id);
        if plan.resuming.is_some() && names_other {
            self.store.repoint(workspace, &plan.id)?;
        }
        self.store
            .advance(workspace, WorkspaceState::retiring(plan.id.clone()))?;
        (self.checkpoint)("state")?;
        // The record comes before the pins, so a run that stops between
        // them leaves the archive's id, and the next run writes the same
        // pins again instead of leaving these behind under an id nothing
        // names. The record takes the stable id that the move to retiring
        // gave a workspace without one.
        let mut archive = plan.record(&name);
        archives.write(&mut archive)?;
        (self.checkpoint)("record")?;
        self.commit_wip(&plan, &mut archive, &index)?;
        archives.write(&mut archive)?;
        (self.checkpoint)("wip")?;
        for (planned, archived) in retiring_in(&plan, &archive) {
            self.pin(planned, archived)?;
        }
        (self.checkpoint)("pins")?;
        // The record already carries the entries of the checkouts that an
        // earlier run retired, which only the tar holds now; the standing
        // checkouts' files are written again and the carried ones copied.
        let sources = plan.ignored_sources();
        if !sources.is_empty() {
            let carried = archive.ignored.clone();
            archive.ignored =
                ignored::keep_carrying(&archives.data_of(&archive.id), &sources, &carried)?;
            archives.write(&mut archive)?;
        }
        (self.checkpoint)("ignored")?;
        let generated = self.written_agents(&plan.removal.workspace)?;
        let hooked = archives.hook().is_some();
        root::copy_in(
            archives,
            &mut archive,
            &plan.removal.workspace,
            &generated,
            Owner::of(archives, &self.host),
        )?;
        archives.write(&mut archive)?;
        (self.checkpoint)("root")?;
        // The host's files are kept and listed before any checkout moves,
        // so a hook that fails leaves the workspace whole.
        host_files::keep(archives, &mut archive, &plan.removal.workspace)?;
        archives.write(&mut archive)?;
        (self.checkpoint)("host")?;
        let nothing = NotRestored::default();
        let mut late = Vec::new();
        for (planned, archived) in retiring_in(&plan, &archive) {
            let folder = planned.checkout.name.as_str();
            let kept: Vec<IgnoredEntry> = archive
                .ignored
                .iter()
                .filter(|entry| entry.folder() == folder)
                .cloned()
                .collect();
            let Some(admitted) = admitted.get(folder) else {
                continue;
            };
            let retired = self.retire(
                archives,
                &plan.removal,
                planned,
                archived,
                admitted,
                Retiring {
                    left_out: plan.left_out(folder),
                    sources: &plan.ignored_in(folder),
                    kept: &kept,
                    not_restored: confirmed.not_restored.get(folder).unwrap_or(&nothing),
                },
                &index,
            )?;
            match retired {
                Ok(found) => late.extend(found),
                Err(refusal) => return Ok(ArchiveOutcome::Refused(refusal)),
            }
        }
        let differences = root::differences(
            &archive,
            &plan.removal.workspace,
            &generated,
            Owner::of(archives, &self.host),
        )?;
        if !differences.is_empty() {
            return Ok(ArchiveOutcome::Refused(ArchiveRefusal::SourceChanged {
                folder: "root".to_owned(),
                differences,
            }));
        }
        root::delete_originals(
            &archive,
            &plan.removal.workspace,
            &generated,
            Owner::of(archives, &self.host),
        )?;
        if hooked {
            // The hook's save carried what the host wanted of its
            // directory, which `root` leaves out.
            delete_directory(&plan.removal.workspace.path.join(self.host.host_dir()))?;
        }
        (self.checkpoint)("delete")?;
        self.finish_removal(archives, archive, plan.removal, plan.disposable, late)
    }

    /// Writes the commits of the uncommitted work of each checkout that
    /// `plan` retires and that has any, and names them in `archive`. The
    /// commits take the archive's time, so a later run writes the same
    /// commits for the same work.
    fn commit_wip(
        &self,
        plan: &ArchivePlan,
        archive: &mut Archive,
        index: &Path,
    ) -> Result<(), Error> {
        let time = archive.time;
        for (planned, archived) in plan.removal.checkouts.iter().zip(&mut archive.checkouts) {
            if planned.directory != Fate::Removed {
                continue;
            }
            let has_work = plan
                .uncommitted
                .iter()
                .any(|work| work.folder == planned.checkout.name && !work.changes.is_empty());
            archived.kept.wip = if has_work {
                let written = self.backend.write_wip(
                    &planned.checkout.path,
                    index,
                    plan.left_out(&planned.checkout.name),
                    time,
                    &self.host,
                )?;
                Some(KeptWip {
                    index: written.index,
                    worktree: written.worktree,
                })
            } else {
                None
            };
        }
        Ok(())
    }

    /// Marks `archive` retired, now that every checkout is retired and the
    /// extra files are deleted, removes the workspace, and names in the
    /// outcome the disposable directories `disposable` that went with the
    /// checkouts and the entries `late` that appeared in them after they
    /// were measured. The record says retired before the workspace record
    /// goes, so an archive without its workspace is finished only when it
    /// retired every checkout.
    fn finish_removal(
        &self,
        archives: &Archives,
        mut archive: Archive,
        mut removal: Removal,
        disposable: Vec<DisposablePath>,
        late: Vec<String>,
    ) -> Result<ArchiveOutcome, Error> {
        let name = archive.name.clone();
        archive.state = ArchiveState::Retired;
        archives.write(&mut archive)?;
        (self.checkpoint)("retired")?;
        for planned in &mut removal.checkouts {
            // A worktree's branch stays in its repository, and the pin
            // keeps a commit that a later change of the branch abandons.
            planned.branch = BranchFate::KeptUnmerged { commits: None };
            planned.tip = None;
        }
        match self.remove(removal)? {
            RemovalOutcome::Done(removal) => {
                (self.checkpoint)("removed")?;
                Ok(ArchiveOutcome::Retired {
                    archive: Box::new(archive),
                    removal: Box::new(removal),
                    disposable,
                    late,
                })
            }
            RemovalOutcome::Changed(_) => {
                Ok(ArchiveOutcome::Refused(ArchiveRefusal::SourceChanged {
                    folder: name.to_string(),
                    differences: vec!["the workspace changed while mxv removed it".to_owned()],
                }))
            }
        }
    }

    /// Marks `archive`, whose workspace is gone, as finished. Only the
    /// library calls it, with the archive of an [`ArchivePlanned::Finish`],
    /// of an [`ArchiveOutcome::Retired`] or of a repaired rename, because an
    /// archive that does not count as retired
    /// ([`Archive::counts_as_retired`]) must never be finished.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Unwritable`] when the record cannot be written.
    pub(crate) fn finish_archive(
        &self,
        archives: &Archives,
        archive: &mut Archive,
    ) -> Result<(), Error> {
        archive.state = ArchiveState::Archived;
        archive.version = NO_HOST_ARCHIVE_VERSION;
        archives.write(archive)
    }
}
