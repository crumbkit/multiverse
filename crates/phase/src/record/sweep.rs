//! `sweep`: stops what a workspace's run record names and phase no longer
//! supervises, and removes the record once everything is stopped.
//!
//! `sweep` stops keepers first, so that no keeper restarts its process,
//! then host processes, containers, networks and volumes. It stops a host
//! process only when its pid and start time both match the record, and on
//! Linux only when the process started in the current boot. It sends
//! `TERM`, to the process's group when the process leads its group and to
//! the process alone otherwise, and waits up to the kill wait for the
//! process and its group to go. Then it sends `KILL` and waits again. A
//! process that is still there after that is unstoppable, and the record
//! keeps it. A process whose start time phase may not read, as inside a
//! sandbox, is unknown, and the record keeps it unchanged. So is a process
//! recorded without a boot id on a system whose start times count from the
//! boot, such as Linux. A Docker object
//! is removed through [`Docker`], and when Docker does not answer, `sweep`
//! fails and keeps the record. A container that Docker may still be creating
//! for an interrupted `up`, as the [`open`](super::open) module says, is
//! kept, and with it the record and every network and volume of the run.

use std::time::{Duration, SystemTime};

use crate::clock::{deadline_in, wall_now};
use crate::engine::container::Identity as WorkspaceIdentity;
use crate::engine::host::{HostRunner, HostStop, HostStopped};
use crate::error::PhaseError;
use crate::name::WorkspaceId;
use crate::record::docker::{Docker, DockerFailure, DockerId, DockerKind, DockerObject};
use crate::record::open::may_be_creating;
use crate::record::process::{Identity, Processes};
use crate::record::run::{
    ContainerEntry, EntryState, HostEntry, ObjectKey, RunRecord, VolumeLifetime,
};
use crate::record::store::{Journal, RunStore, Written};
use crate::record::{Handle, ObjectKind, Role, SweepOutcome, Swept, SweptItem, SweptObject};

mod look;
#[cfg(test)]
mod tests;

use look::ours;

/// The waits of one sweep.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Waits {
    /// How long `sweep` waits for the lifecycle lock.
    pub(crate) lock: Duration,
    /// How long `sweep` waits after `TERM`, and again after `KILL`.
    pub(crate) kill: Duration,
}

/// What `sweep` calls to find and stop the objects of a record.
#[derive(Clone, Copy)]
pub(crate) struct Reach<'a> {
    /// The Docker calls.
    pub(crate) docker: &'a dyn Docker,
    /// The process table, which tells what a recorded process is now.
    pub(crate) processes: &'a dyn Processes,
    /// The host runner, which stops a keeper and its process.
    pub(crate) host: &'a dyn HostRunner,
    /// The prefix of the keys of the labels that a Docker object must
    /// carry.
    pub(crate) labels: &'a crate::engine::container::LabelPrefix,
}

/// Sweeps the workspace `workspace`, as the module docs say. A workspace
/// with no record has nothing to sweep, and `sweep` takes no lock for it.
/// With `dry_run`, it reads the record without the lock, reports what it
/// would stop, and changes nothing, not even by reaping a child.
///
/// # Errors
///
/// Returns [`PhaseError::Busy`] when another operation holds the lock,
/// the errors of reading and writing the record, [`PhaseError::Docker`]
/// when a Docker call fails, and [`PhaseError::ProcessTable`] when phase
/// cannot read or signal processes.
pub(crate) fn sweep(
    store: &RunStore,
    workspace: &WorkspaceId,
    dry_run: bool,
    reach: Reach<'_>,
    waits: Waits,
) -> Result<Swept, PhaseError> {
    let Some(Written { record, at }) = store.read_written(workspace)? else {
        return Ok(Swept::default());
    };
    let identity = WorkspaceIdentity {
        id: workspace.clone(),
        run_record: store.path(workspace),
        labels: reach.labels.clone(),
    };
    if dry_run {
        let mut sweeper = Sweeper {
            identity: &identity,
            journal: None,
            written: at,
            reach,
            waits,
        };
        return sweeper.run(&record);
    }
    let mut journal = Journal::open(store, workspace, waits.lock)?;
    let Some(record) = journal.record().cloned() else {
        return Ok(Swept::default());
    };
    let mut sweeper = Sweeper {
        identity: &identity,
        journal: Some(&mut journal),
        written: at,
        reach,
        waits,
    };
    let swept = sweeper.run(&record)?;
    journal.finish()?;
    Ok(swept)
}

/// One sweep in progress.
struct Sweeper<'j, 's, 'a> {
    /// The workspace and the run record of the state directory being
    /// swept, whose labels a Docker object must carry.
    identity: &'a WorkspaceIdentity,
    /// The journal that records each step, or `None` for a dry run.
    journal: Option<&'j mut Journal<'s>>,
    /// When the record of a dry run was last written. The journal knows it
    /// for any other sweep.
    written: SystemTime,
    /// The Docker calls and the process table.
    reach: Reach<'a>,
    /// The waits.
    waits: Waits,
}

impl Sweeper<'_, '_, '_> {
    /// Sweeps every object of `record`.
    fn run(&mut self, record: &RunRecord) -> Result<Swept, PhaseError> {
        let mut swept = Swept::default();
        let mut keepers = Vec::new();
        let mut processes = Vec::new();
        for (keeper, process) in record.host_pairs() {
            let (keeper, process) = self.host_pair(keeper, process)?;
            keepers.extend(keeper);
            processes.extend(process);
        }
        swept.items.extend(keepers);
        swept.items.extend(processes);
        for entry in &record.containers {
            let key = ObjectKey::Container(entry.app.clone(), entry.process.clone());
            let id = entry.id.clone().map(DockerId::Container);
            let object = DockerObject {
                identity: self.identity,
                kind: DockerKind::Container,
                name: &entry.name,
                id: id.as_ref(),
            };
            let (outcome, found) = if self.still_creating(entry, object)? {
                self.journal_step(|journal| journal.stopping(&key))?;
                (SweepOutcome::Creating, None)
            } else {
                self.docker_object(&key, entry.state, object)?
            };
            let handle = entry
                .id
                .clone()
                .or_else(|| found.and_then(DockerId::into_container))
                .map(Handle::container);
            swept.items.push(SweptItem::new(
                entry.app.clone(),
                entry.process.clone(),
                Role::Process,
                handle,
                outcome,
            ));
        }
        // A volume-owner helper that an interrupted `up` left behind is
        // not in the record, so the sweep finds it by its labels. A helper
        // matters only while the run it belongs to may still have a live
        // container or volume, so a record whose containers and volumes
        // have all stopped needs no Docker for it, and a host-only
        // workspace sweeps without Docker. When Docker does not answer,
        // there is nothing to remove: a helper cannot hold a volume while
        // Docker is down, and the next `up` removes a leftover helper
        // before it sets any owner.
        let live = record
            .containers
            .iter()
            .map(|entry| entry.state)
            .chain(record.volumes.iter().map(|entry| entry.state))
            .any(|state| state != EntryState::Stopped);
        if live && self.journal.is_some() {
            match self.reach.docker.remove_volume_helpers(self.identity) {
                Ok(()) => {}
                Err(source) if source.kind() == DockerFailure::Unavailable => {}
                Err(source) => return Err(PhaseError::Docker { source }),
            }
        }
        // A container that Docker is still creating may use each network
        // and volume of the run.
        let creating = swept
            .items
            .iter()
            .any(|item| item.outcome == SweepOutcome::Creating);
        for entry in &record.networks {
            if creating {
                swept.objects.push(SweptObject::new(
                    ObjectKind::Network,
                    entry.name.clone(),
                    SweepOutcome::Kept,
                ));
                continue;
            }
            let key = ObjectKey::Network(entry.name.clone());
            let id = entry.id.clone().map(DockerId::Network);
            let object = DockerObject {
                identity: self.identity,
                kind: DockerKind::Network,
                name: &entry.name,
                id: id.as_ref(),
            };
            let (outcome, _) = self.docker_object(&key, entry.state, object)?;
            swept.objects.push(SweptObject::new(
                ObjectKind::Network,
                entry.name.clone(),
                outcome,
            ));
        }
        for entry in &record.volumes {
            let outcome = if creating || entry.lifetime == VolumeLifetime::Workspace {
                SweepOutcome::Kept
            } else {
                let key = ObjectKey::Volume(entry.name.clone());
                let object = DockerObject {
                    identity: self.identity,
                    kind: DockerKind::Volume,
                    name: &entry.name,
                    id: None,
                };
                self.docker_object(&key, entry.state, object)?.0
            };
            swept.objects.push(SweptObject::new(
                ObjectKind::Volume,
                entry.name.clone(),
                outcome,
            ));
        }
        Ok(swept)
    }

    /// Sweeps the keeper `keeper` and the host process `process` of one
    /// app process, either of which the record may lack. Each that phase
    /// can prove is its own is stopped through the host runner, which stops
    /// the keeper first so that it does not restart its process.
    fn host_pair(
        &mut self,
        keeper: Option<&HostEntry>,
        process: Option<&HostEntry>,
    ) -> Result<(Option<SweptItem>, Option<SweptItem>), PhaseError> {
        let keeper = keeper
            .map(|entry| self.look(Role::Keeper, entry, Identity::Gone))
            .transpose()?;
        // A keeper that is phase's own vouches for the group of its app
        // when the app's leader has gone.
        let voucher = keeper
            .as_ref()
            .and_then(|look| look.identity)
            .unwrap_or(Identity::Gone);
        let process = process
            .map(|entry| self.look(Role::Process, entry, voucher))
            .transpose()?;
        let (ours_keeper, ours_process) = (ours(keeper.as_ref()), ours(process.as_ref()));
        if (ours_keeper.is_some() || ours_process.is_some()) && self.journal.is_some() {
            for look in [&keeper, &process].into_iter().flatten() {
                if look.outcome.is_none() {
                    self.journal_step(|journal| journal.stopping(&look.key))?;
                }
            }
            let stop = HostStop {
                keeper: ours_keeper,
                app: ours_process,
                signal: crate::plan::restart::StopSignal::Term,
                grace: self.waits.kill,
                kill_wait: self.waits.kill,
            };
            let deadline = deadline_in(self.waits.kill.saturating_add(self.waits.kill));
            // The runner reports how the pair ended, and each process is
            // then looked at again, so each gets its own outcome.
            let _: HostStopped = self.reach.host.stop(&stop, deadline)?;
        }
        let keeper = keeper.map(|look| self.conclude(look)).transpose()?;
        let process = process.map(|look| self.conclude(look)).transpose()?;
        Ok((keeper, process))
    }

    /// Reports whether Docker may still be creating the container `object`
    /// of `entry`. It asks Docker only for an entry that is still open, and
    /// Docker creates nothing when it lists the container or when another
    /// program's container has the name.
    fn still_creating(
        &self,
        entry: &ContainerEntry,
        object: DockerObject<'_>,
    ) -> Result<bool, PhaseError> {
        let open = match self.journal.as_deref() {
            Some(journal) => journal.may_be_creating(entry),
            None => may_be_creating(entry, Some(self.written), wall_now()),
        };
        if !open {
            return Ok(false);
        }
        self.reach
            .docker
            .name_taken(&object)
            .map(|taken| !taken)
            .map_err(|source| PhaseError::Docker { source })
    }

    /// Sweeps the Docker object `object`, whose record entry is `key` in
    /// `state`, and returns the outcome and the id that Docker gave.
    fn docker_object(
        &mut self,
        key: &ObjectKey,
        state: EntryState,
        object: DockerObject<'_>,
    ) -> Result<(SweepOutcome, Option<DockerId>), PhaseError> {
        if state == EntryState::Stopped {
            return Ok((SweepOutcome::Gone, None));
        }
        let docker = self.reach.docker;
        let docker_error = |source| PhaseError::Docker { source };
        let Some(id) = docker.find(&object).map_err(docker_error)? else {
            self.stopped(key)?;
            return Ok((SweepOutcome::Gone, None));
        };
        if self.journal.is_none() {
            return Ok((SweepOutcome::WouldStop, Some(id)));
        }
        self.journal_step(|journal| journal.stopping(key))?;
        docker.remove(&id, self.waits.kill).map_err(docker_error)?;
        let removed = DockerObject {
            id: Some(&id),
            ..object
        };
        if docker.find(&removed).map_err(docker_error)?.is_some() {
            return Ok((SweepOutcome::Unstoppable, Some(id)));
        }
        self.journal_step(|journal| journal.stopped(key))?;
        Ok((SweepOutcome::Stopped, Some(id)))
    }

    /// Records that `key` is gone, unless this is a dry run.
    fn stopped(&mut self, key: &ObjectKey) -> Result<(), PhaseError> {
        self.journal_step(|journal| journal.stopped(key))
    }

    /// Runs `step` on the journal, unless this is a dry run.
    fn journal_step(
        &mut self,
        step: impl FnOnce(&mut Journal<'_>) -> Result<(), PhaseError>,
    ) -> Result<(), PhaseError> {
        match self.journal.as_deref_mut() {
            Some(journal) => step(journal),
            None => Ok(()),
        }
    }
}
