//! The port that a process listens on, and which process holds it.

use crate::engine::host::{Holder, HostRunner};
use crate::engine::run::Op;
use crate::error::PhaseError;
use crate::plan::{AppPlan, ProcessPlan};
use crate::record::run::Listen;
use crate::report::{Note, StartProblem};

impl Op<'_, '_> {
    /// Returns the start problem of a port that something already holds
    /// before `process` launches, or `None` when it is free or phase cannot
    /// tell, which it adds to `notes`.
    pub(super) fn port_before_launch(
        &self,
        process: &ProcessPlan,
        listen: &Listen,
        notes: &mut Vec<Note>,
    ) -> Option<StartProblem> {
        // No process group is 0, so any holder is another process.
        match port_holder(self.engine.host, 0, listen.port, LookupFailed::Bind) {
            PortHolder::Free => None,
            PortHolder::Group(pid) | PortHolder::Other(pid) => Some(StartProblem::port_taken(
                listen.name.clone(),
                pid.into_iter().collect(),
            )),
            PortHolder::Unknown(error) => {
                notes.push(listener_unknown(process, listen, &error));
                None
            }
        }
    }
}

/// Returns the port that `process` of `app` listens on, or `None`.
pub(super) fn listen(app: &AppPlan, process: &ProcessPlan) -> Option<Listen> {
    let name = process.port.as_ref()?;
    let port = app.ports.get(name)?;
    Some(Listen {
        name: name.clone(),
        port: port.get(),
    })
}

/// The reason of the note on a port whose holder phase may not read.
pub(super) const UNREADABLE_HOLDER: &str = "a process that phase may not read holds the port";

/// What phase can tell of the process that holds a port.
#[derive(Debug)]
pub(super) enum PortHolder {
    /// Nothing listens on the port.
    Free,
    /// A member of the process group, or a process that descends from its
    /// leader, with its pid when it is not a member.
    Group(Option<u32>),
    /// Another process, with its pid when phase may read it.
    Other(Option<u32>),
    /// Phase cannot tell, for this reason.
    Unknown(PhaseError),
}

/// What [`port_holder`] does when the listener lookup fails.
#[derive(Clone, Copy, Debug)]
pub(super) enum LookupFailed {
    /// A bind and a connect stand in for the lookup, as before a launch,
    /// where a port in use must block the start.
    Bind,
    /// The holder is unknown, with the lookup's error as the reason, as
    /// after readiness and after a stop, where only a note follows.
    Report,
}

/// Returns what holds `port`, as seen from the process group `group`. The
/// listener lookup cannot tell a port that nothing holds from one that a
/// process phase may not read holds, so a bind and a connect decide
/// between them. When the lookup fails, `failed` says whether they stand
/// in for it.
pub(super) fn port_holder(
    host: &dyn HostRunner,
    group: u32,
    port: u16,
    failed: LookupFailed,
) -> PortHolder {
    let failed = match host.listener(group, port) {
        Ok(Some(Holder::Group)) => return PortHolder::Group(None),
        Ok(Some(Holder::Descendant(pid))) => return PortHolder::Group(Some(pid)),
        Ok(Some(Holder::Other(Some(pid)))) => return PortHolder::Other(Some(pid)),
        Ok(Some(Holder::Other(None)) | None) => None,
        Err(error) => match failed {
            LookupFailed::Bind => Some(error),
            LookupFailed::Report => return PortHolder::Unknown(error),
        },
    };
    match (host.port_in_use(port), failed) {
        (Ok(true), _) => PortHolder::Other(None),
        (Ok(false), None) => PortHolder::Free,
        (Ok(false), Some(error)) | (Err(error), _) => PortHolder::Unknown(error),
    }
}

/// Returns the note that phase could not find the listener of `listen`.
pub(super) fn listener_unknown(process: &ProcessPlan, listen: &Listen, error: &PhaseError) -> Note {
    Note::listener_unknown(process.name.clone(), listen.name.clone(), error.to_string())
}
