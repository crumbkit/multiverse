//! The services of a prepared task: which of their apps a start would act
//! on, which are stopped, and which the plan leaves out because this machine
//! cannot start them.

use std::collections::BTreeSet;

use phase::{AppName, Pending, PendingWhy};

use super::PreparedTask;
use crate::error::Error;
use crate::manifest::Manifest;
use crate::phase_plan::{self, Built, LeftOut, Unrunnable};
#[cfg(doc)]
use crate::runs::ProcessNote;
use crate::service::{Backend, POSTGRES_APP};

/// The services whose variables a task receives.
pub(super) struct ReceivedServices {
    /// The apps of the manifest's services in the plan when the task
    /// receives the variables of at least one service, and none otherwise.
    apps: Vec<AppName>,
    /// The backends of the services that the task receives.
    backends: Vec<AppName>,
    /// One sentence for each backend of those services that the plan leaves
    /// out and that does not run.
    left_out: Vec<String>,
}

impl ReceivedServices {
    /// Returns the services of a task that receives those of `backends`, of
    /// `manifest`, planned in `built`. `left` are the backends that the plan
    /// leaves out and that do not run.
    ///
    /// # Errors
    ///
    /// Returns [`Unrunnable`] when an app's name is not one phase accepts,
    /// which never happens for mxv's own names.
    pub(super) fn of(
        manifest: &Manifest,
        backends: &BTreeSet<Backend>,
        built: &Built,
        left: impl Iterator<Item = LeftOut>,
    ) -> Result<Self, Unrunnable> {
        let apps = if backends.is_empty() {
            Vec::new()
        } else {
            phase_plan::service_app_names(manifest)?
        };
        Ok(Self {
            apps: apps
                .into_iter()
                .filter(|app| built.plan.app(app).is_some())
                .collect(),
            backends: backends
                .iter()
                .map(|backend| phase_plan::app_name(backend.app()))
                .collect::<Result<_, _>>()?,
            left_out: left
                .filter(|left| backends.contains(&left.backend))
                .map(|left| left.message())
                .collect(),
        })
    }
}

impl PreparedTask<'_> {
    /// Returns what [`Runs::up`](crate::Runs::up) would start or restart of
    /// the services before the task can use them, in start order, and nothing
    /// when it would change nothing or the task receives no service's
    /// variables. The provisioning needs every backend of the workspace, so a
    /// task that receives one service waits for all of them, but for a backend
    /// that the plan leaves out. It reads phase's run record and the process
    /// table, and starts nothing.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Busy`] when another command holds phase's lock, and
    /// [`Error::Phase`] for another failure of phase.
    pub fn pending(&self) -> Result<Vec<Pending>, Error> {
        if self.services.apps.is_empty() {
            return Ok(Vec::new());
        }
        self.runs
            .phase
            .pending(
                &self.built.plan,
                &self.services.apps,
                &self.built.environment,
            )
            .map_err(|error| self.runs.phase_error(&self.id, error))
    }

    /// Returns the sentences of a [`ProcessNote::ExtensionOutdated`] for each
    /// extension of the host's PostgreSQL that has a known fault, when the
    /// start of `pending`, from [`PreparedTask::pending`], starts or restarts
    /// that server. A server that runs, or that another command is starting,
    /// gives none.
    #[must_use]
    pub fn outdated_extensions(&self, pending: &[Pending]) -> Vec<String> {
        let starts = pending
            .iter()
            .any(|pending| pending.app.as_str() == POSTGRES_APP && pending.why != PendingWhy::Wait);
        let notes = self.built.extension_notes.iter().filter(|_| starts);
        notes.map(|note| note.message().to_owned()).collect()
    }

    /// Returns the backends that are not running among those of the services
    /// whose variables the task receives, in start order, for a caller that
    /// names them and starts nothing. It leaves out a backend that runs from
    /// older settings.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`PreparedTask::pending`].
    pub fn stopped(&self) -> Result<Vec<AppName>, Error> {
        Ok(self
            .pending()?
            .into_iter()
            .filter(|pending| pending.why == PendingWhy::Start)
            .map(|pending| pending.app)
            .filter(|app| self.services.backends.contains(app))
            .collect())
    }

    /// Returns the backends of the services whose variables the task
    /// receives, in start order.
    #[must_use]
    pub fn backends(&self) -> &[AppName] {
        &self.services.backends
    }

    /// Returns one sentence for each backend of the services whose variables
    /// the task receives that this machine cannot start and that does not
    /// run, such as one whose program is not on `PATH`. It names the backend
    /// and why. Only a task from [`TaskStart::without_starting_services`] has
    /// any, because [`Runs::prepare_task`] refuses another one.
    ///
    /// [`TaskStart::without_starting_services`]: crate::TaskStart::without_starting_services
    /// [`Runs::prepare_task`]: crate::Runs::prepare_task
    #[must_use]
    pub fn left_out(&self) -> &[String] {
        &self.services.left_out
    }
}
