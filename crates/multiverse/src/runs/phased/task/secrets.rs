//! The secrets of a prepared task: which of them no person approved for that
//! task, and their values, which mxv holds only in memory.

use phase::{SecretRead, WorkspaceId};

use super::PreparedTask;
use crate::error::Error;
use crate::manifest::Manifest;
use crate::phase_plan::Unrunnable;
use crate::phase_plan::secrets::{
    Allowed, HostReader, Resolved, SecretFailure, SecretProblem, SecretValues, TaskConsumer,
    TaskSecrets, UnitSecrets, Unlock, of_task,
};
use crate::record::Workspace;
use crate::runs::phased::SecretAsk;
use crate::runs::phased::build::unreadable;
use crate::runs::phased::grants::{Granted, Holding};
use crate::runs::{BeforeBuilds, ProcessNote, Runs, WorkspaceLock};

/// A task whose secrets cannot be planned, and why.
type RefusedTask = (TaskConsumer, Unrunnable);

/// The secrets that a prepared task receives.
pub(super) enum ReceivedSecrets {
    /// The task lists some, and nothing read them yet.
    Unread {
        /// The secrets.
        unit: Box<UnitSecrets>,
        /// The task.
        task: Box<TaskSecrets>,
    },
    /// The values were read, or the task lists no secret.
    Read {
        /// The values, which are none for a task that lists no secret.
        values: SecretValues,
        /// What the values were read for, or `None` for such a task.
        read: Option<Box<ReadFor>>,
    },
}

/// The approvals that the values of a task were read under.
pub(super) struct ReadFor {
    /// The secrets.
    unit: Box<UnitSecrets>,
    /// The repository or the workspace whose grant holds the approvals.
    holding: Holding,
    /// The reads that a person had approved.
    reads: Vec<SecretRead>,
}

impl ReceivedSecrets {
    /// Returns the secrets of a task that lists none.
    pub(super) const fn none() -> Self {
        Self::Read {
            values: SecretValues::none(),
            read: None,
        }
    }

    /// Returns the secrets `unit` that `task` lists.
    pub(super) fn unread(unit: UnitSecrets, task: &TaskSecrets) -> Self {
        Self::Unread {
            unit: Box::new(unit),
            task: Box::new(task.clone()),
        }
    }

    /// Returns the values, or `None` when nothing read them.
    pub(super) const fn values(&self) -> Option<&SecretValues> {
        match self {
            Self::Unread { .. } => None,
            Self::Read { values, .. } => Some(values),
        }
    }

    /// Compares the grant with the approvals that the values were read under, and
    /// returns the failure of the task when one of them is gone or the grant
    /// cannot be read. It is `None` only while each approval holds. It writes
    /// nothing. An approval that came since changes
    /// nothing, because its value was not read.
    pub(super) fn withdrawn(&self, runs: &Runs) -> Option<Box<SecretFailure>> {
        let Self::Read {
            read: Some(read), ..
        } = self
        else {
            return None;
        };
        let ReadFor {
            unit,
            holding,
            reads,
        } = &**read;
        if reads.is_empty() {
            return None;
        }
        let failure = match Granted::new(runs).missing(holding, reads.clone()) {
            Ok(missing) => {
                let missing = missing?;
                unit.withdrawn(
                    missing.reads(),
                    unit.asked(&missing),
                    SecretProblem::NotGranted,
                )
            }
            Err(error) => {
                let reason = unreadable(&error);
                unit.withdrawn(reads, Vec::new(), SecretProblem::Unavailable { reason })
            }
        };
        Some(Box::new(failure))
    }
}

impl Runs {
    /// Returns the secrets that `tasks` of `workspace` read and that no person
    /// approved for them, one ask for each task that lacks an approval, of the
    /// repository that the task belongs to, and each task whose secrets cannot be planned, with the reason. `manifest` is the
    /// workspace's, and `id` its stable id. It writes nothing and reads no
    /// secret.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Phase`] when a task lists a secret and the secret grant
    /// file of its repository cannot be read.
    pub fn task_secret_granting(
        &self,
        id: &WorkspaceId,
        workspace: &Workspace,
        manifest: &Manifest,
        tasks: &[TaskSecrets],
    ) -> Result<(Vec<SecretAsk>, Vec<RefusedTask>), Error> {
        let (mut asks, mut refused) = (Vec::new(), Vec::new());
        if tasks.is_empty() {
            return Ok((asks, refused));
        }
        let inputs = self.inputs(workspace, id, manifest);
        let mut granted = Granted::new(self);
        for task in tasks {
            let unit = match of_task(&inputs, task) {
                Ok(unit) => unit,
                Err(unrunnable) => {
                    refused.push((task.consumer().clone(), unrunnable));
                    continue;
                }
            };
            let holding = Holding::of_task(workspace, id, task);
            let missing = granted
                .missing(&holding, unit.reads())
                .map_err(|error| self.phase_error(id, error))?;
            if let Some(missing) = missing {
                asks.push(SecretAsk::of(holding, &unit, missing));
            }
        }
        Ok((asks, refused))
    }

    /// Compares the secrets of `task`, which [`Runs::prepare_task`] prepared,
    /// with what a person approved, and then reads their values for
    /// [`PreparedTask::run`]. The caller holds the lock of `workspace`, whose
    /// manifest is `manifest`, and has started nothing. It calls `tell` first
    /// when it reads 1Password, whose unlock may take what
    /// [`Runs::with_unlock_wait`] gives.
    ///
    /// It returns a warning for each optional secret that stays unset, or the
    /// failure of a required one that no person approved or that cannot be read.
    /// Without an approval of a required secret it reads nothing. A task whose
    /// secrets this did not read does not start.
    ///
    /// # Errors
    ///
    /// Returns [`Error::WrongLock`] when `lock` is not the lock of `workspace`.
    pub fn read_task_secrets(
        &self,
        lock: &WorkspaceLock,
        workspace: &Workspace,
        manifest: &Manifest,
        task: &mut PreparedTask<'_>,
        tell: &mut dyn FnMut(&BeforeBuilds<'_>),
    ) -> Result<Result<Vec<ProcessNote>, Box<SecretFailure>>, Error> {
        lock.check(&workspace.name)?;
        let ReceivedSecrets::Unread {
            unit,
            task: declared,
        } = &task.secrets
        else {
            return Ok(Ok(Vec::new()));
        };
        let holding = Holding::of_task(workspace, &task.id, declared);
        let granted = match self.granted_to(&holding, unit, manifest) {
            Ok(granted) => granted,
            Err(failure) => return Ok(Err(failure)),
        };
        let allowed = Allowed {
            granted,
            ..Allowed::default()
        };
        let unlock = Unlock::new(self.unlock_wait);
        if unit.asks_one_password(&allowed)
            && let Some(wait) = unlock.wait()
        {
            let name = unit.consumer().to_string();
            tell(&BeforeBuilds::Unlocking {
                units: &[&name],
                wait,
            });
        }
        let stores = self.stores.resolvers(&self.caller);
        let resolvers: Vec<&dyn starmap_resolve::Resolver> =
            stores.iter().map(AsRef::as_ref).collect();
        let host = HostReader::new(&self.caller);
        match unit.resolve(&task.id, &resolvers, &host, &allowed, &unlock, manifest) {
            Resolved::Ready {
                values: found,
                notes,
            } => {
                let mut values = SecretValues::none();
                values.insert(task.app.clone(), found);
                let unread = std::mem::replace(&mut task.secrets, ReceivedSecrets::none());
                let read = match unread {
                    ReceivedSecrets::Unread { unit, .. } => Some(Box::new(ReadFor {
                        unit,
                        holding,
                        reads: allowed.granted,
                    })),
                    ReceivedSecrets::Read { read, .. } => read,
                };
                task.secrets = ReceivedSecrets::Read { values, read };
                Ok(Ok(notes))
            }
            Resolved::Failed(failure) => Ok(Err(Box::new(failure))),
        }
    }

    /// Returns the reads of `unit`, the secrets of a task, that a person approved
    /// in `holding`, or the failure of a required one without an approval.
    fn granted_to(
        &self,
        holding: &Holding,
        unit: &UnitSecrets,
        manifest: &Manifest,
    ) -> Result<Vec<SecretRead>, Box<SecretFailure>> {
        let mut reads = unit.reads();
        let missing = match Granted::new(self).missing(holding, reads.clone()) {
            Ok(missing) => missing,
            Err(error) => {
                return unit
                    .unreadable(&unreadable(&error), manifest)
                    .map_or_else(|| Ok(Vec::new()), |failure| Err(Box::new(failure)));
            }
        };
        if let Some(missing) = missing {
            if let Some(failure) = unit.not_granted(&unit.asked(&missing), manifest) {
                return Err(Box::new(failure));
            }
            reads.retain(|read| !missing.reads().contains(read));
        }
        Ok(reads)
    }
}

#[cfg(test)]
mod tests;
