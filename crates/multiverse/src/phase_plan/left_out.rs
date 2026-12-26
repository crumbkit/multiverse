//! Which backends a plan leaves out: those that this machine cannot start,
//! such as one whose program is not on `PATH`, when the command needs none
//! of their services. The [`processes`] module says which host processes the
//! plan of a task leaves out.
//!
//! The backends are left out of the plan's apps alone. The ports and the
//! variables of a task still come from the whole manifest, so a service that
//! is left out keeps its port and its URL.

use std::borrow::Cow;
use std::collections::BTreeSet;

use super::services::backend_app;
use super::{Inputs, Unrunnable, UnrunnableKind};
use crate::manifest::Manifest;
use crate::service::Backend;

pub(super) mod processes;
#[cfg(test)]
mod tests;

/// A backend that a plan leaves out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LeftOut {
    /// The backend.
    pub(crate) backend: Backend,
    /// Why this machine cannot start it.
    pub(crate) why: Unrunnable,
}

impl LeftOut {
    /// Returns the sentence of the warning about it, without the full stop.
    pub(crate) fn message(&self) -> String {
        format!(
            "{} is left out, because this machine cannot start it: {}",
            self.backend.app(),
            self.why.message
        )
    }
}

impl UnrunnableKind {
    /// Reports whether the problem is that this machine cannot start one of
    /// the workspace's services, such as when its program is missing or its
    /// data directory cannot be read. A command that needs no such service
    /// still works. Any other problem means that the manifest or mxv is
    /// wrong.
    #[must_use]
    pub const fn is_of_a_service(&self) -> bool {
        match self {
            Self::HostBinary { .. }
            | Self::ClusterVersion
            | Self::ClusterUnreadable
            | Self::ExtensionMissing
            | Self::MysqlSocketPath
            | Self::MysqlDataUnreadable => true,
            Self::Plan
            | Self::ProvidedUnknown(_)
            | Self::ProvidedUnassigned(_)
            | Self::StarmapInvalid { .. }
            | Self::TaskSecret { .. }
            | Self::Check(_) => false,
        }
    }
}

/// Returns the backends of `inputs.manifest` that this machine cannot start,
/// in order, none of which is in `needed`.
///
/// # Errors
///
/// Returns the first refusal of a backend in `needed`, and the first one of
/// any backend that [`UnrunnableKind::is_of_a_service`] does not cover.
pub(super) fn left_out(
    inputs: &Inputs<'_>,
    needed: &BTreeSet<Backend>,
) -> Result<Vec<LeftOut>, Unrunnable> {
    let mut left = Vec::new();
    for backend in inputs.manifest.backends() {
        match backend_app(inputs, backend) {
            Ok(_) => {}
            Err(why) if why.kind.is_of_a_service() && !needed.contains(&backend) => {
                left.push(LeftOut { backend, why });
            }
            Err(why) => return Err(why),
        }
    }
    Ok(left)
}

/// Returns `manifest` without the services of the backends in `left`.
pub(super) fn narrowed<'a>(manifest: &'a Manifest, left: &[LeftOut]) -> Cow<'a, Manifest> {
    if left.is_empty() {
        return Cow::Borrowed(manifest);
    }
    let backends = left.iter().map(|left| left.backend).collect();
    Cow::Owned(manifest.without_backends(&backends))
}
