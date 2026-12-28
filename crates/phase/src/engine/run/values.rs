//! Compares the values that a running host process started with.
//!
//! The plan of a process names the variables whose values phase compares,
//! and [`EnvironmentSource::resolve_compared`] gives them without reading a
//! secret. Each launch records the keyed digest of those values, and never
//! of the environment that the process receives, which holds its secrets.
//! phase takes the digest from the same source at a launch and at a later
//! `up`, so an unchanged value gives an unchanged digest.
//!
//! [`EnvironmentSource::resolve_compared`]: crate::EnvironmentSource::resolve_compared

use crate::engine::run::Op;
use crate::env::DigestKey;
use crate::env::digest::load_key;
use crate::env::digest_values;
use crate::error::PhaseError;
use crate::plan::{AppPlan, ProcessKind, ProcessPlan};
use crate::record::run::ValuesDigest;
use crate::report::Note;

impl Op<'_, '_> {
    /// Returns the note that `up` restarts the running `process` of `app`
    /// for its values, or `None` when they are the ones that `recorded`
    /// digests or phase compares none. An entry that records no digest, as
    /// one that an older phase wrote, restarts the process once.
    ///
    /// phase first finds out whether it can compare the values at all, so a
    /// process whose environment cannot write one is left alone at every
    /// `up` and not taken for one that lacks a digest.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Op::launch_values`].
    pub(super) fn value_drift(
        &self,
        app: &AppPlan,
        process: &ProcessPlan,
        recorded: Option<&ValuesDigest>,
    ) -> Result<Option<Note>, PhaseError> {
        let Some(recorded) = recorded else {
            // Nothing is compared with this digest, so it needs no key file.
            let comparable = self.values_under(app, process, || Ok(DigestKey::unkept()))?;
            return Ok(comparable.map(|_| Note::values_unrecorded(&app.name, process.name.clone())));
        };
        let current = self.launch_values(app, process)?;
        Ok(current
            .filter(|current| current != recorded)
            .map(|_| Note::value_changed(&app.name, process.name.clone())))
    }

    /// Returns the digest of the compared values that a launch of `process`
    /// of `app` starts it with now, which its entry records as `values`, or
    /// `None` when phase compares no value of it: its plan names none, it is
    /// a oneshot, or its environment cannot write a value.
    ///
    /// # Errors
    ///
    /// Returns [`PhaseError::ProcessUnstartable`], which names the variable,
    /// when the source cannot resolve the values or the environment fails to
    /// write one, and [`PhaseError::StateUnwritable`] when phase cannot
    /// create or use the key file. No error holds a value.
    pub(super) fn launch_values(
        &self,
        app: &AppPlan,
        process: &ProcessPlan,
    ) -> Result<Option<ValuesDigest>, PhaseError> {
        self.values_under(app, process, || load_key(self.engine.settings.state_dir))
    }

    /// Does what [`Op::launch_values`] does under the key that `key`
    /// returns, which it asks for only when `process` compares a value.
    fn values_under(
        &self,
        app: &AppPlan,
        process: &ProcessPlan,
        key: impl FnOnce() -> Result<DigestKey, PhaseError>,
    ) -> Result<Option<ValuesDigest>, PhaseError> {
        if process.compared.is_empty() || process.kind != ProcessKind::LongRunning {
            return Ok(None);
        }
        let unstartable = |reason: String| PhaseError::ProcessUnstartable {
            app: app.name.clone(),
            process: process.name.clone(),
            reason,
        };
        let environment = self
            .env
            .resolve_compared(&app.name, &process.name, self.deadlines.ready)
            .map_err(|error| unstartable(error.to_string()))?;
        let digest =
            digest_values(environment.as_ref(), &process.compared, &key()?).map_err(unstartable)?;
        Ok(digest.as_ref().map(ValuesDigest::from))
    }
}
