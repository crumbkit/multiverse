//! The sentences that refuse a bind, and the failure that lists the refused
//! binds.

use std::path::Path;

use starmap::Name;
use starmap_resolve::ProviderError;

use super::LISTEN;
use super::target::Target;
use crate::phase_plan::{
    BindTarget, ProvidedBind, RefusedBind, RefusedBinds, Unrunnable, UnrunnableKind,
};
use crate::printable::in_quotes;

/// A bind that names no port of the workspace: what it names and what is
/// wrong.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Unknown {
    /// What the bind names.
    pub(crate) target: BindTarget,
    /// What is wrong, in a clause.
    pub(crate) reason: String,
}

impl Unknown {
    /// Returns the provider error that states the problem.
    pub(super) fn error(&self) -> ProviderError {
        ProviderError::new(self.reason.clone())
    }

    /// Returns how a refusal names what the bind asks for: the need, or
    /// the port of the unit. A bind that names no unit is phrased as the
    /// listen port of an empty unit name, as it was before the target was
    /// typed.
    fn phrase(&self) -> String {
        match &self.target {
            BindTarget::Need(need) => format!("the need {}", in_quotes(&need.name)),
            BindTarget::Unit { app, port, .. } => port_phrase(app, port),
            BindTarget::Deployed { .. } | BindTarget::Unread => port_phrase("", LISTEN),
        }
    }
}

/// Returns how a refusal names the port `port` of `app`: `the listen port
/// of` a unit when the bind names no port, and `the port` otherwise.
pub(super) fn port_phrase(app: &str, port: &str) -> String {
    if port == LISTEN {
        format!("the listen port of {}", in_quotes(app))
    } else {
        format!("the port {} of {}", in_quotes(port), in_quotes(app))
    }
}

/// Returns the failure of the required variable `variable` of the starmap
/// file `file` of `name`, whose bind names `found`, a unit and port of the
/// manifest that the workspace holds no host port for yet, as `reason`
/// says.
pub(super) fn unassigned(
    name: &str,
    file: &Path,
    variable: &Name,
    found: Target,
    reason: &str,
) -> Unrunnable {
    Unrunnable {
        message: format!(
            "the starmap file {} of `{name}` binds {} to {}, and {reason}",
            crate::printable::path_in_quotes(file),
            variable.as_str(),
            port_phrase(&found.app, &found.shown),
        ),
        kind: UnrunnableKind::ProvidedUnassigned(Box::new(ProvidedBind {
            variable: variable.as_str().to_owned(),
            app: found.app,
            port: found.shown,
        })),
        unit: Some(name.to_owned()),
    }
}

/// Returns the refused bind of the variable `variable` of the starmap file
/// `file` of `name`, which `unknown` describes.
pub(super) fn refused_bind(
    name: &str,
    file: &Path,
    variable: &Name,
    unknown: Unknown,
) -> RefusedBind {
    RefusedBind {
        message: format!(
            "the starmap file {} of `{name}` binds {} to {}, and {}",
            crate::printable::path_in_quotes(file),
            variable.as_str(),
            unknown.phrase(),
            unknown.reason
        ),
        unit: name.to_owned(),
        variable: variable.as_str().to_owned(),
        target: unknown.target,
        reason: unknown.reason,
    }
}

/// Returns the one failure that lists every bind of `binds`, or `None`
/// when `binds` is empty. Its unit is the first bind's process. Its
/// message is the first bind's sentence when it lists one bind, and says
/// how many it lists otherwise.
pub(in crate::phase_plan) fn refusal(binds: Vec<RefusedBind>) -> Option<Unrunnable> {
    let binds = RefusedBinds::sorted(binds)?;
    let first = binds.first();
    let message = if binds.len() == 1 {
        first.message.clone()
    } else {
        format!(
            "{} provided variables of the workspace's starmap files bind units or ports that the workspace does not have",
            binds.len()
        )
    };
    Some(Unrunnable {
        unit: Some(first.unit.clone()),
        message,
        kind: UnrunnableKind::ProvidedUnknown(Box::new(binds)),
    })
}
