//! Finds and deletes what the runs of a workspace left behind: phase's run
//! record and logs, the run files and the service data.

use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::PathBuf;

use phase::WorkspaceId;

use super::Volumes;
use crate::error::Error;
use crate::name::WorkspaceName;
use crate::runs::Runs;
use crate::store;

/// What [`Runs::forget_id`] did with a workspace id.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Forgotten {
    /// phase kept its run record, for the reason that each sentence gives,
    /// and the volumes and the logs stay.
    Held(Vec<String>),
    /// phase kept its run record, because docker may still be creating the
    /// container of the unit with this name, and the volumes and the logs
    /// stay.
    Creating(String),
    /// The run record and the logs are gone, with the docker volumes that
    /// these names name.
    Done {
        /// The names of the deleted volumes.
        volumes: Vec<String>,
    },
}

impl Runs {
    /// Returns the stable id and directory of each workspace's service data
    /// below the directory that [`Runs::with_services`] named, in id order,
    /// or none when it named none. An entry whose name is not an id is left
    /// out.
    ///
    /// # Errors
    ///
    /// Returns [`Error::StateUnreadable`] when the directory cannot be read.
    pub(crate) fn service_ids(&self) -> Result<Vec<(WorkspaceId, PathBuf)>, Error> {
        let Some(services) = &self.services else {
            return Ok(Vec::new());
        };
        Ok(store::entries(services)?
            .into_iter()
            .filter(|entry| entry.dir)
            .filter_map(|entry| Some((WorkspaceId::try_from(entry.name).ok()?, entry.path)))
            .collect())
    }

    /// Reports whether phase keeps a run record of the workspace id `id`,
    /// which names what may still run, such as `mxv-postgres` on the
    /// workspace's cluster.
    pub(crate) fn has_run_record(&self, id: &WorkspaceId) -> bool {
        fs::symlink_metadata(self.phase.run_record(id)).is_ok()
    }

    /// Deletes the service data of the workspace id `id` and returns its
    /// directory, or `None` when there was none or these runs were not
    /// told where it lives.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Unwritable`] when an entry cannot be deleted.
    pub(crate) fn delete_service_data(&self, id: &WorkspaceId) -> Result<Option<PathBuf>, Error> {
        let Some(data) = self.service_data(id) else {
            return Ok(None);
        };
        Ok(data.delete()?.then(|| data.dir().to_path_buf()))
    }

    /// Forgets the stable id `id` of the workspace `name`, as `forget_id`
    /// does without deleting volumes, and then deletes every run file of
    /// the workspace, whatever other files it holds, an older lock file
    /// included. It returns the sentences that say why phase kept its run
    /// record, which is empty when phase removed it. The workspace's
    /// volumes stay; [`Runs::delete_volumes`] deletes them. The lock file
    /// of [`Runs::lock`] lies outside the run directory and stays, so a
    /// caller that holds the lock still holds it afterwards.
    ///
    /// # Errors
    ///
    /// Returns the docker errors, [`Error::Unwritable`] when the directory
    /// cannot be deleted, and [`Error::Phase`] for a failure of phase and
    /// while docker may still be creating a container of the workspace. The
    /// run files stay then.
    pub fn forget(
        &self,
        name: &WorkspaceName,
        id: Option<&WorkspaceId>,
    ) -> Result<Vec<String>, Error> {
        let held = match id {
            Some(id) => match self.forget_id(id, None)? {
                Forgotten::Held(held) => held,
                Forgotten::Creating(unit) => return Err(Error::still_creating(&unit)),
                Forgotten::Done { .. } => Vec::new(),
            },
            None => Vec::new(),
        };
        let dir = self.workspace_dir(name);
        match fs::remove_dir_all(&dir) {
            Ok(()) => Ok(held),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(held),
            Err(source) => Err(Error::Unwritable { path: dir, source }),
        }
    }

    /// Stops what phase's run record of the workspace id `id` names and
    /// phase no longer supervises, with phase's sweep, which removes the
    /// record's containers, networks and run volumes and then the record.
    /// It then deletes `volumes`, which [`Runs::archived_volumes`] returned
    /// for the id, and no other. It deletes the id's logs last, so a failure
    /// before that leaves them, and a later listing finds the id again.
    /// When phase keeps the record, because it cannot stop an item, such
    /// as a process whose start time it may not read, or because docker may
    /// still be creating a container that it names, the volumes and the
    /// logs stay too.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Phase`] for a failure of phase, the docker errors,
    /// and [`Error::Unwritable`] when the logs cannot be deleted.
    pub(crate) fn forget_id(
        &self,
        id: &WorkspaceId,
        volumes: Option<Volumes>,
    ) -> Result<Forgotten, Error> {
        let swept = self
            .phase
            .sweep(id, false)
            .map_err(|error| self.phase_error(id, error))?;
        // This comes before every other check, so no volume goes while docker
        // may still be creating a container that mounts it.
        if let Some(item) = swept
            .items
            .iter()
            .find(|item| item.outcome == phase::SweepOutcome::Creating)
        {
            return Ok(Forgotten::Creating(item.app.to_string()));
        }
        if self.phase.run_record(id).exists() {
            let mut held: Vec<String> = swept
                .items
                .iter()
                .filter_map(|item| {
                    let what = format!("the process {} of {}", item.process, item.app);
                    match item.outcome {
                        phase::SweepOutcome::Unknown => Some(format!(
                            "phase cannot tell whether {what} is the one it started"
                        )),
                        phase::SweepOutcome::Unstoppable => {
                            Some(format!("{what} was still there after phase killed it"))
                        }
                        phase::SweepOutcome::Stopped
                        | phase::SweepOutcome::WouldStop
                        | phase::SweepOutcome::Gone
                        | phase::SweepOutcome::PidReused
                        | phase::SweepOutcome::Kept
                        | phase::SweepOutcome::Creating => None,
                        _ => None,
                    }
                })
                .collect();
            if held.is_empty() {
                held.push("phase could not stop a process that it names".to_owned());
            }
            return Ok(Forgotten::Held(held));
        }
        let names = volumes.as_ref().map(Volumes::names).unwrap_or_default();
        if let Some(volumes) = volumes {
            self.delete_volumes(volumes)?;
        }
        let logs = self.logs_dir(id);
        match fs::remove_dir_all(&logs) {
            Ok(()) => Ok(Forgotten::Done { volumes: names }),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                Ok(Forgotten::Done { volumes: names })
            }
            Err(source) => Err(Error::Unwritable { path: logs, source }),
        }
    }

    /// Returns the directory of phase's logs of the workspace id `id`.
    fn logs_dir(&self, id: &WorkspaceId) -> PathBuf {
        self.phase.state_dir().join("logs").join(id.as_str())
    }

    /// Returns the paths of phase's run record and logs of the workspace
    /// id `id`, those that exist.
    pub(crate) fn phase_paths(&self, id: &WorkspaceId) -> Vec<PathBuf> {
        [self.phase.run_record(id), self.logs_dir(id)]
            .into_iter()
            .filter(|path| fs::symlink_metadata(path).is_ok())
            .collect()
    }

    /// Returns each directory of run files, `<runs>/<name>`, whose name is
    /// a workspace's name and that holds more than an older lock file, in
    /// name order. An mxv that locked `<runs>/<name>/.lock`, before the
    /// lock moved to `<state>/locks`, left that file, which holds nothing,
    /// in the run directory of a name that has no workspace, such as one
    /// it archived, so a directory with only that file is left out.
    ///
    /// # Errors
    ///
    /// Returns [`Error::StateUnreadable`] when a directory cannot be read.
    pub(crate) fn run_dirs(&self) -> Result<Vec<(WorkspaceName, PathBuf)>, Error> {
        let mut found = Vec::new();
        for entry in store::entries(&self.dir)? {
            let Ok(name) = entry.name.parse::<WorkspaceName>() else {
                continue;
            };
            if !entry.dir {
                continue;
            }
            let more = store::entries(&entry.path)?
                .iter()
                .any(|file| file.name != super::LEGACY_LOCK_FILE);
            if more {
                found.push((name, entry.path));
            }
        }
        Ok(found)
    }

    /// Returns each workspace id that phase keeps a run record or logs of,
    /// in id order.
    ///
    /// # Errors
    ///
    /// Returns [`Error::StateUnreadable`] when a directory cannot be read.
    pub(crate) fn phase_ids(&self) -> Result<Vec<WorkspaceId>, Error> {
        let state = self.phase.state_dir();
        let records = store::entries(&state.join("runs"))?
            .into_iter()
            .filter_map(|entry| entry.name.strip_suffix(".json").map(str::to_owned));
        let logs = store::entries(&state.join("logs"))?
            .into_iter()
            .map(|entry| entry.name);
        let ids: BTreeSet<WorkspaceId> = records
            .chain(logs)
            .filter_map(|text| WorkspaceId::try_from(text).ok())
            .collect();
        Ok(ids.into_iter().collect())
    }
}
