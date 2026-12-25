//! The secrets of a prepared task: which of them no person approved for that
//! task, and their values, which mxv holds only in memory.

use std::collections::BTreeMap;

use phase::{GrantScope, SecretGrants, SecretRead, SecretRequest, WorkspaceId};

use super::PreparedTask;
use crate::error::Error;
use crate::manifest::Manifest;
use crate::phase_plan::Unrunnable;
use crate::phase_plan::secrets::{
    Allowed, HostReader, Resolved, SecretFailure, SecretProblem, SecretValues, TaskConsumer,
    TaskSecrets, UnitSecrets, Unlock, of_task,
};
use crate::record::Workspace;
use crate::runs::phased::{SecretAsk, grant_scope};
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
    /// The task.
    task: Box<TaskSecrets>,
    /// The repositories whose grant holds the approvals.
    scope: GrantScope,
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
            task,
            scope,
            reads,
        } = &**read;
        if reads.is_empty() {
            return None;
        }
        let failure = match runs.phase.secrets_granted(scope) {
            Ok(granted) => {
                let granted = granted.unwrap_or_default();
                let missing = missing(reads.clone(), task, scope, &granted)?;
                unit.withdrawn(
                    missing.reads(),
                    unit.asked(&missing),
                    SecretProblem::NotGranted,
                )
            }
            Err(error) => {
                let reason = format!("the secret grant file cannot be read: {error}");
                unit.withdrawn(reads, Vec::new(), SecretProblem::Unavailable { reason })
            }
        };
        Some(Box::new(failure))
    }
}

/// Returns those of `reads`, of `task`, that `granted`, the grants of `scope`,
/// does not cover, or `None` when it covers them all.
fn missing(
    reads: Vec<SecretRead>,
    task: &TaskSecrets,
    scope: &GrantScope,
    granted: &SecretGrants,
) -> Option<SecretRequest> {
    let entry = task.consumer().entry();
    let request = SecretRequest::new(reads, scope.entry_place(task.place.clone()));
    let requested = BTreeMap::from([(entry.clone(), request)]);
    granted.missing(&requested).remove(entry)
}

impl Runs {
    /// Returns the secrets that `tasks` of `workspace` read and that no person
    /// approved for them, one ask for each task that lacks an approval, and each
    /// task whose secrets cannot be planned, with the reason. `manifest` is the
    /// workspace's, and `id` its stable id. It writes nothing and reads no
    /// secret.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Phase`] when a task lists a secret and the secret grant
    /// file cannot be read.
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
        let (scope, repository) = grant_scope(workspace, id);
        let granted = self
            .phase
            .secrets_granted(&scope)
            .map_err(|error| self.phase_error(id, error))?
            .unwrap_or_default();
        for task in tasks {
            let unit = match of_task(&inputs, task) {
                Ok(unit) => unit,
                Err(unrunnable) => {
                    refused.push((task.consumer().clone(), unrunnable));
                    continue;
                }
            };
            if let Some(missing) = missing(unit.reads(), task, &scope, &granted) {
                let secrets = unit.asked(&missing);
                let reads = BTreeMap::from([(task.consumer().entry().clone(), missing)]);
                asks.push(SecretAsk::new(
                    scope.clone(),
                    repository.clone(),
                    reads,
                    secrets,
                ));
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
        let granted = match self.granted_to(workspace, &task.id, unit, declared, manifest) {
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
                let (scope, _) = grant_scope(workspace, &task.id);
                let unread = std::mem::replace(&mut task.secrets, ReceivedSecrets::none());
                let read = match unread {
                    ReceivedSecrets::Unread { unit, task } => Some(Box::new(ReadFor {
                        unit,
                        task,
                        scope,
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

    /// Returns the reads of `unit`, the secrets of `task`, that a person approved, or the failure of a required one without an approval.
    fn granted_to(
        &self,
        workspace: &Workspace,
        id: &WorkspaceId,
        unit: &UnitSecrets,
        task: &TaskSecrets,
        manifest: &Manifest,
    ) -> Result<Vec<SecretRead>, Box<SecretFailure>> {
        let (scope, _) = grant_scope(workspace, id);
        let granted = match self.phase.secrets_granted(&scope) {
            Ok(granted) => granted.unwrap_or_default(),
            Err(error) => {
                let reason = format!("the secret grant file cannot be read: {error}");
                return unit
                    .unreadable(&reason, manifest)
                    .map_or_else(|| Ok(Vec::new()), |failure| Err(Box::new(failure)));
            }
        };
        let mut reads = unit.reads();
        if let Some(missing) = missing(unit.reads(), task, &scope, &granted) {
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
