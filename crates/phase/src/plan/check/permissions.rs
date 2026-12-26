//! The rules for an app's permissions, and what is wrong with permissions
//! that break one.

use std::fmt;
use std::path::{Component, Path, PathBuf};

use super::apps::write_paths;
use crate::name::{AppName, PortName, ProcessName};
use crate::plan::{AppPlan, RunnerKind};
use crate::printable::in_quotes;
use crate::source::Source;

/// What is wrong with an app's permissions.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum PermissionProblem {
    /// `connect` names a host that is not an app of the plan. phase reaches
    /// external hosts only through an allowlist proxy, which is not built
    /// yet, so a sandboxed app may connect only to apps it depends on.
    ExternalHost(String),
    /// `connect` names an app of the plan that the app does not depend on.
    /// A sandboxed app may connect only to the ports of the apps its
    /// `connect` names, and each of those must be an app it depends on.
    NotADependency(AppName),
    /// A process listens on a port that the app's `listen` does not name,
    /// so the sandbox would refuse it.
    #[non_exhaustive]
    ListenNotGranted {
        /// The process.
        process: ProcessName,
        /// The port.
        port: PortName,
    },
    /// An entry of `write` is neither `$STATE`, an absolute path, nor a
    /// path that stays inside the app's checkout, or it holds a quote, a
    /// backslash or a control character, which the sandbox's profile cannot
    /// hold.
    BadWrite(String),
    /// An entry of `write` is an absolute path outside the app's checkout.
    /// phase cannot yet compare the writes of apps in different
    /// workspaces, so the first stage of the sandbox allows writes only
    /// inside the checkout and `$STATE`.
    WriteOutsideCheckout(String),
    /// An entry of `write` lies inside a path that another app of the plan
    /// may write, or holds one, so one app could replace a name in the
    /// other's directory. Two apps may write the same path.
    #[non_exhaustive]
    SharedWrite {
        /// The entry.
        path: String,
        /// The other app.
        other: AppName,
    },
    /// One entry of `write` lies inside another, so the inner one grants
    /// nothing and hides what the outer one covers.
    #[non_exhaustive]
    NestedWrite {
        /// The entry that holds the other.
        outer: String,
        /// The entry inside it.
        inner: String,
    },
}

impl fmt::Display for PermissionProblem {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ExternalHost(host) => write!(
                formatter,
                "it may connect to {host}, which is not an app of the plan, and phase reaches external hosts only through its allowlist proxy, which is not built yet",
                host = in_quotes(&host)
            ),
            Self::NotADependency(app) => write!(
                formatter,
                "it may connect to {app}, which it does not depend on, and a sandboxed app may connect only to the apps it depends on"
            ),
            Self::ListenNotGranted { process, port } => write!(
                formatter,
                "{process} listens on {port}, which its permissions do not let it listen on"
            ),
            Self::BadWrite(path) => write!(
                formatter,
                "it may write {path}, which is neither $STATE, an absolute path without `..`, nor a path inside its checkout that a sandbox profile can hold",
                path = in_quotes(&path)
            ),
            Self::WriteOutsideCheckout(path) => write!(
                formatter,
                "it may write {path}, which lies outside its checkout, and a sandboxed app may write only inside its checkout and $STATE until phase can compare the writes of other workspaces",
                path = in_quotes(&path)
            ),
            Self::SharedWrite { path, other } => write!(
                formatter,
                "it may write {path}, which lies inside or holds a different path that {other} may write",
                path = in_quotes(&path)
            ),
            Self::NestedWrite { outer, inner } => write!(
                formatter,
                "it may write {inner}, which lies inside {outer}, another path it may write",
                inner = in_quotes(&inner),
                outer = in_quotes(&outer)
            ),
        }
    }
}

/// Checks the permissions of the host `app`, whose plan holds the apps for
/// which `planned` is true: each `connect` names an app it depends on, each
/// of its processes listens only on a port it may listen on, and each
/// `write` is one the sandbox can hold. An app without permissions, and a
/// container app, pass.
pub(super) fn check_permissions(
    app: &AppPlan,
    planned: impl Fn(&AppName) -> bool,
) -> Result<(), PermissionProblem> {
    let Some(permissions) = &app.permissions else {
        return Ok(());
    };
    // phase's sandbox holds only host apps. A container app's network is
    // Docker's, so its permissions are not enforced here yet.
    if app.runner != RunnerKind::Host {
        return Ok(());
    }
    for target in &permissions.connect {
        match target.parse::<AppName>() {
            Ok(name) if planned(&name) => {
                if !app.depends.contains(&name) {
                    return Err(PermissionProblem::NotADependency(name));
                }
            }
            _ => return Err(PermissionProblem::ExternalHost(target.clone())),
        }
    }
    for process in &app.processes {
        if let Some(port) = &process.port
            && !permissions.listen.contains(port)
        {
            return Err(PermissionProblem::ListenNotGranted {
                process: process.name.clone(),
                port: port.clone(),
            });
        }
    }
    if let Some(path) = permissions.write.iter().find(|path| !is_writable(path)) {
        return Err(PermissionProblem::BadWrite(path.clone()));
    }
    // Both sides are compared with their symbolic links resolved, so an
    // entry spelled through the checkout's real path passes when the
    // checkout is named through a link, and the other way round.
    let checkout = match &app.source {
        Source::Checkout { dir, .. } => Some(crate::sandbox::canonical(
            &dir.components().collect::<PathBuf>(),
        )),
        Source::Release { .. } | Source::Image { .. } => None,
    };
    if let Some(path) = permissions.write.iter().find(|path| {
        let path = Path::new(path);
        path.is_absolute()
            && checkout.as_ref().is_none_or(|checkout| {
                !crate::sandbox::canonical(&path.components().collect::<PathBuf>())
                    .starts_with(checkout)
            })
    }) {
        return Err(PermissionProblem::WriteOutsideCheckout(path.clone()));
    }
    // A relative entry is inside the checkout, so it is compared as the
    // checkout's path joined with it. `$STATE` lies outside every other
    // entry, under phase's state directory.
    let resolved = write_paths(app);
    for (outer, outer_path) in &resolved {
        for (inner, inner_path) in &resolved {
            if outer != inner && inner_path.starts_with(outer_path) {
                return Err(PermissionProblem::NestedWrite {
                    outer: (*outer).clone(),
                    inner: (*inner).clone(),
                });
            }
        }
    }
    Ok(())
}

/// The entry of `write` that stands for the app's own state directory.
pub(crate) const STATE: &str = "$STATE";

/// Reports whether `path`, an entry of `write`, is `$STATE`, an absolute
/// path without `..`, or a relative path that stays inside the checkout,
/// and holds no quote, backslash or control character.
fn is_writable(path: &str) -> bool {
    if path == STATE {
        return true;
    }
    if path.is_empty()
        || path.starts_with('$')
        || path
            .chars()
            .any(|character| character == '"' || character == '\\' || character.is_control())
    {
        return false;
    }
    let path = Path::new(path);
    path.components().all(|component| match component {
        Component::Normal(_) | Component::CurDir => true,
        Component::RootDir => path.is_absolute(),
        Component::ParentDir | Component::Prefix(_) => false,
    })
}
